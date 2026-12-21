//! Local (one function) effect extraction.
//!
//! Produces the function's local `EffectSummary` plus the `CallSite`s the interprocedural
//! fixpoint (`callgraph`) maps callee facts through. No IR survives this module.

use crate::blind_spots::{self, Blind, BlindCall, UnresolvedReason};
use crate::cache_flow::{self, KeptRemovalKind};
use crate::cancellation;
use crate::capacity::{self, Bound, CapacityOf, CapacityWait, SiteQueues, WhileFull};
use crate::cli_boundary;
use crate::construction::{Escape, Made, Pos, Recorder};
use crate::consumption::{ItemArgs, IterFlow, PerItemCall, Roots, param_iteration};
use crate::data_values;
use crate::decorators::keeps_returned_value;
use crate::environment::{self, AccessKind, ExternalAccess};
use crate::fresh;
use crate::fs_paths;
use crate::guarded;
use crate::guards::{self, GuardInputs, LocalGuards, per_item_bit};
use crate::held;
use crate::imports::{ImportSite, Named as NamedModule, module_imports};
use crate::infer::CellKey;
use crate::invalidation::{self, Events, FlowWrite, FuncFlow, Reach, SiteFlow};
use crate::invokes;
use crate::iterations::{
    self, BetweenSteps, ContainerChange, IteratedContainer, IteratedResult, ResultIteration,
};
use crate::locks::{self, LockStep, ObjRef};
use crate::one_at_a_time;
use crate::order_flow;
use crate::ownership::{self, LocalOrigins, Origins, ParamRole, ReturnOrigins, Source};
use crate::partial::Partial;
use crate::patches::{self, Holder, ItemContainer, Name, Named, PatchWrite};
use crate::raises;
use crate::readonly::{
    self, ContainerKind, ContractSharing, Derivation, ItemFlow, ProtectedReturn, ResultCache,
    ReturnStep, ReturnedItems, container_mutator,
};
use crate::resolver::stores::{self, AttrName};
use crate::resolver::{
    self, Alternative, AttrStore, Callee, Constructor, DeclKeys, FunctionDecl, HandedPart,
    MemberReach, ModuleDecls, Recv, SubscriptRead, TypeCtx, UnionMember, Val, func_qualname,
    is_generator_function, is_overload, self_aliases,
};
use crate::slots::{COPYING_BUILTINS, SlotPart};
use crate::starts;
use crate::task_scopes;
use crate::types::{Args, Elem, Getter, Held, HeldKeywords, Ty};
use crate::waits;
use crate::walks;
use crate::witness;
use crate::{
    Access, ArgBinding, ArgOrigin, ArgTargets, AttrKeyPath, BoundCallee, CallHop, CallSite,
    CallTarget, CallTests, CallbackBinding, CellChange, ComputedRead, Construction,
    ContainerParams, ContractClass, Contracts, Dispatch, EffectSummary, EntryKey, ExitTests,
    FileSummary, FuncKey, GuardSubject, GuardTest, HandedBy, HandedCallable, HandedOn, HandedState,
    HeldClasses, Implementers, InputGuard, Items, KeptFacts, ListedCache, MayGiven, ModuleInput,
    MustExec, NameEnds, NewArg, NewCond, NewFrom, NewKind, OnEveryReturn, OptInFacts,
    OverrideRoles, ParamCall, PerItem, ProjectDecls, RareOrigin, ReadKind, ReturnsNew, Runner,
    SharedLine, SharedState, SharedStateFacts, SiteRole, Slot, TypedFieldReadSite,
    TypedFieldWriteSite, UnawaitedHandoff, Unresolved, UnresolvedAccessSite, UnresolvedWriteSite,
    WriteKind,
};
use crate::{ClassObjectOf, ClassOwner, ConstArg, PassedFunctions, attempts};
use heki_ast::{Place, Span};
use heki_ir::walk::{Answer, Budget, Closure, Def, FnShape, Join, KeySet, Or, Use, Visit, reach};
use heki_ir::{
    BasicBlock, BinOpKind, BlockId, BuiltinKind, CompareOpKind, ConstLiteral, DictEntry,
    FunctionId, FunctionKind, Inst, InstKind, IrFunction, ModuleIr, Must, NaturalLoop, PhiNode,
    Progress, Terminator, UnaryOpKind, VarId,
};
use heki_kb::{
    EcosystemEntry, EffectiveEcosystemKb, EffectiveSoundnessKb, EnvironmentAccess, ExecEffectKind,
    OffloadsTo,
};
use rustc_hash::{FxHashMap, FxHashSet};
use std::borrow::Cow;
use std::cell::{OnceCell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

mod entries;
mod imports;
mod keywords;
mod patch_undos;
mod reads;
mod references;
mod sentinels;
pub(crate) mod statements;

use keywords::KwArg;

/// The (value, place) pairs the store walk of `return_origins` may take per byte of a function's
/// source, above a floor: a function past it returns objects of unknown origin.
const KEPT_PAIRS_PER_SOURCE_BYTE: usize = 1;
const MIN_KEPT_PAIRS: usize = 4096;

/// The values the origin walks of `return_origins` may take per byte of a function's source,
/// above a floor: a function past it returns objects of unknown origin.
const ORIGIN_STEPS_PER_SOURCE_BYTE: usize = 1;
const MIN_ORIGIN_STEPS: usize = 4096;
/// The values an origin walk starts from ([`ownership::origins_of`]).
type OriginRoots = Vec<ownership::Root>;

/// The containers a function puts objects in or takes them out of ([`Extractor::filled`]).
#[derive(Default)]
struct Filled {
    /// Their copy roots, with those of the containers they are items of.
    roots: FxHashSet<VarId>,
    /// The parameter attributes among them (`self.seen`).
    attrs: FxHashSet<(u8, Option<String>)>,
}

/// The most groups of returned values by the tests of parameters holding where they are
/// returned that a function keeps ([`ReturnOrigins::ways`]).
const MAX_RETURN_WAYS: usize = 8;

/// The most calls of identity-typed functions around one passed function heki reads through
/// (`late(late(f))`), the value itself included ([`Extractor::passed_function`]).
const MAX_IDENTITY_WRAPPERS: usize = 8;

/// Execution effects `EFF101` treats as blocking the event loop.
pub const BLOCKING_EFFECTS: &[ExecEffectKind] = ExecEffectKind::BLOCKING;

/// What a call's targets are ([`Extractor::targets_at`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Targets {
    /// Every implementation the call can run ([`CallSite::complete`]).
    Complete,
    /// Every implementation the call can run as declarations of the Python environment say,
    /// which nothing pins ([`CallSite::unlocked`]).
    Unlocked,
    /// Maybe not every implementation.
    Incomplete,
}

impl Targets {
    fn of(complete: bool, unlocked: bool) -> Self {
        match (complete, unlocked) {
            (true, false) => Targets::Complete,
            (true, true) => Targets::Unlocked,
            (false, _) => Targets::Incomplete,
        }
    }
}

/// What an offloading API runs on a worker ([`offloaded_callable`]).
enum Offloaded {
    /// The callable, with the positional arguments from this index on: `asyncio.to_thread(f, a,
    /// b)` runs `f(a, b)`.
    Call(VarId, usize),
    /// The callable once per item of the arguments after it: `ex.map(f, xs)` runs `f(x)` for
    /// each `x`.
    PerItem(PerItemCall),
}

/// What an offloading API runs on a worker at a call of `symbol`. `None` when `*` unpacking may
/// move the callable.
fn offloaded_callable(
    kb: &EffectiveEcosystemKb,
    symbol: &str,
    args: &[VarId],
    star_from: Option<u8>,
) -> Option<Offloaded> {
    let entry = kb.lookup(symbol)?;
    let k = usize::from(entry.offloads_blocking_arg?);
    if star_from.is_some_and(|s| usize::from(s) <= k) {
        return None;
    }
    let callable = *args.get(k)?;
    Some(if entry.offloads_per_item {
        Offloaded::PerItem(crate::consumption::per_item_of_args_from(
            callable,
            k + 1,
            args,
            star_from,
        ))
    } else {
        Offloaded::Call(callable, k + 1)
    })
}

/// The callees of a worker and the callables they run as helpers share its execution context.
fn run_on_worker(sites: &mut [CallSite], target: OffloadsTo, unstarted: bool) {
    for (i, site) in sites.iter_mut().enumerate() {
        if i == 0 || site.runner == Runner::Helper {
            site.runner = Runner::Worker;
            site.offloads_to = target;
            site.worker_unstarted = unstarted;
            bind_pickled_copies(site);
        }
    }
}

/// A worker in another process ([`CallSite::passes_copies`]) gets copies of the arguments made
/// by pickling, the receiver of a bound method among them, and hands back a copy of what it
/// returns: nothing it changes or returns is an object of the caller.
fn bind_pickled_copies(site: &mut CallSite) {
    if !site.passes_copies() {
        return;
    }
    site.recv_is_self = false;
    site.recv_is_super = false;
    site.returned = None;
    site.returned_flows = None;
    for bc in site.project_callees_mut().into_iter().flatten() {
        for param in &mut bc.params {
            *param = param.pickled();
        }
    }
}

/// Summarize every function of one module (local facts only; see `ProjectIndex::build`).
/// Summarize one module against the project declarations. `own` is the module's own completed
/// declarations with what completing them read; with `track`, what the summary reads of
/// `decls` is recorded too (`FileSummary::decl_reads`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn summarize_module(
    input: &ModuleInput<'_>,
    decls: &ProjectDecls,
    kb: &EffectiveEcosystemKb,
    soundness: Option<&EffectiveSoundnessKb>,
    own: (Arc<ModuleDecls>, DeclKeys),
    track: bool,
    contracts: Option<&dyn Contracts>,
    opt_in: OptInFacts,
) -> FileSummary {
    let (own_decls, completion_reads) = own;
    let (mut file, reads) = if track {
        decls.record(|| extract_module(input, decls, kb, soundness, contracts, opt_in, None))
    } else {
        (
            extract_module(input, decls, kb, soundness, contracts, opt_in, None),
            DeclKeys::default(),
        )
    };
    file.decls = own_decls;
    file.decl_reads = reads;
    file.decl_reads.extend(completion_reads);
    file
}

/// [`summarize_module`] with the parameter types `seeded` gives functions of the module (the
/// one premise of a registration context), recording no reads.
#[allow(clippy::too_many_arguments)]
pub(crate) fn summarize_module_seeded(
    input: &ModuleInput<'_>,
    decls: &ProjectDecls,
    kb: &EffectiveEcosystemKb,
    soundness: Option<&EffectiveSoundnessKb>,
    own: Arc<ModuleDecls>,
    contracts: Option<&dyn Contracts>,
    opt_in: OptInFacts,
    seeded: &crate::resolver::SeededParams,
) -> FileSummary {
    let mut file = extract_module(input, decls, kb, soundness, contracts, opt_in, Some(seeded));
    file.decls = own;
    file
}

#[allow(clippy::too_many_arguments)]
fn extract_module(
    input: &ModuleInput<'_>,
    decls: &ProjectDecls,
    kb: &EffectiveEcosystemKb,
    soundness: Option<&EffectiveSoundnessKb>,
    contracts: Option<&dyn Contracts>,
    opt_in: OptInFacts,
    seeded: Option<&crate::resolver::SeededParams>,
) -> FileSummary {
    let used_environment = std::cell::Cell::new(false);
    let mut cx = TypeCtx::new(input, decls, kb)
        .with_layer1(soundness)
        .with_seeded(seeded)
        .recording_environment(&used_environment);
    let mut file = FileSummary {
        path: input.path.clone(),
        module_name: input.module_name.clone(),
        content_hash: input.content_hash.clone(),
        ..FileSummary::default()
    };
    if opt_in.raises {
        let guards = (input.semantic.guards.iter())
            .filter(|g| g.kind == heki_semantic::GuardKind::MainGuard)
            .map(|g| g.span);
        let guards: Vec<Span> = guards.collect();
        if !guards.is_empty() {
            file.opt_in_tables_mut().main_guards = guards;
        }
    }
    if opt_in.class_owners {
        let called = input
            .ir
            .functions
            .iter()
            .filter(|f| !f.is_class_body && f.decorators.iter().any(|d| d.contains('(')));
        let mut decorated: Vec<crate::DecoratedFunction> = called
            .filter_map(|f| {
                Some(crate::DecoratedFunction {
                    decorators: Span {
                        start: f.decorator_spans.first()?.start,
                        end: f.decorator_spans.last()?.end,
                    },
                    function: FuncKey {
                        module: input.module_name.clone(),
                        qualname: f.qualname.clone(),
                    },
                })
            })
            .collect();
        if !decorated.is_empty() {
            decorated.sort_by_key(|d| d.decorators.start);
            file.opt_in_tables_mut().decorated = decorated;
        }
    }
    let passed_scopes = contracts.map_or(&[][..], |c| c.passed_scopes());
    let callees = crate::lambdas::passed_callees(decls, passed_scopes.iter().map(|(to, _)| to));
    let lambdas = crate::lambdas::passed_lambdas(&cx, &callees);
    if !lambdas.is_empty() {
        cx.lambda_params = crate::lambdas::lambda_param_types(&cx, &lambdas, passed_scopes);
        // Finding the lambdas typed the receivers of the calls of a method a passed-to table
        // names, before the lambdas had their parameters' types.
        cx.forget_inferred();
        let entries = (lambdas.iter().flat_map(|l| &l.passed))
            .map(|(callee, param)| crate::lambdas::passed_entry(callee, param));
        file.opt_in_tables_mut().lambda_parameters = entries.collect();
    }
    let mut arguments: FxHashMap<FunctionId, Vec<crate::lambdas::PassedArgument>> =
        FxHashMap::default();
    // A lambda value would resolve to the key every lambda of its function shares: the
    // functions it forwards to are found where the lambda is summarized.
    let mut lambda_arguments = Vec::new();
    for argument in crate::lambdas::passed_arguments(&cx, &callees, true) {
        match argument.lambda {
            Some(_) => lambda_arguments.push(argument),
            None => arguments.entry(argument.caller).or_default().push(argument),
        }
    }
    let passed_lambdas: FxHashSet<FunctionId> =
        lambda_arguments.iter().filter_map(|a| a.lambda).collect();
    let mut forwards: FxHashMap<FunctionId, Vec<FuncKey>> = FxHashMap::default();
    let passed_values = |id: FunctionId| -> Vec<VarId> {
        (arguments.get(&id).into_iter().flatten())
            .map(|a| a.value)
            .collect()
    };
    // By parameter.
    let mut passed_functions: BTreeMap<String, PassedFunctions> = BTreeMap::new();
    let mut record_passed = |id: FunctionId, found: Vec<_>| {
        for (argument, functions) in arguments.get(&id).into_iter().flatten().zip(found) {
            let entry = crate::lambdas::passed_entry(&argument.callee, &argument.param);
            let passed = passed_functions.entry(entry).or_default();
            match functions {
                Some(functions) => passed.functions.extend(functions),
                None => passed.untied = passed.untied.saturating_add(1),
            }
        }
    };
    // `typing.overload` signatures are replaced by the implementation when it is defined: only
    // the implementation runs.
    let implemented: FxHashSet<&str> = input
        .ir
        .functions
        .iter()
        .filter(|f| !f.is_class_body && !is_overload(f))
        .map(func_qualname)
        .collect();
    if opt_in.suggestions {
        let facts = crate::only_read::annotation_facts(&cx, input.semantic);
        if !facts.is_empty() {
            file.opt_in_tables_mut().annotation_facts = facts;
        }
    }
    let mut cell_aliases = CellAliases::default();
    prepare_binding_tests(&cx, &input.path, contracts, opt_in, &cell_aliases);
    let mut imported_by_name: Vec<ImportSite> = Vec::new();
    let mut loads_dynamically = false;
    let mut modules_placed = BTreeSet::new();
    // What the module's own lookups above rest on, every function's facts may rest on.
    let module_used_environment = used_environment.get();
    // The qualnames defined more than once, whose merged shared state is normalized once.
    let mut merged: FxHashSet<FuncKey> = FxHashSet::default();
    // The functions with a definition that has no cache flow, with the flow it joins the others'
    // with ([`cache_flow::CacheFlow::keeping`]): only a name defined more than once has others.
    let summarized = |f: &&IrFunction| {
        !f.is_class_body && !(is_overload(f) && implemented.contains(func_qualname(f)))
    };
    let mut defined: FxHashSet<&str> = FxHashSet::default();
    let repeated: FxHashSet<&str> = (input.ir.functions.iter().filter(summarized))
        .map(func_qualname)
        .filter(|q| !defined.insert(q))
        .collect();
    let mut flowless: Vec<(FuncKey, cache_flow::CacheFlow)> = Vec::new();
    for f in input.ir.functions.iter().filter(summarized) {
        cx.start_function();
        used_environment.set(module_used_environment);
        let key = FuncKey {
            module: input.module_name.clone(),
            qualname: func_qualname(f).to_owned(),
        };
        let shape = FnShape::new(f);
        let Extracted {
            mut summary,
            mut sites,
            flow,
            mut references,
            mut external,
            cells,
            kept_points,
            types,
            mut blind,
            imports: by_name,
            loads_dynamically: function_loads_dynamically,
            modules_placed: function_places,
            mut unawaited,
            passed_functions,
            forwards_to,
            fresh_return,
            mut class_runs,
            references_open,
        } = Extractor::new(
            &shape,
            &key,
            &cx,
            &input.path,
            contracts,
            opt_in,
            &cell_aliases,
        )
        .with_passed_values(passed_values(f.id))
        .with_forwarding(passed_lambdas.contains(&f.id))
        .run();
        record_passed(f.id, passed_functions);
        if let Some(callees) = forwards_to {
            forwards.insert(f.id, callees);
        }
        cell_aliases.extend(cells);
        imported_by_name.extend(by_name);
        loads_dynamically |= function_loads_dynamically;
        modules_placed.extend(function_places);
        if opt_in.dispatch {
            summary.dispatch = crate::dispatch::extract(&cx, input.ir, f);
        }
        // A `class` statement runs its body where it runs, in a function or the module body:
        // the body's effects, calls (a class attribute's value, a decorator, a default
        // argument), and accesses are that code's (its methods run only when they are called).
        for body in class_bodies_run_by(input.ir, f) {
            if f.is_module_body && opt_in.class_owners {
                file.opt_in_tables_mut().class_owners.push(ClassOwner {
                    span: body.undecorated,
                    class: FuncKey {
                        module: input.module_name.clone(),
                        qualname: body.qualname.clone(),
                    },
                });
            }
            let ran = class_runs.get(&body.id).copied().unwrap_or_default();
            let body_id = body.id;
            let body = FnShape::new(body);
            let facts = Extractor::new(
                &body,
                &key,
                &cx,
                &input.path,
                contracts,
                opt_in,
                &cell_aliases,
            )
            .with_passed_values(passed_values(body_id))
            .run();
            record_passed(body_id, facts.passed_functions);
            absorb_class_body(&mut summary, facts.summary, &key, ran);
            external.extend(facts.external);
            blind.extend(facts.blind);
            imported_by_name.extend(facts.imports);
            loads_dynamically |= facts.loads_dynamically;
            modules_placed.extend(facts.modules_placed);
            unawaited.extend(facts.unawaited);
            // The class body's call indices become indices into the function's.
            let base = u32::try_from(sites.len()).unwrap_or(u32::MAX);
            let in_function = |site: CallSite| CallSite {
                drops_last: false,
                flow: None,
                on_every_return: run_through(site.on_every_return, ran),
                after: site.after.map(|after| Box::new(rebased(*after, base))),
                ..site
            };
            sites.extend(facts.sites.into_iter().map(in_function));
            references.extend(facts.references);
            let nested = facts.class_runs.into_iter();
            class_runs.extend(nested.map(|(id, run)| (id, run_through(run, ran))));
        }
        // Site-list indices of the function become indices into the file's call sites.
        let offset = u32::try_from(file.call_sites.len()).unwrap_or(u32::MAX);
        for site in &mut sites {
            site.after = site
                .after
                .take()
                .map(|after| Box::new(rebased(*after, offset)));
        }
        if let Some(mut flow) = flow {
            let rebase = |f: &mut SiteFlow| {
                f.next_call = f.next_call.map(|i| i.saturating_add(offset));
            };
            for site in &mut sites {
                if let Some(f) = &mut site.flow {
                    rebase(f);
                }
            }
            flow.entries.iter_mut().for_each(rebase);
            for w in &mut flow.writes {
                rebase(&mut w.flow);
            }
            let slot = file.flows.entry(key.clone()).or_default();
            slot.entries.extend(flow.entries);
            slot.writes.extend(flow.writes);
        }
        // A replaced value is still kept: only removals make a getter run again.
        for point in &kept_points {
            if let cache_flow::KeptRemovalKind::Named(name) = &point.kind {
                file.opt_in_tables_mut().kept_removals.insert(name.clone());
            }
        }
        let kept = opt_in.kept_values.then_some(kept_points.as_slice());
        // A definition under `if TYPE_CHECKING:` is never bound when the code runs: no call runs
        // it, so it adds no flow to the definitions a call may run.
        let runs = !input.semantic.in_type_checking(f.span.start);
        let cached = (runs
            .then(|| cache_flow::cache_flow(&shape, &key, &sites, &cx, &types, kept)))
        .flatten();
        if let Some(flow) = cached {
            summary.lazily_read_self_attrs = flow.lazily_initialized().map(str::to_owned).collect();
            file.cache_flows.entry(key.clone()).or_default().push(flow);
        } else if runs
            && repeated.contains(func_qualname(f))
            && let Some(keeping) = cache_flow::CacheFlow::keeping(f)
        {
            flowless.push((key.clone(), keeping));
        }
        // Same qualname defined twice (conditional definitions): its origin nodes follow the
        // first definition's.
        if let Some(first) = file.local_functions.get(&key) {
            rebase_origin_nodes(
                &mut summary,
                &mut sites,
                first.return_origin_facts().nodes.len(),
            );
        }
        file.call_sites.extend(sites);
        file.reference_sites.extend(references);
        if references_open {
            file.opt_in_tables_mut().references_open = true;
        }
        if !external.is_empty() {
            file.external_accesses
                .entry(key.clone())
                .or_default()
                .extend(external);
        }
        if !blind.is_empty() {
            // A `finally` body is built once per way out of its `try`: its calls once each.
            let calls = (file.opt_in_tables_mut().blind_spots)
                .entry(key.clone())
                .or_default();
            calls.extend(blind);
            calls.sort();
            calls.dedup();
        }
        if !unawaited.is_empty() {
            // A `finally` body is built once per way out of its `try`: its calls once each.
            let handoffs = (file.opt_in_tables_mut().unawaited_handoffs)
                .entry(key.clone())
                .or_default();
            handoffs.extend(unawaited);
            handoffs.sort_by_key(|h| h.span);
            handoffs.dedup();
        }
        summary.environment_types = used_environment.get();
        if file.local_functions.contains_key(&key) {
            if let Some(tables) = &mut file.opt_in_tables {
                tables.fresh_returns.join_definition(&key, fresh_return);
            }
        } else if let Some(fact) = fresh_return {
            (file.opt_in_tables_mut().fresh_returns.local).insert(key.clone(), fact);
        }
        // Same qualname defined twice (conditional definitions): keep the union of facts.
        match file.local_functions.get_mut(&key) {
            Some(existing) => {
                merge_duplicate(Arc::make_mut(existing), summary, &key);
                merged.insert(key);
            }
            None => {
                file.local_functions.insert(key, Arc::new(summary));
            }
        }
    }
    // A definition with no flow beside one with a flow (a conditional `def`) keeps every entry,
    // and the facts of the name join what each definition does.
    for (key, keeping) in flowless {
        if let Some(flows) = file.cache_flows.get_mut(&key) {
            flows.push(keeping);
        }
    }
    // Once per qualname, not once per definition: the generator expressions of a function share
    // its qualname, and normalizing after each would copy the facts of all before it.
    for key in &merged {
        if let Some(s) = file.local_functions.get_mut(key)
            && s.shared_state.is_some()
        {
            Arc::make_mut(s).change_shared_state(|_| {});
        }
    }
    for argument in &lambda_arguments {
        let Some(callees) = argument.lambda.and_then(|lambda| forwards.get(&lambda)) else {
            continue;
        };
        let entry = crate::lambdas::passed_entry(&argument.callee, &argument.param);
        let passed = passed_functions.entry(entry).or_default();
        passed.functions.extend(callees.iter().cloned());
    }
    if !passed_functions.is_empty() {
        file.opt_in_tables_mut().passed_functions = passed_functions;
    }
    if opt_in.slot_classes {
        let stores = crate::resolver::stores::slot_stores(input, decls, kb);
        if !stores.is_empty() {
            file.opt_in_tables_mut().slot_stores = Some(Box::new(crate::slots::SlotStores(stores)));
        }
    }
    if opt_in.imports
        && let Some(imports) = module_imports(
            input,
            &cx,
            imported_by_name,
            &file.call_sites,
            (loads_dynamically, modules_placed),
        )
    {
        file.opt_in_tables_mut().imports = Some(Box::new(imports));
    }
    release_spare_capacity(&mut file);
    file
}

/// The class bodies the `class` statements of `f` run, nested classes included, each once (a
/// `class` statement in a `finally` body is made once per way out of its `try`), each before
/// the bodies of the classes it makes.
/// The special method a `for` loop (or a comprehension) runs on what it iterates.
fn iteration_protocol(is_async: bool) -> &'static str {
    if is_async { "__aiter__" } else { "__iter__" }
}

/// What an instruction runs with one lookup on the class of its own operand, of what it looks
/// up ([`IrFunction::special_methods`]): a comparison's left operand (`a < b` runs
/// `type(a).__lt__`), a membership test's container, a subscript's object, the operand of
/// `not`, and the manager a `with` block enters and exits. The chain stops before iteration
/// and the hooks of a class object or a dict subclass, so `in` runs `__contains__` only when
/// the class defines it and a subscript runs `__getitem__`. Iteration, the reflected method a
/// comparison's right operand runs when the left one is missing or returns `NotImplemented`,
/// operators, conversions, and what a builtin runs on the items it holds are not followed.
fn own_special_methods(f: &IrFunction, kind: &InstKind) -> Option<heki_ir::SpecialMethods> {
    let operand = match kind {
        InstKind::Compare {
            op: CompareOpKind::In | CompareOpKind::NotIn,
            ..
        } => 1,
        InstKind::Compare { .. }
        | InstKind::SubscriptLoad { .. }
        | InstKind::SubscriptStore { .. }
        | InstKind::SubscriptDelete { .. }
        | InstKind::UnaryOp {
            op: UnaryOpKind::Not,
            ..
        }
        | InstKind::EnterWith { .. }
        | InstKind::ExitWith { .. } => 0,
        _ => return None,
    };
    let mut own = f.special_methods(kind).into_iter().nth(operand)?;
    let followed = own
        .methods
        .iter()
        .position(|m| matches!(*m, "__iter__" | "__class_getitem__" | "__missing__"))
        .unwrap_or(own.methods.len());
    own.methods = &own.methods[..followed];
    Some(own)
}

/// The arguments the instruction `kind` (`None`: a block's end) passes the special method it
/// runs on its own operand ([`own_special_methods`]; a truth test and `len()` pass none): `a < b`
/// passes `b` to `a.__lt__`, `k in box` passes `k` to `__contains__`, `x[k] = v` passes `k` and
/// `v` to `__setitem__`. `None` when they are values the function does not hold: a slice's
/// bounds, the exception `__exit__` is passed, the index iterating by subscripts passes.
fn special_method_args(kind: Option<&InstKind>) -> Option<Vec<VarId>> {
    match kind {
        Some(InstKind::Compare {
            op: CompareOpKind::In | CompareOpKind::NotIn,
            lhs,
            ..
        }) => Some(vec![*lhs]),
        Some(InstKind::Compare { rhs, .. }) => Some(vec![*rhs]),
        Some(
            InstKind::SubscriptLoad {
                index,
                is_slice: false,
                ..
            }
            | InstKind::SubscriptDelete { index, .. },
        ) => Some(vec![*index]),
        Some(InstKind::SubscriptStore {
            index,
            value,
            is_slice: false,
            ..
        }) => Some(vec![*index, *value]),
        Some(
            InstKind::SubscriptLoad { .. }
            | InstKind::SubscriptStore { .. }
            | InstKind::ExitWith { .. }
            | InstKind::IterNext { .. },
        ) => None,
        _ => Some(Vec::new()),
    }
}

/// Where the API handing a value to a getter runs its property and subscript calls.
#[derive(Clone)]
struct GetterRun {
    per_item: Option<PerItem>,
    worker: Option<OffloadsTo>,
    position: Option<u8>,
}

impl GetterRun {
    fn runner(&self) -> Runner {
        if self.worker.is_some() {
            Runner::Worker
        } else {
            Runner::PerItem
        }
    }
}

/// Methods an instruction runs implicitly. A getter can read a property on a value with no
/// variable of its own, such as an item or a link in a dotted name.
enum ImplicitMethod {
    Special(heki_ir::SpecialMethods),
    Getter {
        callee: Callee,
        receiver: Option<GetterReceiver>,
        /// [`CallSite::gives`].
        gives: Option<ReturnStep>,
        is_awaited: bool,
        callback: Option<Box<GetterRun>>,
        /// A subscript always supplies a key, even when its value is unknown.
        key: Option<Box<heki_kb::ArgFact>>,
    },
}

/// A call an operation runs ([`Extractor::implicit_calls_at`]).
struct ImplicitCall {
    /// How a direct getter binds its operand.
    getter: Option<CallbackBinding>,
    /// [`CallSite::gives`].
    gives: Option<ReturnStep>,
    /// The instruction's value, which `gives` takes from the method's result.
    value: Option<VarId>,
    at: (BlockId, usize),
    callee: Callee,
    is_awaited: bool,
    callback: Option<Box<GetterRun>>,
    /// The receiver's origin and whether it is the calling method's own `self`.
    recv: (ArgOrigin, bool),
    /// The operand bound as the receiver, when the instruction has one for it.
    recv_var: Option<VarId>,
    /// [`special_method_args`].
    args: Option<Vec<VarId>>,
    /// The key an itemgetter supplies in place of an argument variable.
    key: Option<Box<heki_kb::ArgFact>>,
    span: Span,
}

fn class_bodies_run_by<'m>(ir: &'m ModuleIr, f: &'m IrFunction) -> Vec<&'m IrFunction> {
    let mut out: Vec<&IrFunction> = Vec::new();
    let mut made: FxHashSet<FunctionId> = FxHashSet::default();
    let mut stack = vec![f];
    while let Some(g) = stack.pop() {
        for inst in g.blocks.iter().flat_map(|b| &b.insts) {
            if let Some(id) = class_body_made(ir, &inst.kind)
                && made.insert(id)
            {
                out.push(ir.function(id));
                stack.push(ir.function(id));
            }
        }
    }
    out
}

/// Whether `kind` may take a lock: a `with` item or an `acquire()` (`locks::lock_step` decides).
fn may_take_lock(kind: &InstKind) -> bool {
    match kind {
        InstKind::EnterWith { .. } => true,
        InstKind::MethodCall { method, .. } => method == "acquire",
        _ => false,
    }
}

/// The class body the instruction runs, when it is a `class` statement.
pub(crate) fn class_body_made(ir: &ModuleIr, kind: &InstKind) -> Option<FunctionId> {
    match kind {
        InstKind::MakeClosure {
            func_id: Some(id), ..
        } if ir.function(*id).is_class_body => Some(*id),
        _ => None,
    }
}

/// [`CallSite::on_every_return`] of a point of a class body (a call, or the `class` statement of
/// a nested class) in the code that runs the body, from `body`, that code's flags of its `class`
/// statement ([`Extractor::class_runs`]). The point has run whenever the code returns only when
/// the body has returned too: an exception the body raised before the point may have been
/// caught there.
fn run_through(point: OnEveryReturn, body: OnEveryReturn) -> OnEveryReturn {
    OnEveryReturn {
        called: point.called && body.returned,
        returned: point.returned && body.returned,
        unreached: point.unreached || body.unreached,
    }
}

/// Add the waits `more` keeps ([`EffectSummary::waits`]) to `into`'s.
fn join_waits(into: &mut EffectSummary, more: Option<&waits::WaitFacts>) {
    if let Some(more) = more {
        let waits = into.waits.get_or_insert_with(Box::default);
        waits.calls.extend(more.calls.iter().cloned());
        waits.handed.extend(more.handed.iter().cloned());
    }
}

fn extend_boxed<C>(into: &mut Option<Box<C>>, more: Option<Box<C>>)
where
    C: Default + IntoIterator + Extend<<C as IntoIterator>::Item>,
{
    if let Some(more) = more {
        into.get_or_insert_with(Box::default).extend(*more);
    }
}

/// Add the facts of a class body the function runs (`body`) to the function's own: its
/// execution effects, the project attributes it writes and reads, and the locks it takes. `ran`
/// are the function's flags of the `class` statement ([`Extractor::class_runs`]): a lock the
/// body attempts to take whenever it returns is one the function attempts whenever it returns
/// only when the body has returned then too, as for its calls ([`run_through`]).
fn absorb_class_body(
    into: &mut EffectSummary,
    body: EffectSummary,
    func: &FuncKey,
    ran: OnEveryReturn,
) {
    into.only_read_params &= body.only_read_params;
    into.join_read_kinds(&body);
    for e in &body.direct_exec_effects {
        let had = into.direct_exec_effects.contains(e);
        let occ = body.exec_guards.get(e).cloned().unwrap_or_default();
        guards::add_occurrence(&mut into.exec_guards, *e, had, &occ);
    }
    into.direct_exec_effects.extend(body.direct_exec_effects);
    into.transitive_exec_effects
        .extend(body.transitive_exec_effects);
    into.add_ways_of(&body.exec_chains, body.witness_ways.as_deref());
    into.typed_field_write_sites
        .extend(body.typed_field_write_sites);
    into.typed_field_read_sites
        .extend(body.typed_field_read_sites);
    extend_boxed(&mut into.sentinel_tests, body.sentinel_tests);
    extend_boxed(&mut into.deep_copies, body.deep_copies);
    extend_boxed(&mut into.patch_undos, body.patch_undos);
    into.private_calls.extend(body.private_calls);
    into.unknown_calls |= body.unknown_calls;
    join_imported(into, body.imported.as_deref());
    add_state_changes(into, body.shared_state.as_deref());
    into.capacity_waits.extend(body.capacity_waits);
    into.party_starts.extend(body.party_starts);
    join_waits(into, body.waits.as_deref());
    let mut locks = body.locks;
    for acq in locks.iter_mut().flat_map(|l| l.acquires.values_mut()) {
        acq.on_every_return &= ran.returned;
    }
    into.absorb_lock_facts(locks);
    // A change the body makes whenever it returns is one the function makes when the body has
    // returned whenever the function does.
    if ran.returned {
        into.absorb_path_changes(body.path_changes);
    }
    into.absorb_exclusive_uses(body.exclusive.into_iter().flat_map(|uses| *uses));
    into.refresh_typed_field_writes(func);
}

/// [`ContainerParams`] of two definitions of one name: a parameter either annotates, whose uses
/// both allow.
fn merge_container_params(
    into: &mut Option<Box<ContainerParams>>,
    other: Option<&ContainerParams>,
) {
    let none = ContainerParams::default();
    let (a, b) = (into.as_deref().unwrap_or(&none), other.unwrap_or(&none));
    let merged = ContainerParams {
        annotated: a.annotated | b.annotated,
        abstract_use: a.abstract_use & b.abstract_use,
        bound_once: a.bound_once & b.bound_once,
    };
    *into = (merged.annotated != 0).then(|| Box::new(merged));
}

/// Add the modules another body of the function imports (`other`) to `into`'s.
fn join_imported(into: &mut EffectSummary, other: Option<&crate::imports::ImportedModules>) {
    other
        .into_iter()
        .for_each(|o| into.imported.get_or_insert_default().join(o));
}

/// Add the changes of shared state of another body of the function (`other`'s changed state,
/// globals, cells, and the state its calls hand on) to `into`'s, keeping the first change of
/// each.
fn add_state_changes(into: &mut EffectSummary, other: Option<&SharedStateFacts>) {
    if append_state_changes(into, other) {
        into.change_shared_state(|_| {});
    }
}

/// [`add_state_changes`] without normalizing the result, for a caller that adds the changes of
/// many bodies and normalizes once ([`SharedStateFacts::normalize`]). Whether it added any.
fn append_state_changes(into: &mut EffectSummary, other: Option<&SharedStateFacts>) -> bool {
    let Some(other) = other.filter(|o| {
        o.globals || !o.cells.is_empty() || !o.changed.is_empty() || !o.handed.is_empty()
    }) else {
        return false;
    };
    let f = into.shared_state_mut();
    f.globals |= other.globals;
    f.cells.extend(other.cells.iter().cloned());
    f.changed.extend(other.changed.iter().cloned());
    f.handed.extend(other.handed.iter().cloned());
    true
}

/// `after` with each call index moved by `offset`.
fn rebased(after: guarded::After, offset: u32) -> guarded::After {
    match after {
        guarded::After::Calls { calls, started } => guarded::After::Calls {
            calls: calls.iter().map(|i| i.saturating_add(offset)).collect(),
            started,
        },
        guarded::After::Start => guarded::After::Start,
    }
}

/// The project functions a call resolved to `callee` runs, when there are any.
fn project_functions(callee: Callee) -> Option<Vec<FuncKey>> {
    match callee {
        Callee::Project(keys, _) if !keys.is_empty() => Some(keys),
        _ => None,
    }
}

/// Building by pushes leaves spare capacity in the call-site containers, and a file's summary
/// stays in the index for the whole run.
fn release_spare_capacity(file: &mut FileSummary) {
    for site in &mut file.call_sites {
        if let Some(callees) = site.project_callees_mut() {
            for bc in callees.iter_mut() {
                bc.params.shrink_to_fit();
            }
            callees.shrink_to_fit();
        }
    }
    file.call_sites.shrink_to_fit();
    file.reference_sites.shrink_to_fit();
}

/// Shift the origin nodes a definition refers to (in its own nodes, its returns, and its call
/// arguments) by `offset`: the definition's nodes follow another's of the same qualname.
fn rebase_origin_nodes(summary: &mut EffectSummary, sites: &mut [CallSite], offset: usize) {
    let offset = u32::try_from(offset).unwrap_or(u32::MAX);
    let shift = |nodes: &mut Vec<u32>| {
        for n in nodes {
            *n = n.saturating_add(offset);
        }
    };
    if let Some(facts) = &mut summary.return_origins {
        shift(&mut facts.returned.nodes);
        for o in &mut facts.nodes {
            shift(&mut o.nodes);
        }
        for w in &mut facts.ways {
            shift(&mut w.origins.nodes);
        }
    }
    let args = sites
        .iter_mut()
        .filter_map(CallSite::project_callees_mut)
        .flatten()
        .flat_map(|bc| &mut bc.params)
        .filter(|p| p.rare().origins.is_some());
    for arg in args {
        arg.change_rare(|rare| {
            if let Some(o) = rare.origins.as_deref_mut() {
                shift(&mut o.nodes);
            }
        });
    }
}

/// The values a phi of `f` merges or a terminator tests, raises, or returns.
fn merged_or_tested(f: &IrFunction) -> FxHashSet<VarId> {
    let mut values: FxHashSet<VarId> = FxHashSet::default();
    for bb in &f.blocks {
        values.extend(
            bb.phis
                .iter()
                .flat_map(|p| p.incoming.iter().map(|(_, v)| *v)),
        );
        if let Terminator::Return(Some(v))
        | Terminator::Branch { cond: v, .. }
        | Terminator::Raise(Some(v)) = bb.terminator
        {
            values.insert(v);
        }
    }
    values
}

fn merge_duplicate(into: &mut EffectSummary, other: EffectSummary, func: &FuncKey) {
    // A name defined twice is not followed by the registration contexts.
    into.dispatch = None;
    // Either definition may run: the function is not the one call the first returns.
    if let Some(walks) = into.walks.as_deref_mut() {
        walks.forget_returned_call();
    }
    // The threads either definition starts.
    if let Some(starts) = (other.guarded.as_deref()).map(|g| &g.thread_starts)
        && !starts.is_empty()
    {
        let guarded = into.guarded.get_or_insert_with(Box::default);
        guarded.thread_starts.extend(starts.iter().cloned());
    }
    // The parties either definition starts.
    into.party_starts.extend(other.party_starts.iter().cloned());
    join_waits(into, other.waits.as_deref());
    into.environment_types |= other.environment_types;
    for p in (0..64u8).filter(|p| other.retains_params & (1u64 << p) != 0) {
        into.keep_params(1u64 << p, &other.retained_given(p));
    }
    // A must-fact: only read where both definitions only read it.
    into.only_read_params &= other.only_read_params;
    into.join_read_kinds(&other);
    merge_container_params(
        &mut into.container_params,
        other.container_params.as_deref(),
    );
    // `returns_self_attrs` holds for every definition: an attribute that either one reads for
    // more than its object is left out.
    let read_otherwise = |s: &EffectSummary| -> BTreeSet<String> {
        s.reads_self_attrs
            .iter()
            .filter(|r| !s.returns_self_attrs.contains(&r.attr))
            .map(|r| r.attr.clone())
            .collect()
    };
    let read = [read_otherwise(into), read_otherwise(&other)];
    // A must-fact: a cached container only when both definitions return one of the same kind.
    if into.cached_result != other.cached_result {
        into.cached_result = None;
    }
    // A call runs either definition: it reports what both report.
    into.error_report = into.error_report.min(other.error_report);
    // A call runs either definition: its body waits for the caller to enter a manager only when
    // each definition is a `contextmanager` generator.
    into.makes_context_manager &= other.makes_context_manager;
    // The name is bound to either definition: a scope held across the yields of both only.
    if into.task_scopes != other.task_scopes {
        into.task_scopes = None;
        into.holds_task_scope = task_scopes::HoldsScope::None;
    }
    into.add_self_reads(&other, false);
    if let Some(caught) = &other.caught_self_calls {
        into.caught_self_calls
            .get_or_insert_default()
            .extend(caught.iter().cloned());
    }
    for (attr, classes) in other.self_attrs_held_by_constructions {
        (into
            .self_attrs_held_by_constructions
            .entry(attr)
            .or_default())
        .extend(classes);
    }
    into.holds_params &= other.holds_params;
    into.returns_self_attrs.extend(other.returns_self_attrs);
    into.returns_self_attrs
        .retain(|a| !read.iter().any(|r| r.contains(a)));
    // The effects of either definition, with the guards of each occurrence.
    for e in &other.direct_exec_effects {
        let had = into.direct_exec_effects.contains(e);
        let occ = other.exec_guards.get(e).cloned().unwrap_or_default();
        guards::add_occurrence(&mut into.exec_guards, *e, had, &occ);
    }
    into.direct_exec_effects.extend(other.direct_exec_effects);
    into.transitive_exec_effects
        .extend(other.transitive_exec_effects);
    into.add_ways_of(&other.exec_chains, other.witness_ways.as_deref());
    into.must_exec = Some(Box::new(MustExec::of_name_bound_twice()));
    // Which definition a caller runs is not known: neither one's calls of its parameters.
    into.param_calls = None;
    into.mutates_params |= other.mutates_params;
    // Typed only where both definitions type it.
    into.typed_param_classes.retain(|p, classes| {
        other.typed_param_classes.get(p).is_some_and(|more| {
            classes.extend(more.iter().cloned());
            classes.sort();
            classes.dedup();
            true
        })
    });
    into.escapes_params |= other.escapes_params;
    into.consumes_params |= other.consumes_params;
    into.iterates_params |= other.iterates_params;
    // A must-fact: propagate only through parameters both definitions forward unconditionally.
    into.unconditional_forwards &= other.unconditional_forwards;
    into.entry_change_params |= other.entry_change_params;
    into.indexed_element_params |= other.indexed_element_params;
    for (i, paths) in other.mutated_param_paths {
        let memos = other.memo_param_paths.as_deref().and_then(|m| m.get(&i));
        let keys = other.param_store_keys.as_deref().and_then(|k| k.get(&i));
        for path in paths {
            let memo = memos.is_some_and(|m| m.contains(&path));
            into.note_keyed_param_change(i, path, memo, keys);
        }
    }
    for (i, attrs) in other.changed_param_attrs {
        into.changed_param_attrs.entry(i).or_default().extend(attrs);
    }
    for (i, spans) in other.param_change_sites {
        into.param_change_sites.entry(i).or_default().extend(spans);
    }
    for (i, spans) in other.param_inplace_sites {
        into.param_inplace_sites.entry(i).or_default().extend(spans);
    }
    for (i, spans) in other.retyped_param_changes.into_iter().flat_map(|c| *c) {
        let into = into.retyped_param_changes.get_or_insert_with(Box::default);
        into.entry(i).or_default().extend(spans);
    }
    for (i, spans) in other.narrowed_param_changes.into_iter().flat_map(|c| *c) {
        let into = into.narrowed_param_changes.get_or_insert_with(Box::default);
        into.entry(i).or_default().extend(spans);
    }
    for (i, slots) in other.inplace_param_slots {
        into.inplace_param_slots.entry(i).or_default().extend(slots);
    }
    into.mutates_self_attrs.extend(other.mutates_self_attrs);
    if let Some(facts) = other.iterations {
        into.iteration_facts_mut().merge(*facts);
    }
    into.invalidates_cached.extend(other.invalidates_cached);
    into.merge_kept(other.kept.as_deref());
    into.typed_field_write_sites
        .extend(other.typed_field_write_sites);
    into.typed_field_read_sites
        .extend(other.typed_field_read_sites);
    extend_boxed(&mut into.sentinel_tests, other.sentinel_tests);
    extend_boxed(&mut into.deep_copies, other.deep_copies);
    extend_boxed(&mut into.patch_undos, other.patch_undos);
    into.private_calls.extend(other.private_calls);
    into.offloads_blocking_params |= other.offloads_blocking_params;
    into.unknown_calls |= other.unknown_calls;
    join_imported(into, other.imported.as_deref());
    // The caller normalizes the shared state once all definitions are merged.
    append_state_changes(into, other.shared_state.as_deref());
    // A must-fact: new in every definition.
    if !into.new_cells().is_empty() {
        let other_new = other.shared_state.as_ref().map(|f| &f.new_cells);
        (into.shared_state_mut().new_cells).retain(|c| other_new.is_some_and(|o| o.contains(c)));
    }
    if let Some(o) = other.returns_protected {
        ProtectedReturn::add(&mut into.returns_protected, *o, ReturnStep::ITSELF);
    }
    if let Some(o) = other.returned_items {
        into.returned_items.get_or_insert_default().join(&o);
    }
    // The call sites of both definitions count their exits apart: no exit's tests are known.
    into.exit_tests = None;
    // A must-fact: a new object only when both definitions return one.
    into.returns_new = match (std::mem::take(&mut into.returns_new), other.returns_new) {
        (
            ReturnsNew::New {
                kind: a,
                cond: c,
                elements_of: x,
                kept: mut k,
                linked: i,
            },
            ReturnsNew::New {
                kind: b,
                cond: d,
                elements_of: y,
                kept: l,
                linked: j,
            },
        ) => ReturnsNew::New {
            kind: a.min(b),
            cond: c.and(&d),
            elements_of: x | y,
            kept: {
                k.join(&l);
                k
            },
            linked: i || j,
        },
        _ => ReturnsNew::No,
    };
    if let Some(other) = other.return_origins {
        let facts = into.return_origins.get_or_insert_with(Box::default);
        facts.returned.known.join(other.returned.known);
        // Another definition may keep what it returns elsewhere.
        facts.returned.held_in = None;
        facts.returned.results.extend(other.returned.results);
        facts.returned.nodes.extend(other.returned.nodes);
        facts.nodes.extend(other.nodes);
        // The ways of one definition leave out what the other returns.
        facts.ways.clear();
    }
    // What a call returns by the classes of its arguments is one definition's.
    into.returns_by_class = None;
    into.unresolved_write_sites
        .extend(other.unresolved_write_sites);
    into.unresolved_access_sites
        .extend(other.unresolved_access_sites);
    if let Some(reads) = other.computed_reads {
        (into.computed_reads.get_or_insert_with(Box::default)).extend(*reads);
    }
    into.capacity_waits.extend(other.capacity_waits);
    into.absorb_lock_facts(other.locks);
    into.absorb_path_changes(other.path_changes);
    into.absorb_exclusive_uses(other.exclusive.into_iter().flat_map(|uses| *uses));
    into.refresh_typed_field_writes(func);
}

/// Who owns an object being written: the method's `self`, a parameter path, or a typed object.
#[derive(Debug, Clone, Default)]
struct Owner {
    is_self: bool,
    param: Option<(u8, Option<String>)>,
    /// The project classes the object may be an instance of.
    typed_classes: Vec<String>,
    /// Parameters the object may be, as itself.
    may_params: u64,
    /// An instance the function constructs (`TypedFieldWriteSite::fresh`).
    fresh: bool,
    /// Where the object comes from among the objects that existed before the call (`MUT208`).
    reach: Reach,
    /// The variable holding the object (`TypedFieldWriteSite::construction`).
    var: Option<VarId>,
    /// An item or an intermediate value of a dotted path has a type but no variable.
    value: Option<Box<Val>>,
    /// Heki knows nothing of the object's class ([`Extractor::unknown_class`] of `var`): a write
    /// heki cannot name is unresolved.
    unknown_class: bool,
    /// The object may be any module ([`Extractor::any_module`] of `var`): a write is one of a
    /// name of a module heki does not name.
    any_module: bool,
    /// The object's classes are heki's guess at its type ([`Extractor::guessed_classes`]), not
    /// what a declaration or a check states.
    guessed: bool,
}

/// The getter object a value of type `ty` is ([`Ty::Getter`]).
fn held_getter(ty: &Ty) -> Option<Getter> {
    match ty.through_open() {
        Ty::Getter(getter) => Some(getter.clone()),
        _ => None,
    }
}

/// The object a getter reads an attribute of: a variable, or a value heki knows by its type
/// alone (an item, or what reading the part of a dotted name before gave), `None` when unknown.
#[derive(Clone)]
enum ReadOn {
    Var(VarId),
    Item(VarId, Option<Ty>),
    Typed(Option<Ty>),
}

/// A field below a variable or item can have the same lifetime as its holder
/// without being the holder itself. Only the first field names a parameter path.
#[derive(Clone)]
enum GetterReceiver {
    Var(VarId),
    Item(VarId),
    Field(VarId, String),
    ItemField(VarId),
}

impl ReadOn {
    fn receiver(&self, field: Option<&str>) -> Option<GetterReceiver> {
        match (self, field) {
            (Self::Var(v), None) => Some(GetterReceiver::Var(*v)),
            (Self::Item(it, _), None) => Some(GetterReceiver::Item(*it)),
            (Self::Var(v), Some(name)) => Some(GetterReceiver::Field(*v, name.to_owned())),
            (Self::Item(it, _), Some(_)) => Some(GetterReceiver::ItemField(*it)),
            (Self::Typed(_), _) => None,
        }
    }
}

/// How a site uses the member a protocol declares ([`Extractor::declared_site`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Declared {
    /// A call of a method.
    Called,
    /// A read of a property, which calls its getter.
    Getter,
    /// An operator or a builtin running a special method.
    Special,
    /// A method handed on.
    HandedOn,
}

/// What heki knows of an attribute name it cannot read ([`UnresolvedWriteSite`]).
#[derive(Debug, Clone, Default)]
struct ComputedName {
    /// The parameter of the function the name is, as itself.
    param: Option<u8>,
    ends: Option<Box<NameEnds>>,
    /// [`UnresolvedWriteSite::names_function`].
    function: bool,
}

/// Which classes a write under a name heki cannot read may add an attribute to
/// ([`Unresolved::Name`] rather than [`Unresolved::Existing`]).
#[derive(Debug, Clone, Copy)]
enum Adds<'s> {
    /// Every class: the name is computed at run time.
    Any,
    /// Those that not every one of these classes is or derives from: the name is a key of the
    /// namespace of an instance of one of them, or a field one declares
    /// ([`AttrName::KeyOf`]).
    UnlessKeysOf(&'s [String]),
    /// None: the write removes the attribute.
    Nothing,
}

impl Adds<'_> {
    fn to(self, project: &resolver::ProjectDecls, class: &str) -> bool {
        match self {
            Self::Any => true,
            Self::UnlessKeysOf(sources) => {
                !(sources.iter()).all(|s| project.keys_exist_in(s, class))
            }
            Self::Nothing => false,
        }
    }
}

/// `obj.<attr>` with project-class `obj` (or `obj["key"]` with a `TypedDict` `obj`).
#[derive(Debug, Clone, PartialEq)]
struct ObjAttr {
    /// The project classes `obj` may be an instance of.
    classes: Vec<String>,
    /// The attribute (the key of a `TypedDict`).
    attr: String,
    /// The variable is the load itself (not a copy / phi of it).
    direct: bool,
    /// The parameters `obj` may be (as itself).
    obj_params: u64,
    /// `obj` is an instance the function constructs (`TypedFieldWriteSite::fresh`).
    fresh: bool,
    /// Where `obj` comes from (`MUT208`).
    reach: Reach,
    /// `obj` itself, unless phi inputs load the attribute from different objects.
    holder: Option<VarId>,
}

/// An entry (at any depth) of the container `obj.<attr>` holds: `obj.attr["k"]`,
/// `obj.attr["k"][i]`, through copies and agreeing phis.
#[derive(Debug, Clone, PartialEq)]
struct ItemOf {
    /// The project classes of the object holding the container.
    classes: Vec<String>,
    attr: String,
    /// The first key below the attribute and where it comes from ([`Extractor::entry_key`];
    /// `TypedFieldWriteSite::key`, `key_from`). An entry is one entry: a key heki cannot tell,
    /// also one that differs between phi inputs, is [`EntryKey::Unknown`].
    key: (Option<String>, EntryKey),
    obj_params: u64,
    fresh: bool,
    reach: Reach,
    holder: Option<VarId>,
    /// The items of the container (`obj.attr`) when it is an instance holding items
    /// ([`Extractor::items_of`]): the entry is one of them too. Phi inputs may read the
    /// container through loads of their own, so a join keeps these facts, not the load.
    items: Option<Box<ObjAttr>>,
}

/// What every value a function binds to one of its closure cells is, as its alias maps join
/// them (a read of the cell in a nested scope is a phi of the bindings): the container an
/// attribute of an object holds, of a project class or of unknown class, an entry of one, or the
/// namespace of an object (`obj.__dict__`). The object is none of the nested scope's own: no
/// parameter of it, constructed nowhere in it.
struct CellAlias {
    attr: Option<ObjAttr>,
    item: Option<ItemOf>,
    dict: Option<Owner>,
    /// The attribute of an object that is no instance of a project class whose container (or
    /// an entry of it) every binding holds ([`Extractor::held_container`]).
    held: Option<HeldContainer>,
}

/// The attribute, of an object heki ties to no instance of a project class, whose container a
/// value holds ([`Extractor::held_container`]): a change of the container in place writes the
/// attribute.
#[derive(Debug, Clone, PartialEq, Eq)]
struct HeldContainer {
    holder: AttrHolder,
    attr: String,
    /// The key of the entry of the container the value is in (`obj.attr["k"]`, also below it,
    /// `obj.attr["k"][name]`), or `None` for the container itself.
    entry: Option<(Option<String>, EntryKey)>,
}

impl HeldContainer {
    /// The container that both `self` and `other` hold, or an entry of it under a key heki
    /// cannot tell when their keys differ.
    fn joined(mut self, other: &Self) -> Option<Self> {
        if self.holder != other.holder
            || self.attr != other.attr
            || self.entry.is_some() != other.entry.is_some()
        {
            return None;
        }
        if self.entry != other.entry {
            self.entry = Some((None, EntryKey::Unknown));
        }
        Some(self)
    }
}

/// What holds the attribute of a [`HeldContainer`].
#[derive(Debug, Clone, PartialEq, Eq)]
enum AttrHolder {
    /// An object of unknown class.
    Untyped,
    /// The class object of a project class by name (`Client`): the attribute is a class
    /// attribute.
    Class(String),
    /// A value that may be any module (`sys.modules[name]`): the attribute is a name of a module
    /// heki cannot name.
    AnyModule,
    /// The project module of this name: the attribute is a name of its namespace.
    Module(String),
}

/// The [`CellAlias`] of the cells the functions of one module summarized so far bind. The
/// builder numbers a function before the scopes nested in it, so the functions enclosing a
/// scope are summarized before it.
type CellAliases = FxHashMap<CellKey, CellAlias>;

/// The object a typed write changes, as its write site records it.
#[derive(Debug, Clone, Copy, Default)]
struct Written {
    /// `TypedFieldWriteSite::obj_params`.
    params: u64,
    /// `TypedFieldWriteSite::fresh`.
    fresh: bool,
    /// Where it comes from (`MUT208`).
    reach: Reach,
    /// The variable holding it, for its construction query (`None`: no single variable).
    holder: Option<VarId>,
}

impl Owner {
    fn written(&self) -> Written {
        Written {
            params: self.may_params,
            fresh: self.fresh,
            reach: self.reach,
            holder: self.var,
        }
    }
}

impl ObjAttr {
    fn written(&self) -> Written {
        Written {
            params: self.obj_params,
            fresh: self.fresh,
            reach: self.reach,
            holder: self.holder,
        }
    }
}

impl ItemOf {
    fn written(&self) -> Written {
        Written {
            params: self.obj_params,
            fresh: self.fresh,
            reach: self.reach,
            holder: self.holder,
        }
    }
}

/// The local facts of one function, or of a class body it runs ([`Extractor::run`]).
struct Extracted {
    summary: EffectSummary,
    sites: Vec<CallSite>,
    flow: Option<FuncFlow>,
    /// [`FileSummary::reference_sites`].
    references: Vec<CallSite>,
    /// [`Extractor::references_open`].
    references_open: bool,
    /// [`FileSummary::external_accesses`].
    external: Vec<ExternalAccess>,
    /// The [`CellAlias`] of the closure cells the function binds.
    cells: Vec<(CellKey, CellAlias)>,
    /// The instructions that may remove a kept value ([`OptInFacts::kept_values`]).
    kept_points: Vec<cache_flow::KeptPoint>,
    /// The values of the function's variables ([`TypeCtx::infer`]).
    types: FxHashMap<VarId, Val>,
    /// [`FileSummary::blind_calls`].
    blind: Vec<BlindCall>,
    /// The calls importing a module by name ([`FileSummary::imports`]).
    imports: Vec<ImportSite>,
    /// [`crate::imports::ModuleImports::loads_dynamically`], of the function's own body.
    loads_dynamically: bool,
    /// [`crate::imports::ModuleImports::modules_placed`], of the function's own body.
    modules_placed: BTreeSet<NamedModule>,
    /// [`FileSummary::unawaited_handoffs`].
    unawaited: Vec<UnawaitedHandoff>,
    /// What calling each of [`Extractor::passed_values`] runs ([`Extractor::passed_function`]).
    passed_functions: Vec<Option<Vec<FuncKey>>>,
    /// [`Extractor::forwarded_callees`].
    forwards_to: Option<Vec<FuncKey>>,
    /// The local fact of [`crate::OptInTables::fresh_returns`].
    fresh_return: Option<fresh::FreshReturn>,
    /// [`Extractor::class_runs`].
    class_runs: FxHashMap<FunctionId, OnEveryReturn>,
}

/// The points of a function that read one `self` attribute ([`Extractor::self_read_points`]).
#[derive(Default)]
struct SelfReadPoints<'a> {
    /// The loads whose value is read as a whole.
    whole: Vec<Position>,
    /// Per constant key, the item loads of a value read only through such loads.
    keyed: BTreeMap<&'a str, Vec<Position>>,
}

/// A typed write site waiting for the answer of its construction query.
struct PendingSite {
    site: TypedFieldWriteSite,
    query: usize,
    rebinds: bool,
}

/// A class, one of its attributes, and the class of a value there ([`BindingTests::tests`]).
type BoundKey = (String, String, String);

/// What the stores of a module into the attributes of its classes' instances tell of the values
/// a read of those attributes finds, kept in the module's [`TypeCtx`] as the calls on such
/// values ask for it ([`Extractor::binding_guards`]).
#[derive(Default)]
pub(crate) struct BindingTests {
    /// By class, attribute, and class of the value there: [`Extractor::bound_tests`].
    tests: RefCell<FxHashMap<BoundKey, Rc<[InputGuard]>>>,
    /// By class and attribute: [`Extractor::bound_once`].
    bound_once: RefCell<FxHashMap<(String, String), bool>>,
    /// The stores of the module's code by the attribute they name, those that may name any
    /// under `None` ([`prepare_binding_tests`]).
    stores: OnceCell<FxHashMap<Option<String>, NamedStores>>,
    /// The input tests holding at each store a method makes through `self` in an attribute
    /// whose stores bind values of several classes, by function and block
    /// ([`prepare_binding_tests`]).
    at_stores: OnceCell<FxHashMap<(usize, BlockId), Vec<InputGuard>>>,
}

/// What the tests a call's block establishes make of one target of a call running one of several
/// ([`Extractor::held_alternatives`]).
#[derive(Clone, Copy, PartialEq, Eq)]
enum TargetHeld {
    Runs,
    /// The call leaves it out ([`CallSite::left_out`]).
    LeftOut,
    /// It does not run at the call.
    RuledOut,
}

/// The stores of one attribute name ([`BindingTests::stores`]): through `self` in a method, by
/// the method's class, and through another receiver.
#[derive(Default)]
struct NamedStores {
    own: FxHashMap<String, Vec<AttrBinding>>,
    other: Vec<AttrBinding>,
}

/// A store or deletion of an attribute in the module's code ([`prepare_binding_tests`]).
struct AttrBinding {
    /// The function, by its position among the module's functions, and the block of the store.
    function: usize,
    block: BlockId,
    /// The class of the method whose `self` the store goes through, `None` for another receiver.
    own: Option<String>,
    /// For another receiver: the classes it may be an instance of, `None` where heki does not
    /// know them.
    receiver: Option<Vec<String>>,
    /// The classes of the value stored, `None` where heki does not know them, none for a value
    /// that never arrives (`None`) and for a deletion.
    classes: Option<Vec<String>>,
    /// The method is the constructor (`__init__`, `__post_init__`).
    init: bool,
    deletes: bool,
}

/// Whether the outcome of `test` on a value stays while the value is bound: its identity with
/// `None`, its class, or its equality to literals, not its truth or its attributes, which a
/// change in place may alter ([`Extractor::bound_tests`]).
fn lasts(test: &GuardTest) -> bool {
    matches!(
        test,
        GuardTest::IsNone | GuardTest::IsInstance(_) | GuardTest::Equals(_)
    )
}

/// The classes of the instances a value of `value` may be, `None` where heki does not know
/// them.
fn known_classes(value: Option<Val>) -> Option<Vec<String>> {
    let classes = value.map(|v| v.instance_classes().to_vec());
    classes.filter(|c| !c.is_empty())
}

/// Index what [`Extractor::binding_guards`] reads of the module before its functions are
/// summarized ([`BindingTests`]): its stores of attributes, and the input tests at each store a
/// method makes through `self` in an attribute whose stores bind values of several classes, one
/// guard analysis per such method. A module whose classes hold no such attribute indexes nothing.
fn prepare_binding_tests(
    cx: &TypeCtx<'_>,
    path: &Path,
    contracts: Option<&dyn Contracts>,
    opt_in: OptInFacts,
    cell_aliases: &CellAliases,
) {
    let several = |s: &AttrStore| match s {
        AttrStore::Established(t) | AttrStore::Of(t) => {
            known_classes(t.val()).is_some_and(|classes| classes.len() > 1)
        }
        AttrStore::Open => false,
    };
    let united: FxHashSet<&str> = (cx.module.classes.values())
        .flat_map(|c| c.attr_stores.iter())
        .filter(|(_, s)| several(s))
        .map(|(a, _)| &**a)
        .collect();
    let mut stores: FxHashMap<Option<String>, NamedStores> = FxHashMap::default();
    let mut at_stores: FxHashMap<(usize, BlockId), Vec<InputGuard>> = FxHashMap::default();
    let functions = cx.ir().functions.iter().enumerate();
    for (function, f) in functions.filter(|_| !united.is_empty()) {
        let found = function_stores(cx, function, f);
        let united_store = |(n, s): &&(Option<String>, AttrBinding)| {
            s.own.is_some() && !s.init && n.as_deref().is_some_and(|n| united.contains(n))
        };
        let bound: Vec<BlockId> = found
            .iter()
            .filter(united_store)
            .map(|(_, s)| s.block)
            .collect();
        if !bound.is_empty() {
            let shape = FnShape::new(f);
            let key = FuncKey {
                module: cx.module_name().to_owned(),
                qualname: func_qualname(f).to_owned(),
            };
            let binder = Extractor::new(&shape, &key, cx, path, contracts, opt_in, cell_aliases);
            let inputs = binder.guard_inputs();
            for block in bound {
                let facts = || binder.guards.facts_at(&inputs, block);
                at_stores.entry((function, block)).or_insert_with(facts);
            }
        }
        for (name, store) in found {
            let named = stores.entry(name).or_default();
            match store.own.clone() {
                Some(class) => named.own.entry(class).or_default().push(store),
                None => named.other.push(store),
            }
        }
    }
    let _ = cx.binding_tests.stores.set(stores);
    let _ = cx.binding_tests.at_stores.set(at_stores);
}

/// The stores and deletions of attributes the function `f` (the `function`-th of its module)
/// makes ([`prepare_binding_tests`]), each with the attribute it names, `None` for one that
/// may name any: a name heki cannot read, or a write through a namespace the function loads.
fn function_stores(
    cx: &TypeCtx<'_>,
    function: usize,
    f: &IrFunction,
) -> Vec<(Option<String>, AttrBinding)> {
    let insts = || (f.blocks.iter()).flat_map(|b| b.insts.iter().map(move |i| (b.id, i)));
    let may_store = |kind: &InstKind| match kind {
        InstKind::AttrStore { .. } | InstKind::AttrDelete { .. } => true,
        InstKind::AttrLoad { attr, .. } => attr == "__dict__",
        InstKind::Call { callee, .. } => {
            callee.ends_with("setattr") || callee.ends_with("delattr") || callee.ends_with("vars")
        }
        InstKind::MethodCall { method, .. } => {
            matches!(method.as_str(), "__setattr__" | "__delattr__")
        }
        _ => false,
    };
    if !insts().any(|(_, i)| may_store(&i.kind)) {
        return Vec::new();
    }
    let inferred = cx.infer_types(f);
    let vals = inferred.vals();
    let defs: FxHashMap<VarId, &Inst> = insts()
        .filter_map(|(_, i)| Some((i.kind.dst()?, i)))
        .collect();
    let def = |v: VarId| defs.get(&v).copied();
    let key = |v: VarId| stores::key_name(cx, f, v, &def, &vals);
    let method = (cx.owner_fqn(f))
        .filter(|_| !f.has_decorator(&["staticmethod", "classmethod"], heki_ast::Branches::Any));
    let selfs = match (&method, f.params.first()) {
        (Some(_), Some(p)) => self_aliases(f, p.var),
        _ => FxHashSet::default(),
    };
    let mut uses: FxHashMap<VarId, Vec<&InstKind>> = FxHashMap::default();
    for (_, i) in insts() {
        for v in i.kind.operands() {
            uses.entry(v).or_default().push(&i.kind);
        }
    }
    // The namespace a load gives, and the copies holding it (`state = vars(obj)`).
    let namespace = |dst: VarId| {
        let copies = uses
            .get(&dst)
            .into_iter()
            .flatten()
            .filter_map(|k| match k {
                InstKind::Copy { dst, .. } => Some(*dst),
                _ => None,
            });
        copies.chain([dst]).collect::<FxHashSet<VarId>>()
    };
    let writes_through = |dst: VarId| {
        let ns = namespace(dst);
        (ns.iter().filter_map(|v| uses.get(v)).flatten()).any(|kind| {
            !matches!(
                stores::namespace_op(kind, &ns, key),
                stores::NamespaceOp::Reads
            )
        })
    };
    let value_classes = |v: VarId| match inferred.stored(v) {
        None => Some(Vec::new()),
        Some(t) => known_classes(t.and_then(Ty::val)),
    };
    let mut out = Vec::new();
    for (block, inst) in insts() {
        let (obj, name, classes, deletes) = match stores::attr_op(&inst.kind, |v| vals.get(&v), key)
        {
            Some(stores::AttrOp::Store {
                obj, name, value, ..
            }) => (obj, name, value_classes(value), false),
            Some(stores::AttrOp::Delete { obj, name }) => (obj, name, Some(Vec::new()), true),
            Some(stores::AttrOp::Namespace { dst, obj }) if writes_through(dst) => {
                (obj, AttrName::Unknown, None, false)
            }
            _ => continue,
        };
        let name = match name {
            AttrName::Named(n) => Some(n.into_owned()),
            _ => None,
        };
        let store = AttrBinding {
            function,
            block,
            own: method.clone().filter(|_| selfs.contains(&obj)),
            receiver: known_classes(vals.get(&obj).cloned()),
            classes,
            init: matches!(f.name.as_str(), "__init__" | "__post_init__"),
            deletes,
        };
        out.push((name, store));
    }
    out
}

struct Extractor<'a> {
    f: &'a IrFunction,
    shape: &'a FnShape<'a>,
    key: &'a FuncKey,
    cx: &'a TypeCtx<'a>,
    path: &'a Path,
    types: FxHashMap<VarId, Val>,
    /// The types of the function's values with their arguments (`list[Model]`, `set[str]`).
    inferred: std::rc::Rc<crate::infer::Inferred>,
    /// The values `isinstance` checks give variables in the blocks they guard.
    narrowed: crate::infer::NarrowedVals,
    /// The classes each `isinstance` check names, by its second argument.
    isinstance_classes: FxHashMap<VarId, Vec<String>>,
    /// Defining instruction of each variable.
    defs: FxHashMap<VarId, &'a Inst>,
    /// The blocks a run can reach and the edges it can take.
    live: ownership::Live,
    /// Instructions using each variable as an operand.
    uses: FxHashMap<VarId, Vec<&'a InstKind>>,
    /// The variables a phi or a block's terminator reads (`return v`, a branch on `v`).
    flow_uses: OnceCell<FxHashSet<VarId>>,
    /// The names the function binds itself ([`resolver::TypeCtx::local_names`]).
    local_names: OnceCell<resolver::LocalNames>,
    self_vars: FxHashSet<VarId>,
    param_alias: FxHashMap<VarId, (u8, Option<String>)>,
    /// One-level slots of parameters: `p.a` / `p["k"]` of parameter `p` itself, through copies
    /// and agreeing phis (`EffectSummary::inplace_param_slots`).
    param_slot_alias: FxHashMap<VarId, (u8, Slot)>,
    /// Shallow copies of a parameter, or of the object `p.a` holds (`copy.copy(p)`, `dict(p)`,
    /// `p.copy()`, `{**p}`), through copies and agreeing phis: a new object holding what the
    /// original holds, so a change below its top level changes the parameter, as one below
    /// `param_alias`'s entry would, and a change of its own top level does not.
    param_copy_alias: FxHashMap<VarId, (u8, Option<String>)>,
    /// The instructions (block, index) that write an attribute of a parameter (or of a shallow
    /// copy of one) only to fill a memo or to initialize it lazily (`memo_param_paths`).
    memo_fills: FxHashSet<(BlockId, usize)>,
    /// `self.<attr>` aliases: `var -> attr`.
    self_attr_alias: FxHashMap<VarId, String>,
    /// `obj.<attr>` with project-class `obj`.
    obj_attr_alias: FxHashMap<VarId, ObjAttr>,
    /// What the closure cells of the functions enclosing this one hold.
    cell_aliases: &'a CellAliases,
    /// `x.__dict__` -> owner of `x`.
    dict_of: FxHashMap<VarId, Owner>,
    /// Entries of the containers that project-class attributes hold (`WriteKind::ItemMut`),
    /// decided by [`Self::build_entry_aliases`].
    item_alias: FxHashMap<VarId, ItemOf>,
    /// The calls and property reads giving back an entry of the container an attribute of an
    /// object they are handed holds ([`Self::returned_entry`]): `dst -> (holder, attr, key)`.
    returned_entries: FxHashMap<VarId, (VarId, String, String)>,
    /// Parameters (bit `i`: parameter `i < 64`) each variable may be, through copies and phis
    /// (any input): the may-alias counterpart of `param_alias`'s `(i, None)` entries.
    may_params: FxHashMap<VarId, u64>,
    /// The value each instruction's result is the object of, as itself ([`Self::same_object`]).
    same_objects: FxHashMap<VarId, VarId>,
    /// The values a call handed back as itself (`typing.cast`, a project function returning its
    /// parameter), directly or through the same objects and phis (any input): a type checker
    /// types them by that call, not by the annotation of what was handed in.
    retyped: FxHashSet<VarId>,
    /// Instances the function constructs by calling a project class (`Model(...)`,
    /// `cls(...)`), through copies and phis whose every input is one (`a = A(x) if c else
    /// A(y)`): `TypedFieldWriteSite::fresh`.
    fresh: FxHashSet<VarId>,
    /// Attributes the function assigns or deletes on any object.
    stored_attrs: Vec<&'a str>,
    /// The inputs (`GuardSubject` as `(param, attr)`) whose object the function changes in
    /// place somewhere, so its state at a later test is not the caller's ([`Self::changed_inputs`]).
    changed_inputs: FxHashSet<(u8, Option<String>)>,
    /// The variables a nested scope stores in only through calls of functions the function
    /// makes, with the values holding those functions ([`Self::cell_stores`]).
    cell_stores: FxHashMap<&'a str, Vec<VarId>>,
    /// The block and phi defining each phi variable (`GuardInputs::phis`).
    phis: OnceCell<FxHashMap<VarId, (BlockId, &'a PhiNode)>>,
    /// The function's integer constants (`capacity`), built on first use.
    ints: OnceCell<heki_ir::FnIndex<'a>>,
    /// What the queue capacity walks of the function's values found so far.
    capacity_walks: RefCell<capacity::Walks>,
    /// The loops around each block.
    around: OnceCell<Vec<Vec<&'a NaturalLoop>>>,
    /// The positions where the function certainly holds a lock ([`Self::lock_held_at`]).
    lock_held: OnceCell<FxHashSet<Position>>,
    /// Where the function certainly holds thread locks (`EFF117`, [`Self::thread_lock_points`]).
    thread_locks: OnceCell<guarded::LockPoints>,
    /// The steps of the reads of the threads the function makes ([`guarded::one_thread`]),
    /// shared by all of them.
    one_thread_steps: OnceCell<Budget>,
    /// The values the function's calls making one thread object give (`EFF117`,
    /// [`guarded::object_starts`]).
    thread_objects: Vec<VarId>,
    /// Where the function runs shielded from cancellation (`EFF118`, [`Self::shield_here`]).
    shields: OnceCell<cancellation::ShieldPoints>,
    /// The budget of the walks after the function's re-delivery checkpoints (`EFF118`, its own:
    /// they never spend the budget of the walks other rules read).
    redelivery_budget: OnceCell<Budget>,
    /// The blocks acquiring each lock (`locks::BlockTests::common`).
    lock_blocks: std::collections::BTreeMap<ObjRef, BTreeSet<BlockId>>,
    /// The points that may take a lock (a `with`, an `acquire()`) every normal return has
    /// passed (filled with [`Self::must_run`], `LockAcquire::on_every_return`).
    takes_on_every_return: FxHashSet<(BlockId, usize)>,
    /// The tests of state on every path to each block (`EFF109`).
    state_tests: OnceCell<locks::BlockTests>,
    /// The blocks a run on Windows may reach (`EFF125`, [`Self::windows_reached`]).
    windows: OnceCell<FxHashSet<BlockId>>,
    guards: LocalGuards,
    summary: EffectSummary,
    sites: Vec<CallSite>,
    /// The calls of catalog entries with `raises` rows ([`Self::raise_facts`]).
    raise_calls: Vec<raises::CatalogCall>,
    /// The function's own outliving effects by instruction ([`raises::MayRaise::around`]).
    effect_points: Vec<(Position, raises::Targets)>,
    /// [`raises::MayRaise::exits_with_one`]: a `return 1` or a `sys.exit(1)` was seen.
    exits_with_one: bool,
    /// Resolved callee of every `Call` / `MethodCall` by position (for the iteration flow).
    callees: FxHashMap<(BlockId, usize), Callee>,
    /// Whether each call of a held callable (a bound method, `m = obj.method; m(...)`, or a
    /// `functools.partial` object made here), which resolves past the type of the value it
    /// calls, has as its targets every implementation it can run, by position
    /// ([`Self::targets_complete_at`]).
    held_calls_complete: FxHashMap<Position, bool>,
    /// [`GuardInputs::call_classes`], computed before the instructions are visited.
    call_classes: FxHashMap<VarId, crate::ConstClass>,
    /// The calls of a value that is one of several callables (`step = keep if deep else
    /// obj.method`): each alternative's site is one the call may not run, so none is complete.
    alternative_calls: FxHashSet<Position>,
    /// While [`Self::one_of_calls`] records a call's target: which one it is.
    one_of: Option<crate::OneOfTarget>,
    /// While [`Self::one_of_calls`] records a library target the call leaves out
    /// ([`Self::held_alternatives`]): its site is kept ([`CallSite::left_out`]), its effects are
    /// none of the function's.
    left_out: bool,
    /// The project calls (`Call` / `MethodCall`), for the sites of the objects they return.
    project_calls: Vec<ProjectCall>,
    contracts: Option<&'a dyn Contracts>,
    /// Call results and attribute reads the function may return, with the step from each to the
    /// returned value (`MUT202` return flow).
    returned: FxHashMap<VarId, ReturnStep>,
    /// The exits through which each value of `returned` is returned ([`readonly::Returned::step_exits`]).
    returned_exits: FxHashMap<VarId, u64>,
    /// The block of each exit returning a value, by its bit ([`readonly::Returned::exits`]).
    exit_blocks: Vec<BlockId>,
    /// The bits of every exit returning a value.
    all_exits: u64,
    /// The flows of the values the returned value holds or reads at a position
    /// ([`readonly::Returned::flows`]).
    returned_flows: FxHashMap<VarId, Vec<ItemFlow>>,
    /// The positions where the function returns tuple displays.
    returned_tuples: ReturnedItems,
    /// Position (block, instruction index) of the instruction being visited.
    pos: (BlockId, usize),
    /// The blocks the entry reaches without an exception edge (`Self::in_cleanup`).
    normal_blocks: OnceCell<Vec<bool>>,
    /// The class line of the method's own class (`Self::own_line`).
    own_line: OnceCell<Option<SharedLine>>,
    /// How many lambdas the function makes (`Self::shares_its_name`).
    lambdas: OnceCell<usize>,
    /// The points `MUT208` describes (`Some` when an `invalidation` contract is configured).
    events: Option<Events>,
    /// Contracts naming this function an exempt writer (`MUT208`), matched at its first write
    /// to a contract target.
    exempt: Option<u64>,
    /// Where each variable's object comes from among the objects that existed before the call
    /// (`MUT208`; empty unless an `invalidation` contract is configured).
    reach: FxHashMap<VarId, Reach>,
    /// The module globals and closure cells each value may be reached from
    /// ([`Self::global_roots`]), on the function's tables and budget.
    roots: Closure<VarId, KeySet<Root<'a>>>,
    /// The shared state each value may be reached from, as far as one name
    /// ([`Self::reached_state`]).
    global_reach: Closure<VarId, Reached>,
    /// The changes of objects [`Self::change_object`] recorded: the value, the span, and how
    /// many changes of shared state were recorded before it ([`Self::add_object_changes`]).
    /// The last part is the shared state the object was found to be reached from when the
    /// change was recorded, which a change the walk of the changes does not finish keeps.
    object_changes: Vec<(VarId, Span, usize, Reached)>,
    /// The ways each mapping a call reads the entries of may be built, by its copy root
    /// ([`Self::mapping`]).
    mappings: RefCell<FxHashMap<VarId, keywords::Ways>>,
    /// What [`Self::may_hold_unstored`] found for each value it walked through.
    unstored: RefCell<FxHashMap<VarId, bool>>,
    /// The budget of the walks over the function's values ([`Self::global_roots`],
    /// [`Self::mapping`], [`Self::element_paths`], [`Self::entry_params`]) and of the mapping
    /// entries calls bind ([`Self::keyword_ways`]).
    walk_budget: Budget,
    /// One allowance for expanding held getter names and keys at all their uses.
    getter_budget: OnceCell<Budget>,
    /// Bytes of parameter paths copied out of the shared walk into receiver origins.
    receiver_paths: OnceCell<Budget>,
    /// Each resolved itemgetter call's result and the variable it subscripts.
    getter_items: FxHashMap<VarId, VarId>,
    /// What the function may rebind (set by `build_aliases`).
    rebound: OnceCell<Rebound<'a>>,
    /// The parameter and copy aliases of the values whose items the function stores, deletes,
    /// or adds ([`Self::keeps_items`]).
    items_changed: OnceCell<FxHashSet<(u8, Option<String>)>>,
    /// The containers the function puts objects in or takes them out of ([`Self::builds_items`]):
    /// their copy roots, and the parameter attributes they are.
    filled: OnceCell<Filled>,
    /// The parameters whose items or elements each value may be, or be below
    /// ([`Self::element_paths`]), on the function's tables and budget.
    elements: ElementWalks<KeySet<(u8, String)>>,
    /// The parameters whose entries each value may be as part of the container
    /// ([`Self::entry_params`]), on the function's tables and budget.
    entries: ElementWalks<Or>,
    /// The parameters whose items each value may be, or be below, reached other than by
    /// iterating the parameter ([`Self::indexed_params`]), on the function's tables and budget.
    indexed: ElementWalks<Or>,
    /// Allocations, escapes, and construction queries (`construction`).
    rec: Recorder,
    pending_sites: Vec<PendingSite>,
    /// The instruction of each of the function's own typed write sites, by the site's span, while
    /// `EFF117`'s facts are computed ([`guarded::GuardFacts::locked_field_writes`]).
    typed_write_at: Vec<(Span, (BlockId, usize))>,
    /// `(call site, callee, parameter, query)`: arguments waiting for `ArgOrigin::new_object`.
    pending_args: Vec<(usize, usize, usize, usize)>,
    /// An unresolved method may later bind the helper's parameter to its receiver.
    pending_receivers: Vec<(usize, usize)>,
    /// The origins of a callee's parameters while a call binds them, kept from call to call:
    /// each bound callee takes a copy of its exact length, so no call allocates room it then
    /// gives back (`release_spare_capacity`).
    param_origins: Vec<ArgOrigin>,
    /// Unresolved writes waiting for the answer of their construction query.
    pending_unresolved: Vec<(UnresolvedWriteSite, usize)>,
    /// Whether the construction queries can be answered with anything but "no": the function
    /// allocates (a call returning a project-class instance, a copy), or it is a private helper
    /// (its writes to its parameters are reported at callers that may hand it new objects), or an
    /// effect boundary judges the objects the calls into a function hand it
    /// ([`Contracts::judges_handed_objects`]) and the function has parameters or allocates.
    track: bool,
    /// Variables that may hold what a call returns that may be a new object (a superset of the
    /// allocations `Recorder` learns while visiting), through copies and phis: only they and the
    /// parameters are asked about.
    maybe_new: FxHashSet<VarId>,
    /// The items of the tuple and list displays an assignment only unpacks (`a, b = X(), Y()`),
    /// each with the element of the display it is, and those displays: what binds the targets
    /// is the elements, the display is never seen ([`Self::build_unpacked_displays`]).
    unpacked: FxHashMap<VarId, VarId>,
    unpacked_displays: FxHashSet<VarId>,
    /// The stores into containers that may be ones a constructor made ([`Escape::Added`]), by
    /// position, for the check after the visit of whether they hand the value to code of the
    /// project.
    added: FxHashMap<crate::construction::Pos, AddedBy>,
    /// What a construction of each project class keeps of its instance, decided once per class
    /// and form of call for the function ([`Self::constructor`]).
    constructors: RefCell<FxHashMap<(Box<str>, bool), Constructor<'a>>>,
    /// [`Contracts::ownership`]: the facts only ownership contracts read are computed.
    ownership: bool,
    /// Methods run by a builtin or a getter at this instruction. Resolve the reads during
    /// the visit and make their calls once the instruction's own sites are complete.
    pending_methods: Vec<ImplicitMethod>,
    /// The opt-in facts the enabled rules read.
    opt_in: OptInFacts,
    /// Per call instruction, whether the function has made it whenever it returns normally
    /// (filled before the visit when an enabled rule reads [`EffectSummary::must_exec`]).
    must_run: FxHashMap<(BlockId, usize), OnEveryReturn>,
    /// The blocks no path reaches (filled with [`Self::must_run`]): a site made in one never
    /// runs ([`OnEveryReturn::unreached`]), whatever instruction it is made at.
    dead_blocks: FxHashSet<BlockId>,
    /// Per class body a `class` statement of the function runs, [`Self::must_run`] of that
    /// statement as a call of the body (filled with it).
    class_runs: FxHashMap<FunctionId, OnEveryReturn>,
    /// The catalog calls with an effect they have on every call that returns, and only then
    /// ([`ExecEffectKind::had_when_raised`]), that have not returned whenever the function
    /// returns: several of them may have together ([`Self::must_through_one_of`]). Each with
    /// the effect, the call's position, and its hop.
    returned_calls: Vec<(ExecEffectKind, Position, Arc<CallHop>)>,
    /// Where the patches the function applies are in force ([`CallSite::under_patch`]): all of
    /// it, or the spans each patch call starts.
    patched: Patched,
    /// [`KeyFacts`], built on first use.
    key_facts: OnceCell<KeyFacts<'a>>,
    /// The changes of checked containers of `self` the visit finds, recorded after it
    /// ([`Self::self_container_changes`]).
    self_changes: Vec<SelfChange>,
    /// [`Extractor::builtin_method_runs`]'s answers.
    builtin_methods: RefCell<FxHashMap<(String, String, BuiltinUse), bool>>,
    /// [`Contracts::references`]: the references handing a target on are extracted.
    references: bool,
    /// The walks of [`Self::reference_sites`] passed their budget: the function hands on
    /// project functions heki does not list.
    references_open: bool,
    /// The calls heki knows only by a declaration ([`Dispatch::declared_call`]).
    declared_calls: Vec<CallSite>,
    /// `(call, argument)`: a callable a library API runs (`Self::handed_callable`), and the one
    /// each `functools.partial` object it is holds, by the call handing it over.
    handed: FxHashSet<(VarId, VarId)>,
    /// The classes the function's `raise` statements construct ([`Self::raised_classes`]), with
    /// the span of the statement: called there, not handed on.
    raised: FxHashSet<(VarId, Span)>,
    /// The accesses outside the project that effect boundaries forbid
    /// (`FileSummary::external_accesses`).
    external: Vec<ExternalAccess>,
    /// [`Extracted::kept_points`].
    kept_points: Vec<cache_flow::KeptPoint>,
    /// Per variable, what the function establishes of its value's class
    /// ([`Self::established_values`]), built on first use.
    established: OnceCell<Vec<Built>>,
    /// The span and argument position of each callable a call is handed that has a project site
    /// of its own ([`Self::as_handed`]), built on first use.
    followed_callables: OnceCell<FxHashSet<(Span, u8)>>,
    /// The calls heki is blind to (`OptInTables::blind_spots`), with
    /// [`OptInFacts::blind_spots`] or [`OptInFacts::parameter_methods`].
    blind: Vec<BlindCall>,
    /// The calls importing a module by name, with [`OptInFacts::imports`].
    imports: Vec<ImportSite>,
    /// [`Extracted::loads_dynamically`], with [`OptInFacts::imports`].
    loads_dynamically: bool,
    /// [`Extracted::modules_placed`], with [`OptInFacts::imports`].
    modules_placed: BTreeSet<NamedModule>,
    /// The failures of the by-name imports the function's handlers take, built on first use.
    import_handlers: OnceCell<crate::imports::ImportHandlers<'a, 'a>>,
    /// The project functions handed to a library call that calls them without awaiting what
    /// they return (`OptInTables::unawaited_handoffs`), with
    /// [`OptInFacts::unawaited_handoffs`].
    unawaited: Vec<UnawaitedHandoff>,
    /// The arguments of the function's calls whose functions a scope of an effect boundary
    /// selects ([`Extracted::passed_functions`]).
    passed_values: Vec<VarId>,
    /// Whether the function is a lambda passed to a parameter whose functions a scope of an
    /// effect boundary selects ([`Extracted::forwards_to`]).
    forwarding: bool,
    /// The calls starting a party, with the object ending each, before the uses of those
    /// objects are read ([`EffectSummary::party_starts`], with [`OptInFacts::starts`]).
    pending_starts: Vec<starts::Pending<'a>>,
    /// The waits taking a timeout, `(call, symbol, what the call passes there)`, before the
    /// values are read ([`EffectSummary::waits`], with [`OptInFacts::waits`]).
    pending_waits: Vec<(Span, String, resolver::BoundArg)>,
    /// The arguments of project calls, `(call, callee, parameter, argument)`, before the values
    /// are read ([`waits::Handed`], with [`OptInFacts::waits`]).
    pending_handed: Vec<(Span, FuncKey, u8, VarId)>,
    /// The values of the clock calls the catalog tags (`time.monotonic()`), which a deadline
    /// adds a budget to, with [`OptInFacts::waits`].
    clock_values: FxHashSet<VarId>,
    /// The thread and process objects the function's calls make, each with the callable it
    /// runs once started (`threading.Thread(target=f)`, `[[calls_unawaited]]`), with
    /// [`OptInFacts::starts`].
    party_targets: FxHashMap<VarId, VarId>,
}

/// A literal lookup also needs to establish that the receiver is a dictionary.
/// For a known container the caller has already checked the class.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum BuiltinUse {
    DictLookup,
    KnownContainer { by_name: bool },
}

/// A key of a container as [`Extractor::key_present`] compares keys: the same variable through
/// copies, or the same constant (`self.items["k"]`).
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum KeyOf<'a> {
    Var(VarId),
    Const(&'a ConstLiteral),
}

/// The tests and reads of keys of the containers attributes of `self` hold, by attribute
/// ([`Extractor::key_present`]).
struct KeyFacts<'a> {
    /// Per key, the blocks dominated by a side of a branch on which the container holds the key,
    /// when the branch alone enters that side.
    sides: FxHashMap<String, FxHashMap<KeyOf<'a>, heki_ir::Dominated>>,
    /// The index of the first read of each key in each block.
    reads: FxHashMap<String, FxHashMap<(BlockId, KeyOf<'a>), usize>>,
}

/// A change of the checked container (`MUT113`) that `var` holds, `self.<attr>`.
struct SelfChange {
    var: VarId,
    attr: String,
    change: ContainerChange,
    span: Span,
}

/// The stores of a function to the attributes of `self` its changes change, and its reads of
/// attributes of `self` ([`Extractor::rebound_before`]).
struct Rebindings<'a> {
    stores: FxHashMap<&'a str, Rebinding>,
    /// The attribute each read reads, and where.
    reads: FxHashMap<VarId, (&'a str, Position)>,
}

/// The stores of a function to one attribute of `self`.
struct Rebinding {
    /// Whether every store is of a new object.
    all_new: bool,
    /// The index of the first store in each block.
    first_in_block: FxHashMap<BlockId, usize>,
    /// The blocks the stores' blocks dominate.
    dominated: heki_ir::Dominated,
}

/// A project call, for the sites of the object it returns (`SiteRole`).
/// A point of a function: (block, instruction index).
type Position = (BlockId, usize);

struct ProjectCall {
    /// Index of its `Call` site in `Extractor::sites`.
    site: usize,
    /// Where the call is.
    at: Position,
    /// The variable it defines.
    dst: VarId,
    /// Each callee with the parameter each argument variable binds.
    params: Vec<(FuncKey, Vec<(u8, VarId)>)>,
    /// The receiver its callees bind to their first parameter (a method's `self`, a property's
    /// object), which `params` leaves out.
    recv: Option<VarId>,
}

/// The object a value holds ([`CallObjects::object_of`]): a value, or an attribute read of one.
type Object<'s> = (VarId, Option<&'s str>);

/// The project calls of a function by span, and the object each of its values holds, for the
/// objects of a `ResultIteration`: built once per function, each value's object found once.
struct CallObjects<'x> {
    calls_at: FxHashMap<Span, Vec<&'x ProjectCall>>,
    /// The values a project call returns: a property read among them runs a getter, which may
    /// return a new object at each read.
    results: FxHashSet<VarId>,
    defs: &'x FxHashMap<VarId, &'x Inst>,
    shape: &'x FnShape<'x>,
    types: &'x FxHashMap<VarId, Val>,
    /// The method's own `self`, which `super()` is.
    self_var: Option<VarId>,
}

impl<'x> CallObjects<'x> {
    fn new(ex: &'x Extractor<'_>) -> Self {
        let mut calls_at: FxHashMap<Span, Vec<&'x ProjectCall>> = FxHashMap::default();
        for call in &ex.project_calls {
            calls_at
                .entry(ex.sites[call.site].span)
                .or_default()
                .push(call);
        }
        Self {
            calls_at,
            results: ex.project_calls.iter().map(|c| c.dst).collect(),
            defs: &ex.defs,
            shape: ex.shape,
            types: &ex.types,
            self_var: ex.f.params.first().map(|p| p.var),
        }
    }

    /// The iteration `between` steps the results of `calls`, with the objects of the loop's calls
    /// that the iterated calls bind to a parameter (numbered by their first loop call).
    fn iteration(&self, between: BetweenSteps, calls: &[(Span, &ProjectCall)]) -> ResultIteration {
        let arguments: Vec<Vec<(u8, Object<'_>)>> = calls
            .iter()
            .map(|(_, call)| {
                let bound = call
                    .params
                    .iter()
                    .flat_map(|(_, bound)| bound.iter().copied());
                let all = call.recv.map(|r| (0, r)).into_iter().chain(bound);
                all.filter(|(p, _)| *p < 64)
                    .map(|(p, v)| (p, self.object_of(v)))
                    .collect()
            })
            .collect();
        let bound: FxHashSet<Object<'_>> = arguments.iter().flatten().map(|(_, o)| *o).collect();
        let mut numbers: FxHashMap<Object<'_>, u32> = FxHashMap::default();
        let receivers: Vec<Option<u32>> = between
            .calls
            .iter()
            .map(|span| {
                let at = self.calls_at.get(span).into_iter().flatten();
                let firsts = at.filter_map(|c| {
                    c.recv.or_else(|| {
                        c.params
                            .iter()
                            .flat_map(|(_, bound)| bound)
                            .find(|(p, _)| *p == 0)
                            .map(|(_, v)| *v)
                    })
                });
                let object = firsts
                    .map(|v| self.object_of(v))
                    .find(|o| bound.contains(o))?;
                let next = u32::try_from(numbers.len()).unwrap_or(u32::MAX);
                Some(*numbers.entry(object).or_insert(next))
            })
            .collect();
        let mut results: Vec<IteratedResult> = calls
            .iter()
            .zip(arguments)
            .map(|((call, _), arguments)| IteratedResult {
                call: *call,
                arguments: arguments
                    .into_iter()
                    .filter_map(|(p, o)| Some((p, *numbers.get(&o)?)))
                    .collect(),
            })
            .collect();
        results.sort();
        let receivers = if receivers.iter().all(Option::is_none) {
            Vec::new()
        } else {
            receivers
        };
        ResultIteration {
            between,
            receivers,
            results,
        }
    }

    /// The object `var` holds, as far as the function's code tells: the value it copies, or an
    /// attribute read of one that runs no property getter (`self.registry` read twice is one
    /// object, as the containers `MUT113` checks are attributes of `self`).
    fn object_of(&self, var: VarId) -> Object<'x> {
        let value = self.copied_value(var);
        match self.defs.get(&value).map(|inst| &inst.kind) {
            Some(InstKind::AttrLoad { obj, attr, .. }) if !self.results.contains(&value) => {
                (self.copied_value(*obj), Some(attr.as_str()))
            }
            _ => (value, None),
        }
    }

    /// The value `var` copies, through `Copy`; `super()` is the method's own `self`. A phi merges
    /// different values.
    fn copied_value(&self, var: VarId) -> VarId {
        let root = self.shape.copy_root(var);
        match (self.types.get(&root), self.self_var) {
            (Some(Val::Super(_)), Some(first)) => first,
            _ => root,
        }
    }
}

/// Whether a decorator of `f` is one of `names` ([`ModuleDecls::decorator_is`]).
/// The builtin and standard library containers whose own methods and item stores change them in
/// place (`EffectSummary::param_inplace_sites`).
const BUILTIN_CONTAINERS: &[&str] = &[
    "builtins.list",
    "builtins.dict",
    "builtins.set",
    "builtins.bytearray",
    "collections.deque",
    "collections.OrderedDict",
    "collections.defaultdict",
    "collections.Counter",
];

/// Whether a decorator of `f` is one of `names` on every branch of a conditional one: each
/// fact read with it makes a claim stronger (the result is kept and handed out again).
fn decorated_as(module: &ModuleDecls, f: &IrFunction, names: &[&str]) -> bool {
    let every = heki_ast::Branches::Every;
    f.decorators
        .iter()
        .any(|d| module.decorator_is(d, names, every))
}

/// Whether `text` is a dotted name (`get`, `handler`, `self.on_done`).
fn is_dotted_name(text: &str) -> bool {
    text.split('.').all(|part| {
        part.chars()
            .next()
            .is_some_and(|c| c == '_' || c.is_alphabetic())
            && part.chars().all(|c| c == '_' || c.is_alphanumeric())
    })
}

impl Extractor<'_> {
    /// The class each call's result has exactly ([`GuardInputs::call_classes`]).
    fn call_classes_of(&self) -> FxHashMap<VarId, crate::ConstClass> {
        let insts = self.f.blocks.iter().flat_map(|b| &b.insts);
        insts
            .filter_map(|i| Some((i.kind.dst()?, self.call_result_class(&i.kind)?)))
            .collect()
    }

    /// The class every project function the call may run returns ([`ReturnFact::class`]), when
    /// they are every implementation the call can run and each is the function the call names:
    /// a class's construction runs `__init__`, and an instance's call its `__call__`.
    ///
    /// [`ReturnFact::class`]: crate::resolver::ReturnFact::class
    fn call_result_class(&self, kind: &InstKind) -> Option<crate::ConstClass> {
        let (name, value, on_method) = match kind {
            InstKind::MethodCall { recv, method, .. } => (method.as_str(), self.val(*recv), true),
            InstKind::Call {
                callee_var: Some(c),
                ..
            } => match self.val(*c) {
                value @ Some(Val::Ref(fqn)) => (fqn.rsplit('.').next()?, value, false),
                _ => return None,
            },
            _ => return None,
        };
        let callee = self.callee_of(kind);
        let Callee::Project(keys, _) = &callee else {
            return None;
        };
        let project = self.cx.project;
        let mut classes = keys.iter().map(|k| {
            let d = project.function_decl(k)?;
            let named = k.qualname.rsplit('.').next() == Some(name) && !d.reads_as_property();
            named.then(|| d.returns.as_deref()?.class).flatten()
        });
        let first = classes.next()??;
        if !classes.all(|c| c == Some(first)) {
            return None;
        }
        let complete = if on_method {
            self.cx.method_targets_complete(value, name, &callee)
        } else {
            self.cx.call_targets_complete(value, &callee)
        };
        complete.then_some(first)
    }
}

/// Where the patches a function applies are in force ([`CallSite::under_patch`]).
struct Patched {
    /// A patcher decorates the function, or its class for a `test` method.
    whole: bool,
    /// The span of each `with` statement entering a patcher, and from each other patch call to
    /// the end of the function.
    spans: Vec<Span>,
}

impl Patched {
    fn covers(&self, at: Span) -> bool {
        self.whole || (self.spans.iter()).any(|s| s.start <= at.start && at.end <= s.end)
    }
}

impl<'a> Extractor<'a> {
    /// The extractor, resolving the functions the arguments `values` of the function's calls
    /// hold ([`Extracted::passed_functions`]).
    fn with_passed_values(mut self, values: Vec<VarId>) -> Self {
        self.passed_values = values;
        self
    }

    /// The extractor, finding the functions the lambda it summarizes forwards to
    /// ([`Extracted::forwards_to`]) when `forwarding` is set.
    fn with_forwarding(mut self, forwarding: bool) -> Self {
        self.forwarding = forwarding;
        self
    }

    fn new(
        shape: &'a FnShape<'a>,
        key: &'a FuncKey,
        cx: &'a TypeCtx<'a>,
        path: &'a Path,
        contracts: Option<&'a dyn Contracts>,
        opt_in: OptInFacts,
        cell_aliases: &'a CellAliases,
    ) -> Self {
        let f = shape.f;
        let (types, narrowed, isinstance_classes, inferred) = cx.infer_flow(f);
        let mut defs = FxHashMap::default();
        let mut uses: FxHashMap<VarId, Vec<&InstKind>> = FxHashMap::default();
        let mut stored_attrs = Vec::new();
        for inst in f.blocks.iter().flat_map(|b| &b.insts) {
            if let Some(d) = inst.kind.dst() {
                defs.insert(d, inst);
            }
            if let InstKind::AttrStore { attr, .. } | InstKind::AttrDelete { attr, .. } = &inst.kind
            {
                stored_attrs.push(attr.as_str());
            }
            for op in inst.kind.operands() {
                uses.entry(op).or_default().push(&inst.kind);
            }
        }
        let is_method = f.owner_class_qualname.is_some()
            && !f.has_decorator(&["staticmethod", "classmethod"], heki_ast::Branches::Any);
        let self_vars = match (is_method, f.params.first()) {
            (true, Some(p)) => self_aliases(f, p.var),
            _ => FxHashSet::default(),
        };
        let summary = EffectSummary {
            is_async: matches!(f.kind, FunctionKind::Async | FunctionKind::AsyncGenerator),
            is_generator: is_generator_function(f, cx.module),
            makes_context_manager: crate::decorators::makes_context_manager(f, cx.module),
            is_cached_property: decorated_as(cx.module, f, &["cached_property"]),
            cached_per_arguments: readonly::unbounded_cache(&f.decorators, cx.module)
                .then(|| (0..f.params.len().min(64)).fold(0, |m, i| m | 1u64 << i)),
            kept: opt_in
                .kept_values
                .then(|| {
                    f.decorators.iter().find_map(|d| {
                        let symbol = cx.module.decorator_symbol(d)?;
                        let listed = cx.kb.cached_property(&symbol)?;
                        Some(ListedCache {
                            in_slot: listed.slot.is_some(),
                        })
                    })
                })
                .flatten()
                .map(|listed| {
                    Box::new(KeptFacts {
                        listed_cache: Some(listed),
                        ..KeptFacts::default()
                    })
                }),
            result_cache: decorated_as(cx.module, f, &["lru_cache", "cache"])
                .then_some(ResultCache::Decorator),
            owner_class_qualname: f.owner_class_qualname.clone(),
            decorators: f.decorators.clone(),
            decorator_may_replace: !keeps_returned_value(&f.decorators, cx.module),
            // `eval`, `exec`, `locals()`, frame introspection (Assumption A1): code heki cannot
            // follow runs here, or reads and changes this frame's state.
            unknown_calls: !f.a1_hazards.is_empty(),
            override_roles: contracts
                .map(|c| c.override_roles(key, cx.project))
                .filter(|roles| *roles != OverrideRoles::default())
                .map(Box::new),
            ..EffectSummary::default()
        };
        let live = ownership::Live::of(f, &defs);
        let scopes = narrowed.scopes();
        let mut ex = Self {
            f,
            shape,
            key,
            cx,
            path,
            types,
            narrowed,
            isinstance_classes,
            inferred,
            defs,
            live,
            uses,
            flow_uses: OnceCell::new(),
            local_names: OnceCell::new(),
            self_vars,
            param_alias: FxHashMap::default(),
            param_slot_alias: FxHashMap::default(),
            param_copy_alias: FxHashMap::default(),
            memo_fills: FxHashSet::default(),
            self_attr_alias: FxHashMap::default(),
            obj_attr_alias: FxHashMap::default(),
            cell_aliases,
            dict_of: FxHashMap::default(),
            item_alias: FxHashMap::default(),
            returned_entries: FxHashMap::default(),
            may_params: FxHashMap::default(),
            same_objects: FxHashMap::default(),
            retyped: FxHashSet::default(),
            fresh: FxHashSet::default(),
            stored_attrs,
            changed_inputs: FxHashSet::default(),
            cell_stores: FxHashMap::default(),
            phis: OnceCell::new(),
            ints: OnceCell::new(),
            capacity_walks: RefCell::default(),
            around: OnceCell::new(),
            lock_blocks: std::collections::BTreeMap::new(),
            takes_on_every_return: FxHashSet::default(),
            lock_held: OnceCell::new(),
            thread_locks: OnceCell::new(),
            one_thread_steps: OnceCell::new(),
            thread_objects: Vec::new(),
            shields: OnceCell::new(),
            raise_calls: Vec::new(),
            effect_points: Vec::new(),
            exits_with_one: false,
            redelivery_budget: OnceCell::new(),
            state_tests: OnceCell::new(),
            windows: OnceCell::new(),
            guards: LocalGuards::default(),
            summary,
            sites: Vec::new(),
            callees: FxHashMap::default(),
            held_calls_complete: FxHashMap::default(),
            call_classes: FxHashMap::default(),
            alternative_calls: FxHashSet::default(),
            one_of: None,
            left_out: false,
            project_calls: Vec::new(),
            own_line: OnceCell::new(),
            lambdas: OnceCell::new(),
            contracts,
            returned: FxHashMap::default(),
            returned_exits: FxHashMap::default(),
            exit_blocks: Vec::new(),
            all_exits: 0,
            returned_flows: FxHashMap::default(),
            returned_tuples: ReturnedItems::default(),
            pos: (BlockId(0), 0),
            normal_blocks: OnceCell::new(),
            events: contracts
                .filter(|c| c.invalidations() > 0)
                .map(|_| Events::default()),
            exempt: None,
            reach: FxHashMap::default(),
            roots: Closure::new(),
            global_reach: Closure::new(),
            object_changes: Vec::new(),
            mappings: RefCell::default(),
            unstored: RefCell::default(),
            walk_budget: Budget::of_function("summary::walks", f),
            getter_budget: OnceCell::new(),
            receiver_paths: OnceCell::new(),
            getter_items: FxHashMap::default(),
            rebound: OnceCell::new(),
            items_changed: OnceCell::new(),
            filled: OnceCell::new(),
            elements: ElementWalks::new(scopes),
            entries: ElementWalks::new(scopes),
            indexed: ElementWalks::new(scopes),
            rec: Recorder::default(),
            pending_sites: Vec::new(),
            typed_write_at: Vec::new(),
            pending_args: Vec::new(),
            pending_receivers: Vec::new(),
            param_origins: Vec::new(),
            pending_unresolved: Vec::new(),
            track: false,
            maybe_new: FxHashSet::default(),
            unpacked: FxHashMap::default(),
            unpacked_displays: FxHashSet::default(),
            added: FxHashMap::default(),
            constructors: RefCell::default(),
            ownership: false,
            pending_methods: Vec::new(),
            opt_in,
            must_run: FxHashMap::default(),
            dead_blocks: FxHashSet::default(),
            class_runs: FxHashMap::default(),
            returned_calls: Vec::new(),
            patched: Patched {
                whole: opt_in.must_effects
                    && patches::decorated_by_patcher(cx.ir(), cx.module, cx.kb, f),
                spans: Vec::new(),
            },
            key_facts: OnceCell::new(),
            self_changes: Vec::new(),
            builtin_methods: RefCell::default(),
            references: opt_in.suggestions
                || opt_in.task_scopes
                || contracts.is_some_and(|c| c.references()),
            references_open: false,
            declared_calls: Vec::new(),
            handed: FxHashSet::default(),
            raised: FxHashSet::default(),
            external: Vec::new(),
            kept_points: Vec::new(),
            established: OnceCell::new(),
            followed_callables: OnceCell::new(),
            blind: Vec::new(),
            imports: Vec::new(),
            loads_dynamically: false,
            modules_placed: BTreeSet::new(),
            import_handlers: OnceCell::new(),
            unawaited: Vec::new(),
            passed_values: Vec::new(),
            forwarding: false,
            pending_starts: Vec::new(),
            pending_waits: Vec::new(),
            pending_handed: Vec::new(),
            clock_values: FxHashSet::default(),
            party_targets: FxHashMap::default(),
        };
        ex.ownership = contracts.is_some_and(|c| c.ownership());
        let handed = contracts.is_some_and(|c| c.judges_handed_objects());
        ex.track = ex.ownership && ex.may_construct(handed);
        ex.build_same_objects();
        ex.build_may_params();
        ex.build_fresh();
        if ex.events.is_some() {
            ex.build_reach();
        }
        ex.build_aliases();
        ex.changed_inputs = ex.changed_inputs();
        ex.cell_stores = ex.cell_stores();
        ex.find_new_cells();
        ex.memo_fills = ex.memo_fills();
        let class_of = |v: VarId| match ex.types.get(&v) {
            Some(Val::Inst(class, _)) => Some(class.as_str()),
            _ => None,
        };
        if ex.summary.result_cache.is_some() {
            let module = ex.cx.module;
            ex.summary.cached_result =
                readonly::cached_result(f, module, &ex.defs, &ex.live, class_of);
        }
        let returned = readonly::returned_values(
            shape,
            &ex.defs,
            &ex.live,
            |kind| ex.derivations(kind),
            class_of,
        );
        ex.returned = returned.steps;
        ex.returned_exits = returned.step_exits;
        ex.exit_blocks = returned.exits;
        ex.all_exits = returned.all_exits;
        ex.returned_flows = returned.flows;
        ex.returned_tuples = returned.tuples;
        ex.find_hand_memo();
        ex.summary.typed_param_classes = (0..64u8)
            .zip(&f.params)
            .filter_map(|(i, p)| Some((i, ex.typed_project_classes(p.var)?)))
            .collect();
        ex
    }

    /// The memo a function fills and reads its results back from ([`cache_flow::hand_memo`]),
    /// as [`EffectSummary::result_cache`], and its exact [`EffectSummary::cached_result`]. A
    /// decorator that may not run the body or may hand out another object leaves the body
    /// telling nothing of what a call returns.
    fn find_hand_memo(&mut self) {
        let f = self.f;
        if self.summary.result_cache.is_some()
            || self.summary.decorator_may_replace
            || self.summary.is_generator
            || f.kind != FunctionKind::Sync
            || f.is_module_body
        {
            return;
        }
        let receiver = f.owner_class_qualname.is_some()
            && !f.has_decorator(&["staticmethod"], heki_ast::Branches::Any);
        let class_of = |v: VarId| match self.types.get(&v) {
            Some(Val::Inst(class, _)) => Some(class.as_str()),
            _ => None,
        };
        let found =
            cache_flow::hand_memo(self.shape, &self.live, receiver, &self.returned, class_of);
        let Some(found) = found else {
            return;
        };
        if found.exact {
            self.summary.cached_result = readonly::memo_cached_result(f, self.cx.module);
        }
        self.summary.result_cache = Some(ResultCache::Memo(Box::new(found.memo)));
    }

    /// [`walks::LocalCall::unread`] of `call`. A parameter left to its literal default is bound to
    /// what heki knows of that default ([`Bindings::defaults`]), one unpacking may bind to nothing.
    fn unread_params(&self, call: &ProjectCall) -> Vec<Vec<u8>> {
        let (bb, at) = call.at;
        let unpacks = matches!(
            &self.f.block(bb).insts[at].kind,
            InstKind::Call { kwargs, star_from, .. } | InstKind::MethodCall { kwargs, star_from, .. }
                if star_from.is_some() || kwargs.iter().any(|(name, _)| name.is_none())
        );
        let callees = self.sites[call.site].project_callees();
        let unread = |(callee, bound): &(FuncKey, Vec<(u8, VarId)>)| {
            let decl = self.cx.project.function_decl(callee)?;
            let passed = callees.iter().find(|c| c.callee == *callee)?;
            let fact = |p: u8| {
                passed
                    .params
                    .get(usize::from(p))?
                    .binding
                    .as_ref()?
                    .fact
                    .as_ref()
            };
            let may_receive = |p: &u8| match decl.defaults.iter().find(|(q, _)| q == p) {
                Some((_, default)) => fact(*p).is_none_or(|f| **f != *default),
                None => unpacks,
            };
            let unread = (0..=u8::MAX)
                .take(decl.param_names.len())
                .skip(usize::from(call.recv.is_some()))
                .filter(|p| !bound.iter().any(|(q, _)| q == p))
                .filter(may_receive);
            Some(unread.collect())
        };
        (call.params.iter())
            .map(|callee| unread(callee).unwrap_or_default())
            .collect()
    }

    /// [`walks::local_facts`] of the function.
    fn walk_facts(&self) -> Option<Box<walks::WalkFacts>> {
        let calls: Vec<walks::LocalCall<'_>> = (self.project_calls.iter())
            .map(|c| walks::LocalCall {
                at: c.at,
                span: self.sites[c.site].span,
                candidates: &c.params,
                recv: c.recv,
                unread: self.unread_params(c),
            })
            .collect();
        let external = |at: (BlockId, usize)| match self.callees.get(&at) {
            Some(Callee::External(symbol)) => Some(symbol.as_str()),
            _ => None,
        };
        let guards_at = |bb: BlockId| self.guards.facts_at(&self.guard_inputs(), bb);
        let child = |id: FunctionId| FuncKey {
            module: self.key.module.clone(),
            qualname: func_qualname(self.cx.ir().function(id)).to_owned(),
        };
        let global = |name: &str| self.cx.module.global_read(name);
        let fixed_global = |name: &str| self.cx.ir().constants.tables.contains(name);
        // The parameter of `of`, the function making the generator expression `f`, that the
        // cell `name` of `f` holds.
        let param_of = |f: &IrFunction, of: FunctionId, name: &str| {
            let (owner, p) = self.cx.captured_param(f, name)?;
            (f.passed_from.is_some() && owner.id == of).then_some(p)
        };
        let captured = |name: &str| param_of(self.f, self.f.enclosing?, name);
        let captures_of = |id: FunctionId| {
            let g = self.cx.ir().function(id);
            let mut params: Vec<u8> = (g.blocks.iter().flat_map(|b| &b.insts))
                .filter_map(|i| match &i.kind {
                    InstKind::LoadDeref { name, .. } => param_of(g, self.f.id, name),
                    _ => None,
                })
                .collect();
            params.sort_unstable();
            params.dedup();
            params
        };
        walks::local_facts(&walks::LocalInput {
            f: self.f,
            shape: self.shape,
            calls: &calls,
            external: &external,
            guards_at: &guards_at,
            child: &child,
            global: &global,
            fixed_global: &fixed_global,
            constants: &self.cx.ir().constants,
            captured: &captured,
            captures_of: &captures_of,
            may_be_replaced: self.summary.decorator_may_replace,
        })
    }

    fn guard_inputs(&self) -> GuardInputs<'_, 'a> {
        GuardInputs {
            f: self.f,
            module: &self.key.module,
            shape: self.shape,
            defs: &self.defs,
            uses: &self.uses,
            types: &self.types,
            isinstance_classes: &self.isinstance_classes,
            param_alias: &self.param_alias,
            param_slot_alias: &self.param_slot_alias,
            stored_attrs: &self.stored_attrs,
            changed_inputs: &self.changed_inputs,
            cell_stores: &self.cell_stores,
            fresh: &self.fresh,
            phis: &self.phis,
            kb: self.cx.kb,
            project: self.cx.project,
            call_classes: &self.call_classes,
        }
    }

    /// The variables of the function a nested scope stores in (`nonlocal`) that it reads from
    /// their cell, when only functions it makes store them and every one is made here
    /// ([`crate::TypeCtx::cell_stored_by_calls`]): the values holding those functions, which run
    /// the stores where they are called.
    fn cell_stores(&self) -> FxHashMap<&'a str, Vec<VarId>> {
        let f = self.f;
        let mut out = FxHashMap::default();
        if f.captured_vars.is_empty() {
            return out;
        }
        let mut made = FxHashMap::default();
        let mut names = BTreeSet::new();
        for inst in f.blocks.iter().flat_map(|b| &b.insts) {
            match &inst.kind {
                InstKind::MakeClosure {
                    dst,
                    func_id: Some(id),
                    ..
                } => {
                    made.insert(*id, *dst);
                }
                InstKind::LoadCell { name, .. } => {
                    names.insert(name.as_str());
                }
                _ => {}
            }
        }
        for name in names {
            let Some(functions) = self.cx.cell_stored_by_calls(f, name) else {
                continue;
            };
            let values: Option<Vec<VarId>> =
                functions.iter().map(|id| made.get(id).copied()).collect();
            if let Some(values) = values {
                out.insert(name, values);
            }
        }
        out
    }

    /// The inputs whose items the function changes in place: an item store or delete, an
    /// in-place operator, or a call of a method that adds or removes items, on the parameter or
    /// an attribute of it. A truthiness test of one of them may find at the test another state
    /// than the caller's; a `None`, `isinstance`, or `hasattr` test is decided otherwise
    /// (`GuardInputs::subject_of`).
    fn changed_inputs(&self) -> FxHashSet<(u8, Option<String>)> {
        let input = |v: &VarId| match (self.param_alias.get(v), self.param_slot_alias.get(v)) {
            (Some((i, None)), _) => Some((*i, None)),
            (_, Some((i, Slot::Attr(a)))) => Some((*i, Some(a.clone()))),
            _ => None,
        };
        let insts = self.f.blocks.iter().flat_map(|b| &b.insts);
        insts
            .filter_map(|inst| match &inst.kind {
                InstKind::SubscriptStore { obj, .. } | InstKind::SubscriptDelete { obj, .. } => {
                    input(obj)
                }
                InstKind::BinOp {
                    lhs,
                    in_place: true,
                    ..
                } => input(lhs),
                InstKind::MethodCall { recv, method, .. }
                    if guards::CHANGING_METHODS.contains(&method.as_str()) =>
                {
                    input(recv)
                }
                _ => None,
            })
            .collect()
    }

    /// The loops around `bb`, from a table built on first use.
    fn loops_around(&self, bb: BlockId) -> &[&'a NaturalLoop] {
        let f = self.f;
        let table = self.around.get_or_init(|| {
            let mut table: Vec<Vec<&'a NaturalLoop>> = vec![Vec::new(); f.blocks.len()];
            for lp in &f.loops {
                for b in &lp.body {
                    table[b.0 as usize].push(lp);
                }
            }
            table
        });
        &table[bb.0 as usize]
    }

    /// [`ArgBinding`] of the argument `var` of a call inside `loops`.
    fn arg_binding(&self, var: VarId, loops: &[&NaturalLoop]) -> ArgBinding {
        let cx = self.guard_inputs();
        let mut b = self.guards.binding(&cx, var, loops);
        let mut fact = self.arg_fact(var);
        // The string constants of classes are resolved for the keys ownership contracts read;
        // looking them up for every argument would make every call depend on the classes of
        // its arguments.
        if self.ownership && fact.literal.is_none() {
            fact.literal = self.resolved_str(var).map(heki_kb::LiteralValue::Str);
        }
        let kb = self.cx.kb;
        if let Some(c) = self.guards.constant(&cx, var) {
            fact.class = Some(c.class.name().to_owned());
            fact.exact = true;
            fact.truthy = c.truthy;
        } else if fact.class.as_deref().is_some_and(|c| !kb.decides_class(c)) {
            fact.class = None;
        }
        b.fact = self.kept_fact(fact);
        if let Some(GuardSubject { param, attr: None }) = b.input {
            b.param_class = self.own_param_class(var, param);
        }
        b.from_params = self.opt_in.must_effects
            && resolver::from_parameter(
                &|d| self.defs.get(&d).copied(),
                &|x, next| self.phi_inputs(x, next),
                &|x| self.is_param(x),
                var,
            );
        b
    }

    /// [`ArgBinding::param_class`] of the parameter `param` the argument `var` is: the method's
    /// own class for `self`, else the project class the parameter's annotation names. A `None`
    /// default makes the annotation an implicit `Optional` (PEP 484 before 2018). Where a test on
    /// the path to the call narrows the value, the class holds only when every class the test
    /// leaves derives from it and has no project class on its MRO that neither is on the
    /// class's MRO nor derives from it (`Writable(Cache)` for `Cache`). An `isinstance` test of
    /// another class passes an instance of a class registered with an ABC, or of a class deriving
    /// from both, which may run the methods of either: the caller's callers decide, as for a
    /// parameter of unknown class.
    fn own_param_class(&self, var: VarId, param: u8) -> Option<SharedLine> {
        let declared = if self.self_vars.contains(&var) {
            self.own_line()?
        } else {
            let p = (self.f.params.get(usize::from(param)))
                .filter(|p| !matches!(p.default, Some(ConstLiteral::None)))?;
            let class = self.cx.module.param_class(self.cx.project, self.f, p)?;
            (self.cx.project)
                .is_project_class(&class)
                .then(|| self.cx.project.lineage(&class))?
        };
        if self.narrowed.get(self.pos.0, var).is_none() {
            return Some(declared);
        }
        let project = self.cx.project;
        let in_family = |c: &String| {
            declared.mro.contains(c)
                || !project.is_project_class(c)
                || project.derives_from(c, declared.class())
        };
        let left = (self.val(var)).map_or(&[][..], |v| v.closed().instance_classes());
        let kept = !left.is_empty()
            && (left.iter()).all(|c| {
                project.derives_from(c, declared.class())
                    && project.lineage(c).mro.iter().all(in_family)
            });
        kept.then_some(declared)
    }

    /// `fact` as an argument binding keeps it ([`ArgBinding::fact`]): the flags the catalog
    /// decides, when anything is left.
    fn kept_fact(&self, mut fact: heki_kb::ArgFact) -> Option<Box<heki_kb::ArgFact>> {
        fact.flags.retain(|f| self.cx.kb.decides_flag(f));
        (fact != heki_kb::ArgFact::default()).then(|| Box::new(fact))
    }

    /// What the function knows of `var` as an argument of a catalogued call
    /// ([`resolver::arg_fact`]).
    fn arg_fact(&self, var: VarId) -> heki_kb::ArgFact {
        let name_of = |n| match self.val(n)? {
            Val::Ref(fqn) => Some(fqn.clone()),
            _ => None,
        };
        resolver::arg_fact(
            |d| self.defs.get(&d).copied(),
            |c| self.instance_of(c),
            name_of,
            &|fqn| {
                (self.cx.project)
                    .followed_module_variable(fqn, None, &self.cx.library)
                    .map(|o| o.class)
            },
            &|inst| self.cx.module_constant(inst, &name_of),
            &|inst| self.cx.names_file_constant(inst, &name_of),
            var,
        )
    }

    /// `(callee, parameter, capacity)` of the argument `var` a call binds exactly to parameter
    /// `slot` of `callee`, when it is a queue (`SiteQueues::handed`).
    fn handed_queue(
        &self,
        callee: &FuncKey,
        slot: usize,
        var: VarId,
    ) -> Option<(FuncKey, u8, CapacityOf)> {
        let queue = matches!(self.types.get(&var), Some(Val::Inst(c, _)) if capacity::is_queue_class(self.cx.kb, c));
        let slot = u8::try_from(slot).ok().filter(|_| queue)?;
        Some((callee.clone(), slot, self.capacity_of(var).capacity))
    }

    /// What `var` gives a queue (`capacity`): attributes and globals through the project's
    /// declarations, the parameters as keys.
    fn capacity_of(&self, var: VarId) -> capacity::Walked {
        let owner = self.cx.owner_fqn(self.f);
        let class_of = |v: VarId| {
            if self.self_vars.contains(&v) {
                return owner.clone();
            }
            match self.types.get(&v) {
                Some(Val::Inst(c, _)) if self.cx.project.is_project_class(c) => Some(c.clone()),
                _ => None,
            }
        };
        capacity::ValueCapacity {
            cx: self.cx,
            f: self.f,
            key: self.key,
            defs: &self.defs,
            phis: guards::phi_table(self.f, &self.phis),
            ints: &self.ints,
            class_of: &class_of,
            queue_params: u64::MAX,
            in_decls: false,
            walks: &self.capacity_walks,
        }
        .walk(var)
    }

    /// The constant key of a subscript: its string literal, or the module-level `Final`
    /// string constant its index names.
    fn key_of(&self, key_const: Option<&str>, index: VarId) -> Option<String> {
        match key_const {
            Some(k) => Some(k.to_owned()),
            None => self.resolved_str(index),
        }
    }

    /// The key of an item write of a typed attribute's container: its constant (`key_of`), or,
    /// with an ownership contract, where a key that is no constant comes from.
    fn entry_key(&self, key_const: Option<&str>, index: VarId) -> (Option<String>, EntryKey) {
        let key = self.key_of(key_const, index);
        let from = match self.param_alias.get(&index) {
            _ if key.is_some() || !self.ownership => EntryKey::Written,
            Some((p, None)) => EntryKey::Param(*p),
            _ => EntryKey::Unknown,
        };
        (key, from)
    }

    /// [`Self::may_params`]: a monotone fixpoint over copies, in-place container operators
    /// ([`Self::same_object`]), the items of displays an assignment only unpacks, each its
    /// element ([`Self::unpacked`]), and phis, from the parameters and the reads of the
    /// enclosing functions' parameters ([`Self::captured_bit`]).
    fn build_may_params(&mut self) {
        for (i, p) in self.f.params.iter().enumerate().take(64) {
            *self.may_params.entry(p.var).or_default() |= 1u64 << i;
        }
        for inst in self.f.blocks.iter().flat_map(|b| &b.insts) {
            if let InstKind::LoadDeref { dst, name } = &inst.kind {
                let bit = self.captured_bit(name);
                if bit != 0 {
                    *self.may_params.entry(*dst).or_default() |= bit;
                }
            }
        }
        loop {
            let mut changed = false;
            for bb in &self.f.blocks {
                for phi in &bb.phis {
                    let bits = phi.incoming.iter().fold(0, |acc, (_, v)| {
                        acc | self.may_params.get(v).copied().unwrap_or(0)
                    });
                    changed |= or_bits(&mut self.may_params, phi.dst, bits);
                }
                self.pos = (bb.id, 0);
                for inst in &bb.insts {
                    let unpacked = |dst| self.unpacked.get(&dst).map(|elem| (dst, *elem));
                    let same = self.same_object(&inst.kind);
                    if let Some((dst, src)) = same.or_else(|| inst.kind.dst().and_then(unpacked)) {
                        let bits = self.may_params.get(&src).copied().unwrap_or(0);
                        changed |= or_bits(&mut self.may_params, dst, bits);
                    }
                }
            }
            if !changed {
                return;
            }
        }
    }

    /// `(dst, src)` of an instruction whose result is the object it is handed
    /// ([`Self::build_same_objects`]).
    fn same_object(&self, kind: &InstKind) -> Option<(VarId, VarId)> {
        let dst = kind.dst()?;
        self.same_objects.get(&dst).map(|src| (dst, *src))
    }

    /// [`Self::same_objects`] and [`Self::retyped`]. An instruction's result is the object it is
    /// handed on every path for a copy, an augmented assignment changing a built-in container in
    /// place (`items += more`, `extras |= other`), which gives the container itself (on any
    /// other value, `count += 1`, it binds a new object), and a call handing an argument back as
    /// itself: `typing.cast(T, value)` ([`ownership::handed_back`]), or a call of project
    /// functions that each return the parameter it binds there ([`Self::returned_param`]).
    fn build_same_objects(&mut self) {
        let mut handed_back = Vec::new();
        for bb in &self.f.blocks {
            for (index, inst) in bb.insts.iter().enumerate() {
                self.pos = (bb.id, index);
                let same = match &inst.kind {
                    InstKind::Copy { dst, src } => Some((*dst, *src)),
                    InstKind::BinOp {
                        dst,
                        op,
                        lhs,
                        in_place: true,
                        ..
                    } => self
                        .has_in_place_operator(*lhs, *op)
                        .then_some((*dst, *lhs)),
                    kind @ (InstKind::Call {
                        dst,
                        args,
                        star_from,
                        ..
                    }
                    | InstKind::MethodCall {
                        dst,
                        args,
                        star_from,
                        ..
                    }) => {
                        let symbol = match self.callee_of(kind) {
                            Callee::External(symbol) => symbol,
                            _ => String::new(),
                        };
                        let returned = || match self.returned_param(kind) {
                            Some((dst, holder, None)) => Some((dst, holder)),
                            _ => None,
                        };
                        let call = ownership::handed_back(&symbol, args, *star_from)
                            .map(|v| (*dst, v))
                            .or_else(returned);
                        handed_back.extend(call.map(|(dst, _)| dst));
                        call
                    }
                    _ => None,
                };
                if let Some((dst, src)) = same {
                    self.same_objects.insert(dst, src);
                }
            }
        }
        if handed_back.is_empty() {
            return;
        }
        // Forward from the calls' results, each value once. Past the budget nothing is retyped:
        // the type checker's exclusions of `MUT110` stand.
        let mut onward: FxHashMap<VarId, Vec<VarId>> = FxHashMap::default();
        for (dst, src) in &self.same_objects {
            onward.entry(*src).or_default().push(*dst);
        }
        for phi in self.f.blocks.iter().flat_map(|b| &b.phis) {
            for (_, v) in &phi.incoming {
                onward.entry(*v).or_default().push(phi.dst);
            }
        }
        let budget = Budget::of_function("summary::build_same_objects", self.f);
        let mut retyped = FxHashSet::default();
        let walked = heki_ir::walk::reach(
            &budget,
            handed_back,
            |v, next| next.extend(onward.get(&v).into_iter().flatten()),
            |v| {
                retyped.insert(v);
                heki_ir::walk::Visit::<()>::Expand
            },
        );
        if matches!(walked, Answer::Known(_)) {
            self.retyped = retyped;
        }
    }

    /// Whether the function's parameter `i` is annotated read-only
    /// ([`crate::FunctionDecl::readonly_params`]).
    fn readonly_param(&self, i: u8) -> bool {
        (self.cx.project.function_decl(self.key))
            .is_some_and(|d| d.readonly_params & (1u64 << i) != 0)
    }

    /// The mask bit of the enclosing function's parameter that the variable `name` the function
    /// reads from it is on every path (`0`: none). A class body's code is the code of the
    /// function running it, which binds the cell itself.
    fn captured_bit(&self, name: &str) -> u64 {
        self.cx
            .captured_param(self.f, name)
            .map_or(0, |(owner, i)| {
                self.enclosing_param_bit(func_qualname(owner), i)
            })
    }

    /// The mask bit of parameter `param` of `owner`, a function of the module enclosing the
    /// summarized function or the function itself.
    fn enclosing_param_bit(&self, owner: &str, param: u8) -> u64 {
        if owner == self.key.qualname {
            return 1u64 << param;
        }
        self.cx
            .project
            .function_decl(self.key)
            .and_then(|d| d.captured_params.as_deref())
            .map_or(0, |c| c.bit(owner, param))
    }

    /// The own parameter `var` is on every path, directly or through copies.
    fn exact_param_index(&self, var: VarId) -> Option<u8> {
        match self.param_alias.get(&var) {
            Some((i, None)) => Some(*i),
            _ => None,
        }
    }

    /// The parameter `var` is on every path, as a mask (`0`: none or not known): its own, or an
    /// enclosing function's that it reads through a closure cell, directly or through copies.
    fn exact_param(&self, var: VarId) -> u64 {
        if let Some((i, None)) = self.param_alias.get(&var) {
            return 1u64 << i;
        }
        let root = self.shape.copy_root(var);
        match self.shape.inst(root).map(|inst| &inst.kind) {
            Some(InstKind::LoadDeref { name, .. }) => self.captured_bit(name),
            _ => 0,
        }
    }

    /// Bind the parameters of enclosing functions that `callee`, declared by `decl`, has
    /// ([`resolver::CapturedParams`]) past its own `params`, to what this function holds there:
    /// its own parameter, or its position of the same one when it is nested in that function
    /// too. A call away from that function binds nothing.
    fn bind_captured(&self, callee: &FuncKey, decl: &FunctionDecl, params: &mut Vec<ArgOrigin>) {
        let Some(captured) = decl
            .captured_params
            .as_deref()
            .filter(|_| callee.module == self.key.module)
        else {
            return;
        };
        let bits = (captured.params.iter().enumerate())
            .map(|(j, (owner, param))| (j, self.enclosing_param_bit(owner, *param)));
        for (j, bit) in bits.filter(|(_, bit)| *bit != 0) {
            let at = usize::from(captured.first) + j;
            if params.len() <= at {
                params.resize(at + 1, ArgOrigin::default());
            }
            params[at].may_params = bit;
        }
    }

    /// The value of `var` in the block being read (`pos`).
    fn val(&self, var: VarId) -> Option<&Val> {
        self.val_in(self.pos.0, var)
    }

    /// [`Self::val`] in block `bb` ([`crate::infer::NarrowedVals::val_at`]).
    fn val_in(&self, bb: BlockId, var: VarId) -> Option<&Val> {
        self.narrowed.val_at(bb, var, self.types.get(&var))
    }

    /// The class of `var` when it is an instance of one class.
    fn instance_of(&self, var: VarId) -> Option<String> {
        match self.val(var)? {
            Val::Inst(class, _) => Some(class.clone()),
            _ => None,
        }
    }

    /// The project class of `var`, when it is an instance of one class.
    fn project_class(&self, var: VarId) -> Option<String> {
        match self.val(var)?.tied() {
            Val::Inst(c, _) if self.cx.project.is_project_class(c) => Some(c.clone()),
            _ => None,
        }
    }

    /// Whether `var` holds an instance of a project class, or of a member of a union each member
    /// of which is a project class or `None`: the typed write sites of the object then name
    /// every class it may be, as for a lone class ([`EffectSummary::typed_param_classes`]): the
    /// project classes, sorted.
    fn typed_project_classes(&self, var: VarId) -> Option<Vec<String>> {
        let project = self.cx.project;
        let mut classes: Vec<String> = match self.val(var)?.tied() {
            Val::Inst(c, _) => vec![c.clone()],
            Val::Union(cs) => cs
                .iter()
                .filter(|c| *c != "builtins.NoneType")
                .cloned()
                .collect(),
            _ => return None,
        };
        classes.sort();
        classes.dedup();
        let project_only = classes.iter().all(|c| project.is_project_class(c));
        project_only.then_some(classes)
    }

    /// The project classes `var` may be an instance of: one, or a protocol with the classes
    /// implementing it structurally, alone or as each member of a union.
    fn project_classes(&self, var: VarId) -> Vec<String> {
        self.project_classes_in(self.pos.0, var)
    }

    /// [`Self::project_classes`] in block `bb`.
    fn project_classes_in(&self, bb: BlockId, var: VarId) -> Vec<String> {
        self.classes_of(self.val_in(bb, var))
    }

    /// The project classes a value of `val` may be an instance of, with the classes
    /// implementing a protocol among them, as the contracts read it ([`Val::tied`]).
    fn classes_of(&self, val: Option<&Val>) -> Vec<String> {
        let project = self.cx.project;
        let classes = val.map_or(&[][..], |v| v.tied().instance_classes());
        let mut out: Vec<String> = Vec::new();
        for c in classes.iter().filter(|c| project.is_project_class(c)) {
            let implementers = project.protocol_implementers(c, self.cx.asker());
            for class in std::iter::once(c).chain(implementers.into_iter().flatten()) {
                if !out.contains(class) {
                    out.push(class.clone());
                }
            }
        }
        out
    }

    /// Alias maps through `AttrLoad`, copies and in-place container operators
    /// ([`Self::same_object`]), agreeing phis, the calls and property reads that return an
    /// attribute of what they are handed, and the closure cells of enclosing functions (iterated
    /// to a fixpoint); then the entries of the containers the attributes hold, which none of
    /// these maps reads ([`Self::build_entry_aliases`]).
    fn build_aliases(&mut self) {
        for (i, p) in self.f.params.iter().enumerate() {
            if let Ok(i) = u8::try_from(i)
                && i < 64
            {
                // `**kwargs` is a new dict each call builds, holding the caller's values: a
                // shallow copy, whose own changes no caller sees.
                let aliases = if p.is_kwarg {
                    &mut self.param_copy_alias
                } else {
                    &mut self.param_alias
                };
                aliases.insert(p.var, (i, None));
            }
        }
        let rebound = Rebound::of(self.f, |kind| self.namespace_load(kind));
        let mut returned_attrs: FxHashMap<VarId, (VarId, String)> = FxHashMap::default();
        for bb in &self.f.blocks {
            self.pos = (bb.id, 0);
            for inst in &bb.insts {
                if let Some((dst, holder, Some(attr))) = self.returned_param(&inst.kind) {
                    returned_attrs.insert(dst, (holder, attr));
                } else if self.ownership
                    && let Some((dst, holder, attr, key)) = self.returned_entry(&inst.kind)
                {
                    self.returned_entries.insert(dst, (holder, attr, key));
                }
                if let InstKind::LoadDeref { dst, name } = &inst.kind {
                    self.alias_cell_read(*dst, name);
                }
            }
        }
        loop {
            let before = (
                self.param_alias.len(),
                self.param_slot_alias.len(),
                self.param_copy_alias.len(),
                self.self_attr_alias.len(),
                self.obj_attr_alias.len(),
                self.dict_of.len(),
            );
            for bb in &self.f.blocks {
                self.pos = (bb.id, 0);
                for phi in &bb.phis {
                    let inputs: Vec<VarId> = phi
                        .incoming
                        .iter()
                        .map(|(_, v)| *v)
                        .filter(|v| *v != phi.dst)
                        .collect();
                    merge_phi(&mut self.param_alias, phi.dst, &inputs, |a| a.clone());
                    merge_phi(&mut self.param_slot_alias, phi.dst, &inputs, |a| a.clone());
                    merge_phi(&mut self.param_copy_alias, phi.dst, &inputs, |a| a.clone());
                    merge_phi(&mut self.self_attr_alias, phi.dst, &inputs, |a| a.clone());
                    merge_obj_attr_phi(&mut self.obj_attr_alias, phi.dst, &inputs);
                }
                for inst in &bb.insts {
                    if let Some((dst, src)) = self.same_object(&inst.kind) {
                        self.alias_same_object(dst, src);
                    }
                    match &inst.kind {
                        kind @ (InstKind::AttrLoad { .. }
                        | InstKind::Call { .. }
                        | InstKind::MethodCall { .. }
                        | InstKind::DictLiteral { .. }
                        | InstKind::AllocBuiltin { .. }) => {
                            // A property read giving back an entry is that entry
                            // ([`Self::build_entry_aliases`]), not the property's own load.
                            if let Some((dst, obj, attr)) = self.attr_load(kind)
                                && !self.returned_entries.contains_key(&dst)
                            {
                                self.alias_attr_load(dst, obj, &attr, &rebound);
                            } else if let Some(original) = self.shallow_copied_param(kind)
                                && let Some(dst) = kind.dst()
                            {
                                self.param_copy_alias.insert(dst, original);
                            }
                        }
                        InstKind::SubscriptLoad {
                            dst,
                            obj,
                            key_const,
                            is_slice,
                            ..
                        } => {
                            // A slice of a builtin sequence is a shallow copy of it.
                            if *is_slice
                                && let Some(original) = self
                                    .param_alias
                                    .get(obj)
                                    .or_else(|| self.param_copy_alias.get(obj))
                                && ownership::slice_copies(match self.val(*obj) {
                                    Some(Val::Inst(class, _)) => Some(class.as_str()),
                                    _ => None,
                                })
                            {
                                self.param_copy_alias.insert(*dst, original.clone());
                            }
                            // `p["key"]` of a parameter, `td["key"]` of a `TypedDict`: a key of a
                            // typed dict is its field.
                            if let Some(key) = key_const {
                                let copied = || {
                                    rebound
                                        .keeps_key(key)
                                        .then(|| self.param_copy_alias.get(obj))
                                        .flatten()
                                };
                                if let Some((i, None)) = self.param_alias.get(obj).or_else(copied) {
                                    self.param_slot_alias
                                        .insert(*dst, (*i, Slot::Key(key.clone())));
                                }
                                if let Some(class) = self.project_class(*obj)
                                    && self.cx.project.is_typed_dict(&class)
                                {
                                    let load = self.obj_attr(vec![class], *obj, key);
                                    self.obj_attr_alias.insert(*dst, load);
                                }
                            }
                        }
                        _ => {}
                    }
                    // What a getter returns is the attribute it reads (after the property's own
                    // load above, which it replaces).
                    if let Some(dst) = inst.kind.dst()
                        && let Some((holder, attr)) = returned_attrs.get(&dst)
                    {
                        self.alias_attr_load(dst, *holder, attr, &rebound);
                    }
                }
            }
            let after = (
                self.param_alias.len(),
                self.param_slot_alias.len(),
                self.param_copy_alias.len(),
                self.self_attr_alias.len(),
                self.obj_attr_alias.len(),
                self.dict_of.len(),
            );
            if after == before {
                break;
            }
        }
        let _ = self.rebound.set(rebound);
        self.build_entry_aliases();
    }

    /// The parameters whose items or elements the object `var` holds may be, or be below, each
    /// with the path a change of it is to the parameter ([`crate::ELEMENTS_PATH`], or the
    /// attribute it is below: `p.a[0]`): an item (`p["k"]`, `p[i]`), a step of iterating it
    /// (`for x in p`), an element that a method outside the project returns or views
    /// (`p.get(k)`, `p.values()`), an attribute or item of one, through copies and phis, of a
    /// parameter, of the object `p.a` holds, or of a shallow copy of one, while the function
    /// leaves those items as the original's ([`Rebound::keeps_items`]). Empty past the function's
    /// budget.
    fn element_paths(
        &self,
        var: VarId,
        step: ItemStep,
        retained: Option<&Budget>,
    ) -> Vec<(u8, String)> {
        if self.param_alias.is_empty() && self.param_copy_alias.is_empty() {
            return Vec::new();
        }
        let own = |(v, step): (VarId, ItemStep)| {
            self.items_of_container(v, step)
                .map(|(i, path)| {
                    let path = path.clone();
                    (*i, path.unwrap_or_else(|| crate::ELEMENTS_PATH.to_owned()))
                })
                .into_iter()
                .collect()
        };
        let next = |at, out: &mut Vec<_>| self.element_steps(at, out, |_| true);
        match self.elements.of(self.narrowing_scope()).ask(
            &self.walk_budget,
            (var, step),
            own,
            next,
        ) {
            // One lookup per key of a getter can keep many copies of the same
            // paths. Charge the whole set before cloning even the first name.
            Answer::Known(paths)
                if retained.is_none_or(|budget| {
                    paths.iter().all(|(_, path)| budget.take(1 + path.len()))
                }) =>
            {
                paths.iter().cloned().collect()
            }
            Answer::Known(_) | Answer::Open => Vec::new(),
        }
    }

    /// The parameters (bit `i`) whose entries the object `var` holds may be as part of the
    /// container ([`crate::EffectSummary::entry_change_params`]): the [`Self::element_paths`] at
    /// [`crate::ELEMENTS_PATH`] that no attribute of an object of a project class leads to (the
    /// object `field.tags` holds is the field's, not an entry of the container holding the
    /// field), asked only when `elements`, the element paths of `var`, hold one. Only with an
    /// ownership contract; none past the function's budget.
    fn entry_params(&self, var: VarId, step: ItemStep, elements: &[(u8, String)]) -> u64 {
        if !self.ownership
            || elements
                .iter()
                .all(|(_, path)| path != crate::ELEMENTS_PATH)
        {
            return 0;
        }
        let own = |(v, step): (VarId, ItemStep)| {
            Or(match self.items_of_container(v, step) {
                Some((i, None)) => 1u64.checked_shl(u32::from(*i)).unwrap_or(0),
                _ => 0,
            })
        };
        let next = |at, out: &mut Vec<_>| {
            self.element_steps(at, out, |obj| self.project_classes(obj).is_empty());
        };
        self.entries
            .of(self.narrowing_scope())
            .ask(&self.walk_budget, (var, step), own, next)
            .map(|mask| mask.0)
            .open_means(0)
    }

    /// The parameters (bit `i`) an item or element of which the object `var` holds may be, or
    /// be below, reached other than by iterating the parameter itself
    /// ([`crate::EffectSummary::indexed_element_params`]). The walk takes the steps of
    /// [`Self::element_paths`], whether or not the function rebinds the parameter's items, to an
    /// item of a parameter or of an enclosing function's one (`p[0]`, `p.get(k)`, an element of
    /// `p.values()`). It also steps from the result of a call to the operands, as objects they
    /// hold (`p.pop(0)`, `first(p)`), which that walk does not follow, except for a call that is
    /// the parameter or a shallow copy of it (`list(p)`), which holds its items as they are. An
    /// item or element of a container or generator the function builds
    /// ([`Self::builds_items`]), and an object the walk does not account for
    /// ([`Self::accounts_for`]), count every parameter, and so does the walk past the function's
    /// budget.
    fn indexed_params(&self, var: VarId, step: ItemStep) -> u64 {
        let alias = |v: &VarId| (self.param_alias.get(v)).or_else(|| self.param_copy_alias.get(v));
        let own = |(v, step): (VarId, ItemStep)| {
            Or(match (alias(&v), step) {
                (Some((i, None)), ItemStep::Items(_)) => {
                    1u64.checked_shl(u32::from(*i)).unwrap_or(0)
                }
                (Some(attr @ (_, Some(_))), ItemStep::Items(_) | ItemStep::Iterated)
                    if self.filled().attrs.contains(attr) =>
                {
                    u64::MAX
                }
                (Some(_), _) => 0,
                (None, ItemStep::Below) if self.accounts_for(v) => 0,
                (None, ItemStep::Items(_) | ItemStep::Iterated) if !self.builds_items(v) => {
                    self.exact_param(v)
                }
                (None, _) => u64::MAX,
            })
        };
        let next = |(v, step): (VarId, ItemStep), out: &mut Vec<_>| {
            self.element_steps((v, step), out, |_| true);
            if step == ItemStep::Below
                && alias(&v).is_none()
                && let Some(kind) = self.shape.inst(v).map(|i| &i.kind)
            {
                match kind {
                    InstKind::Call { .. } | InstKind::MethodCall { .. } => out
                        .extend((kind.operands().into_iter()).map(|w| (w, ItemStep::Items(None)))),
                    InstKind::Await { value, .. } => out.push((*value, ItemStep::Below)),
                    _ => {}
                }
            }
        };
        (self.indexed.of(self.narrowing_scope()))
            .ask(&self.walk_budget, (var, step), own, next)
            .map(|mask| mask.0)
            .open_means(u64::MAX)
    }

    /// The parameters (bit `i`) whose elements a loop of the function over the parameter, or
    /// over a shallow copy of it, yields as `var` (`for group in groups:` binds `group`): a
    /// change of `var`'s own items (`group.remove(x)`, `group[0] = v`) changes a container the
    /// caller's argument holds, which a shallow copy of the argument shares
    /// ([`crate::EffectSummary::indexed_element_params`]).
    fn iterated_containers(&self, var: VarId) -> u64 {
        let kind = |v: VarId| self.shape.inst(self.shape.copy_root(v)).map(|i| &i.kind);
        if let Some(InstKind::IterNext { iter, .. }) = kind(var)
            && let Some(InstKind::MakeIter { iterable, .. }) = kind(*iter)
            && let root = self.shape.copy_root(*iterable)
            && let Some((i, None)) =
                (self.param_alias.get(&root)).or_else(|| self.param_copy_alias.get(&root))
        {
            return 1u64.checked_shl(u32::from(*i)).unwrap_or(0);
        }
        0
    }

    /// Whether `var` is a container or a generator the function builds or fills, through
    /// copies: a display or a comprehension, a slice, an iterator (`iter(x)`), a generator
    /// expression, a container it stores an item in or calls a method changing it on
    /// (`c = list(); c.append(v)`), or one holding such a container as an item
    /// (`groups[k].append(v)`). Its items are whatever the function puts in, which
    /// [`Self::indexed_params`] does not follow.
    fn builds_items(&self, var: VarId) -> bool {
        let root = self.shape.copy_root(var);
        let built = matches!(
            self.shape.inst(root).map(|i| &i.kind),
            Some(
                InstKind::AllocBuiltin { .. }
                    | InstKind::DictLiteral { .. }
                    | InstKind::MakeGenExpr { .. }
                    | InstKind::MakeIter { .. }
                    | InstKind::SubscriptLoad { is_slice: true, .. }
            )
        );
        built || self.filled().roots.contains(&root)
    }

    /// The copy roots of the containers the function stores an item in
    /// (`c[k] = v`) or calls a method changing it on ([`iterations::method_change`]), with the
    /// containers they are items of, and the parameter attributes among them.
    fn filled(&self) -> &Filled {
        self.filled.get_or_init(|| {
            let mut filled = Filled::default();
            for kind in self.f.blocks.iter().flat_map(|b| &b.insts).map(|i| &i.kind) {
                let container = match kind {
                    InstKind::SubscriptStore { obj, .. } => *obj,
                    InstKind::MethodCall { recv, method, .. }
                        if iterations::method_change(method).is_some() =>
                    {
                        *recv
                    }
                    _ => continue,
                };
                let mut at = self.shape.copy_root(container);
                if let Some(alias @ (_, Some(_))) = self.param_alias.get(&at) {
                    filled.attrs.insert(alias.clone());
                }
                while filled.roots.insert(at)
                    && let Some(InstKind::SubscriptLoad {
                        obj,
                        is_slice: false,
                        ..
                    }) = self.shape.inst(at).map(|i| &i.kind)
                {
                    at = self.shape.copy_root(*obj);
                }
            }
            filled
        })
    }

    /// Whether the walk of [`Self::indexed_params`] accounts for the object `var` holds, taken
    /// as itself: one it steps on from (a copy, a phi, an item, an element, an attribute, a
    /// call's result), a parameter or an enclosing function's one, or an object the function
    /// makes or gets from outside its parameters (a display, a construction, a constant, a
    /// module global). Not a variable of an enclosing function other than its parameters, a
    /// value a nested function may rebind, nor one sent into a generator.
    fn accounts_for(&self, var: VarId) -> bool {
        match self.shape.def(var) {
            Def::Phi(..) | Def::Param => true,
            Def::Inst(..) | Def::None => match self.shape.inst(var).map(|i| &i.kind) {
                Some(InstKind::LoadDeref { name, .. }) => self.captured_bit(name) != 0,
                Some(InstKind::IterNext { iter, .. }) => matches!(
                    self.shape.inst(*iter).map(|i| &i.kind),
                    Some(InstKind::MakeIter { .. })
                ),
                Some(
                    InstKind::LoadCell { .. }
                    | InstKind::LoadName { .. }
                    | InstKind::Yield { .. }
                    | InstKind::YieldFrom { .. },
                )
                | None => false,
                Some(_) => true,
            },
        }
    }

    /// The narrowing scope of the block being read ([`crate::infer::NarrowedVals::scope`]).
    fn narrowing_scope(&self) -> usize {
        self.narrowed.scope(self.pos.0)
    }

    /// The parameter or the shallow copy of one (`param_alias`, `param_copy_alias`) whose items
    /// the step `(v, step)` of [`Self::element_steps`] takes, while the function leaves them as
    /// the original's ([`Rebound::keeps_items`]).
    fn items_of_container(&self, v: VarId, step: ItemStep) -> Option<&(u8, Option<String>)> {
        let key = match step {
            ItemStep::Items(index) => index.and_then(|i| self.shape.str_const(i)),
            ItemStep::Iterated => None,
            ItemStep::Below => return None,
        };
        self.param_alias
            .get(&v)
            .or_else(|| self.param_copy_alias.get(&v))
            .filter(|alias| self.keeps_items(alias, key))
    }

    /// The values one step on from `(v, step)` in [`Self::element_paths`]: those whose items
    /// `v`'s object may be, or whose objects it may be below, through copies, phis, items,
    /// iteration, the elements and views methods outside the project hand out, and the
    /// attributes of the objects `through_attr_of` accepts.
    fn element_steps(
        &self,
        (v, step): (VarId, ItemStep),
        out: &mut Vec<(VarId, ItemStep)>,
        through_attr_of: impl Fn(VarId) -> bool,
    ) {
        let (f, shape) = (self.f, self.shape);
        let container = |v: &VarId| {
            self.param_alias
                .get(v)
                .or_else(|| self.param_copy_alias.get(v))
        };
        let below = (v, ItemStep::Below);
        match shape.def(v) {
            Def::Phi(b, i) => {
                out.extend((f.block(b).phis[i as usize].incoming.iter()).map(|(_, w)| (*w, step)))
            }
            Def::Inst(b, i) => match (&f.block(b).insts[i as usize].kind, step) {
                (InstKind::Copy { src, .. }, _) => out.push((*src, step)),
                // The items of a parameter or of its copy are its own (`items_of_container`);
                // those of any other value are below it.
                (_, ItemStep::Items(_) | ItemStep::Iterated) if container(&v).is_none() => {
                    out.push(below);
                }
                (_, ItemStep::Items(_) | ItemStep::Iterated) => {}
                (
                    InstKind::SubscriptLoad {
                        obj,
                        index,
                        is_slice: false,
                        ..
                    },
                    ItemStep::Below,
                ) => out.push((*obj, ItemStep::Items(Some(*index)))),
                (InstKind::IterNext { iter, .. }, ItemStep::Below) => {
                    if let Some(InstKind::MakeIter { iterable, .. }) =
                        shape.inst(*iter).map(|i| &i.kind)
                    {
                        out.push((*iterable, ItemStep::Iterated));
                    }
                }
                (kind, ItemStep::Below) => match self.attr_load(kind) {
                    // An attribute of a parameter or of its copy is `param_alias`'s.
                    Some((_, obj, _)) if container(&obj).is_none() && through_attr_of(obj) => {
                        out.push((obj, step));
                    }
                    Some(_) => {}
                    None => out.extend(self.element_view(kind)),
                },
            },
            Def::Param | Def::None => {}
        }
    }

    /// Whether the function leaves as the original's the item under the constant `key` of the
    /// parameters and copies with the alias `container` (`param_alias`, `param_copy_alias`): it
    /// stores or deletes that key on no object ([`Rebound::keeps_key`]); and for `None`, every
    /// item at every position: it stores, deletes, or adds no item of a value with that alias
    /// (`c[i] = v`, `c.append(v)`, `c.insert(0, v)`, `c.appendleft(v)`, `c.update(...)`).
    fn keeps_items(&self, container: &(u8, Option<String>), key: Option<&str>) -> bool {
        let rebound = self
            .rebound
            .get()
            .expect("build_aliases sets what the function rebinds");
        if let Some(key) = key {
            return rebound.keeps_key(key);
        }
        let changed = self.items_changed.get_or_init(|| {
            let alias = |v: &VarId| {
                self.param_alias
                    .get(v)
                    .or_else(|| self.param_copy_alias.get(v))
                    .cloned()
            };
            let insts = self.f.blocks.iter().flat_map(|b| &b.insts);
            insts
                .filter_map(|inst| match &inst.kind {
                    InstKind::SubscriptStore { obj, .. }
                    | InstKind::SubscriptDelete { obj, .. } => alias(obj),
                    InstKind::MethodCall { recv, method, .. }
                        if matches!(
                            method.as_str(),
                            "append"
                                | "appendleft"
                                | "extend"
                                | "extendleft"
                                | "insert"
                                | "update"
                                | "setdefault"
                                | "__setitem__"
                                | "__delitem__"
                        ) =>
                    {
                        alias(recv)
                    }
                    _ => None,
                })
                .collect()
        });
        !changed.contains(container)
    }

    /// The receiver whose element (under the key the index names, `None`: any) the result of
    /// `kind` is, when it is a method of a class outside the project that returns an element of
    /// its receiver or a view of its elements (`p.get("k")`, `p.values()`,
    /// [`readonly::ELEMENT_ACCESSORS`]).
    fn element_view(&self, kind: &InstKind) -> Option<(VarId, ItemStep)> {
        let InstKind::MethodCall {
            recv, method, args, ..
        } = kind
        else {
            return None;
        };
        if matches!(self.method_callee(*recv, method), Callee::Project(..)) {
            return None;
        }
        let views = (self.derivations(kind).into_iter())
            .any(|(v, d)| v == *recv && d == Derivation::Step(ReturnStep::ELEMENT));
        let index = match method.as_str() {
            "get" | "__getitem__" => args.first().copied(),
            _ => None,
        };
        views.then_some((*recv, ItemStep::Items(index)))
    }

    /// The aliases of `src` for `dst`, the same object ([`Self::same_object`]).
    fn alias_same_object(&mut self, dst: VarId, src: VarId) {
        if let Some(a) = self.param_alias.get(&src).cloned() {
            self.param_alias.insert(dst, a);
        }
        if let Some(a) = self.param_slot_alias.get(&src).cloned() {
            self.param_slot_alias.insert(dst, a);
        }
        if let Some(a) = self.param_copy_alias.get(&src).cloned() {
            self.param_copy_alias.insert(dst, a);
        }
        if let Some(a) = self.self_attr_alias.get(&src).cloned() {
            self.self_attr_alias.insert(dst, a);
        }
        if let Some(a) = self.obj_attr_alias.get(&src).cloned() {
            let copy = ObjAttr { direct: false, ..a };
            self.obj_attr_alias.insert(dst, copy);
        }
        if let Some(o) = self.dict_of.get(&src).cloned() {
            self.dict_of.insert(dst, o);
        }
    }

    /// The alias maps of `dst`, a read of the closure cell `name` of an enclosing function: the
    /// [`CellAlias`] of the values that function binds to it, of an object reached from the cell.
    fn alias_cell_read(&mut self, dst: VarId, name: &str) {
        let Some(alias) = self
            .cx
            .bound_cell(self.f, name)
            .and_then(|cell| self.cell_aliases.get(cell))
        else {
            return;
        };
        let reach = self.reach_of(dst);
        if let Some(a) = &alias.attr {
            self.obj_attr_alias
                .insert(dst, ObjAttr { reach, ..a.clone() });
        }
        if let Some(i) = &alias.item {
            self.item_alias.insert(dst, ItemOf { reach, ..i.clone() });
        }
        if let Some(o) = &alias.dict {
            self.dict_of.insert(dst, Owner { reach, ..o.clone() });
        }
    }

    /// `(dst, obj, attr)` of an instruction loading attribute `attr` of `obj`: `obj.attr`,
    /// `getattr(obj, "attr"[, default])` with a constant name (a default only stands in for a
    /// missing attribute), or `vars(obj)`, which loads `obj.__dict__`.
    fn attr_load(&self, kind: &InstKind) -> Option<(VarId, VarId, String)> {
        match self.attr_read(kind) {
            Some(read) => Some((read.dst, read.obj, read.attr)),
            None => self
                .namespace_load(kind)
                .map(|(dst, obj)| (dst, obj, "__dict__".to_owned())),
        }
    }

    /// [`crate::TypeCtx::attr_read_of`] in the function.
    fn attr_read(&self, kind: &InstKind) -> Option<resolver::ReadOfAttr> {
        let def = |v: VarId| self.defs.get(&v).copied();
        self.cx
            .attr_read_of(kind, &def, &self.types, &|v| self.val(v))
    }

    /// [`resolver::namespace_load`] in the function.
    fn namespace_load(&self, kind: &InstKind) -> Option<(VarId, VarId)> {
        resolver::namespace_load(kind, |v| self.val(v))
    }

    /// `(dst, holder, attr)` of a call or property read that returns an object it is handed
    /// (`same(node)` returning `node`), or attribute `attr` of one (`node.members()`,
    /// `node.view`, `items_of(node)` returning `node.items`) ([`Self::part_handed_back`]).
    fn returned_param(&self, kind: &InstKind) -> Option<(VarId, VarId, Option<String>)> {
        match self.part_handed_back(kind)? {
            (dst, holder, HandedPart::Itself) => Some((dst, holder, None)),
            (dst, holder, HandedPart::Attr(attr)) => Some((dst, holder, Some(attr.to_owned()))),
            (_, _, HandedPart::Entry { .. }) => None,
        }
    }

    /// `(dst, holder, attr, key)` of a call or property read that returns the entry under `key`
    /// of the container attribute `attr` of an object it is handed holds (`order.options`
    /// returning `self.data["options"]`) ([`Self::part_handed_back`]).
    fn returned_entry(&self, kind: &InstKind) -> Option<(VarId, VarId, String, String)> {
        match self.part_handed_back(kind)? {
            (dst, holder, HandedPart::Entry { attr, key }) => {
                Some((dst, holder, attr.to_owned(), key.to_owned()))
            }
            _ => None,
        }
    }

    /// `(dst, holder, part)` of a call or property read that gives back `part` of an object it
    /// is handed ([`resolver::TypeCtx::handed_back_by`]).
    fn part_handed_back(&self, kind: &InstKind) -> Option<(VarId, VarId, HandedPart<'a>)> {
        let method_callee = |recv: VarId, method: &str| self.method_callee(recv, method);
        let val = |v: VarId| self.val(v);
        (self.cx).handed_back_by(kind, &val, &method_callee, &|v| self.partial(v))
    }

    /// The alias maps of `dst = obj.<attr>` ([`Self::build_aliases`]).
    fn alias_attr_load(&mut self, dst: VarId, obj: VarId, attr: &str, rebound: &Rebound<'_>) {
        if attr == "__dict__" {
            let owner = self.owner_of(obj);
            self.dict_of.insert(dst, owner);
            return;
        }
        // An attribute of a shallow copy holds what the original's does, unless the function
        // may have rebound it on the copy.
        let copied = || {
            rebound
                .keeps_attr(attr)
                .then(|| self.param_copy_alias.get(&obj))
                .flatten()
        };
        if let Some((i, path)) = self.param_alias.get(&obj).or_else(copied).cloned() {
            if path.is_none() {
                self.param_slot_alias
                    .insert(dst, (i, Slot::Attr(attr.to_owned())));
            }
            self.param_alias
                .insert(dst, (i, Some(path.unwrap_or_else(|| attr.to_owned()))));
        }
        if self.self_vars.contains(&obj) {
            self.self_attr_alias.insert(dst, attr.to_owned());
        }
        let classes = self.project_classes(obj);
        if !classes.is_empty() {
            let load = self.obj_attr(classes, obj, attr);
            self.obj_attr_alias.insert(dst, load);
        }
    }

    /// The items of the instance `var` holds, as the container of [`crate::ITEMS_ATTR`]: of the
    /// project classes it may be that hold items ([`ProjectDecls::holds_items`]). Only with an
    /// ownership contract, whose targets alone name items.
    fn items_of(&self, var: VarId) -> Option<ObjAttr> {
        self.items_of_in(self.pos.0, var)
    }

    /// [`Self::items_of`] in block `bb`.
    fn items_of_in(&self, bb: BlockId, var: VarId) -> Option<ObjAttr> {
        if !self.ownership {
            return None;
        }
        // `super()` is the method's own `self`, an instance of the method's class.
        let own = self.f.params.first().map(|p| p.var);
        let (classes, holder) = match (self.val_in(bb, var), own) {
            (Some(Val::Super(owner)), Some(own)) => (vec![owner.clone()], own),
            _ => (self.project_classes_in(bb, var), var),
        };
        let classes: Vec<String> = (classes.into_iter())
            .filter(|c| self.cx.project.holds_items(c))
            .collect();
        (!classes.is_empty()).then(|| self.obj_attr(classes, holder, crate::ITEMS_ATTR))
    }

    /// The load `obj.<attr>` (`obj["<attr>"]`) of the project-class object `obj`.
    fn obj_attr(&self, classes: Vec<String>, obj: VarId, attr: &str) -> ObjAttr {
        ObjAttr {
            classes,
            attr: attr.to_owned(),
            direct: true,
            obj_params: self.may_params.get(&obj).copied().unwrap_or(0),
            fresh: self.is_fresh(obj),
            reach: self.reach_of(obj),
            holder: Some(obj),
        }
    }

    /// [`Self::reach`]: the parameters and module / closure state (a summarized function reads
    /// globals as [`Self::global_load`] gives them, closure cells with `LoadDeref`), then a monotone fixpoint over
    /// copies, phis (any input), attribute and item loads, iteration, and the methods that return
    /// an element of their receiver. Calls reach nothing: their result is new or of unknown origin.
    fn build_reach(&mut self) {
        for (i, p) in self.f.params.iter().enumerate().take(64) {
            self.reach.insert(
                p.var,
                Reach {
                    params: 1u64 << i,
                    globals: false,
                },
            );
        }
        let f = self.f;
        for inst in f.blocks.iter().flat_map(|b| &b.insts) {
            let cell = match &inst.kind {
                InstKind::LoadDeref { dst, .. } => Some(*dst),
                _ => None,
            };
            if let Some(dst) = self.global_load(&inst.kind).map(|(dst, _)| dst).or(cell) {
                self.reach.insert(
                    dst,
                    Reach {
                        params: 0,
                        globals: true,
                    },
                );
            }
        }
        loop {
            let mut changed = false;
            for bb in &self.f.blocks {
                for phi in &bb.phis {
                    let r = phi
                        .incoming
                        .iter()
                        .fold(Reach::default(), |acc, (_, v)| acc.join(self.reach_of(*v)));
                    changed |= join_reach(&mut self.reach, phi.dst, r);
                }
                for inst in &bb.insts {
                    if let Some((dst, src)) = reached_through(&inst.kind) {
                        let r = self.reach_of(src);
                        changed |= join_reach(&mut self.reach, dst, r);
                    }
                }
            }
            if !changed {
                return;
            }
        }
    }

    /// The value and the name of the module global `inst` reads: a `LoadGlobal`, or in a class
    /// body a `LoadName` whose value is used. A class body reads a name it binds later, or one
    /// after its `del`, from the module's globals, then the builtins, never from an enclosing
    /// function's variable of the same name. In a function a `LoadName` is a local read before
    /// its binding or the unbound value a `del` of the local leaves, in the module body the name
    /// before its binding or after its `del`. The value a `del` leaves is read only where a later
    /// load uses it.
    fn global_load<'i>(&self, inst: &'i InstKind) -> Option<(VarId, &'i str)> {
        match inst {
            InstKind::LoadGlobal { dst, name, .. } => Some((*dst, name)),
            InstKind::LoadName { dst, name }
                if self.f.is_class_body && !self.shape.readers(*dst).is_empty() =>
            {
                Some((*dst, name))
            }
            _ => None,
        }
    }

    /// [`Self::reach`] of `var`.
    fn reach_of(&self, var: VarId) -> Reach {
        self.reach.get(&var).copied().unwrap_or_default()
    }

    /// The module globals and closure cells the object `var` holds may be reached from: the
    /// loads of globals and of the enclosing functions' variables (in the module body, the values
    /// it binds to the module's names) it is reached from along the steps of [`Self::reach`];
    /// open past the function's budget.
    fn global_roots(&self, var: VarId) -> Answer<std::rc::Rc<KeySet<Root<'a>>>> {
        let own = |v: VarId| self.own_roots(v);
        let sources = |v: VarId, out: &mut Vec<VarId>| self.root_sources(v, |s| out.push(s));
        self.roots.ask(&self.walk_budget, var, own, sources)
    }

    /// The roots of [`Self::global_roots`] the value `v` itself is: the load of a global or of
    /// an enclosing function's variable, and in the module body a value bound to a module name.
    fn own_roots(&self, v: VarId) -> KeySet<Root<'a>> {
        let f = self.f;
        let shape = self.shape;
        let mut roots = KeySet::new();
        if let Some(inst) = shape.inst(v) {
            if let Some((_, name)) = self.global_load(&inst.kind) {
                roots.insert(Root::Global(name));
            } else if let InstKind::LoadDeref { name, .. } = &inst.kind {
                roots.insert(Root::Cell(name));
            }
        }
        if f.is_module_body {
            for u in shape.readers(v) {
                if let Use::Inst(b, i) = *u
                    && let InstKind::StoreGlobal { name, value } =
                        &f.block(b).insts[i as usize].kind
                    && *value == v
                {
                    roots.insert(Root::Global(name));
                }
            }
        }
        roots
    }

    /// The values the object of `v` is reached from in one step of [`Self::reach`], each
    /// given to `source`.
    fn root_sources(&self, v: VarId, mut source: impl FnMut(VarId)) {
        let f = self.f;
        match self.shape.def(v) {
            Def::Inst(b, i) => reached_through(&f.block(b).insts[i as usize].kind)
                .filter(|(dst, _)| *dst == v)
                .into_iter()
                .for_each(|(_, src)| source(src)),
            Def::Phi(b, i) => {
                (f.block(b).phis[i as usize].incoming.iter()).for_each(|(_, v)| source(*v))
            }
            Def::Param | Def::None => {}
        }
    }

    /// The shared state the object `var` holds may be reached from ([`Reached`]): the question
    /// of [`Self::global_roots`] kept to one name, so that no value keeps a set of names. A
    /// closure cell whose owner heki cannot find counts as a module global
    /// ([`Self::cell_state`]). Past the function's budget, more than one state with a module
    /// global among them.
    fn reached_state(&self, var: VarId) -> Reached {
        let own = |v: VarId| {
            let mut reached = Reached::None;
            for root in self.own_roots(v).iter() {
                reached.join(&Reached::One(self.root_state(*root)));
            }
            reached
        };
        let sources = |v: VarId, out: &mut Vec<VarId>| self.root_sources(v, |s| out.push(s));
        (self.global_reach.ask(&self.walk_budget, var, own, sources))
            .map(|reached| (*reached).clone())
            .open_means(Reached::Many { global: true })
    }

    /// The shared state of the root `root` ([`Self::shared_states`]).
    fn root_state(&self, root: Root<'_>) -> SharedState {
        match root {
            Root::Global(name) => SharedState::Global(name.to_owned()),
            Root::Cell(name) => self.cell_state(name, false),
        }
    }

    /// A change, at `span`, of state that outlives the call.
    fn change_state(&mut self, state: SharedState, span: Span) {
        if !self.opt_in.shared_state {
            return;
        }
        if matches!(state, SharedState::Global(_)) {
            self.effect_point(raises::Targets {
                globals: true,
                ..raises::Targets::default()
            });
        }
        let f = self.summary.shared_state_mut();
        match &state {
            SharedState::Global(_) => f.globals = true,
            SharedState::Cell(cell) => f.cells.push(cell.clone()),
        }
        f.changed.push((state, span));
    }

    /// A change of the module global `name` or of its object.
    fn change_global(&mut self, name: &str, span: Span) {
        self.change_state(SharedState::Global(name.to_owned()), span);
    }

    /// Rebinding or deleting the module global `name`: a change of shared state, except in the
    /// module body, whose bindings define the module's names.
    fn bind_global(&mut self, name: &str, span: Span) {
        if !self.f.is_module_body {
            self.change_global(name, span);
            let module = self.key.module.clone();
            self.namespace_access(&module, name, AccessKind::NamespaceWrite(None), span);
        }
    }

    /// A change of the closure cell of the enclosing functions' variable `name`: rebinding it
    /// (`rebinds`) or changing its object in place. A cell whose owner heki cannot find counts
    /// as a module global.
    fn change_cell(&mut self, name: &str, rebinds: bool, span: Span) {
        let state = self.cell_state(name, rebinds);
        self.change_state(state, span);
    }

    /// The shared state of the enclosing functions' variable `name` ([`Self::change_cell`]).
    fn cell_state(&self, name: &str, rebinds: bool) -> SharedState {
        self.cell_owner(name)
            .map_or(SharedState::Global(name.to_owned()), |owner| {
                SharedState::Cell(CellChange {
                    owner,
                    name: name.to_owned(),
                    rebinds,
                })
            })
    }

    /// The shared state the object `var` holds may be reached from: each module global and
    /// closure cell, or, when the walk is open past its budget, a module global whose name is not
    /// known (an empty name).
    fn shared_states(&self, var: VarId) -> Vec<SharedState> {
        match self.global_roots(var) {
            Answer::Known(roots) => roots.iter().map(|root| self.root_state(*root)).collect(),
            Answer::Open => vec![SharedState::Global(String::new())],
        }
    }

    /// The enclosing function whose variable `name` is (the nearest one whose nested functions
    /// capture it), by qualname.
    fn cell_owner(&self, name: &str) -> Option<String> {
        self.cx
            .ir()
            .enclosing_functions(self.f)
            .map(func_qualname)
            .find(|outer| self.cx.captures(outer, name))
            .map(str::to_owned)
    }

    /// The shared state the call at `site` hands to its project callee `callee`: the receiver
    /// `recv` (parameter 0) and the arguments `bound` (parameter, variable).
    fn handed(
        &self,
        site: Span,
        callee: usize,
        recv: Option<VarId>,
        bound: &[(u8, VarId)],
    ) -> Vec<HandedState> {
        let args = recv
            .map(|r| (0, r))
            .into_iter()
            .chain(bound.iter().copied());
        args.flat_map(|(param, var)| {
            self.shared_states(var)
                .into_iter()
                .map(move |state| HandedState {
                    site,
                    callee,
                    param,
                    state,
                })
        })
        .collect()
    }

    /// The module globals the call hands its project callee `callee` (`key`, `decl`, whose
    /// first positional argument binds parameter `offset`) through the defaults `globals` that
    /// name them ([`ProjectDecls::default_globals`]): a default is evaluated once, where the
    /// function is defined, so a call leaving its parameter unbound hands the global itself. A
    /// global of another module is named with that module (`pkg.m._seen`).
    fn handed_defaults(
        &self,
        call: &Call<'_>,
        (key, decl, offset): (&FuncKey, &FunctionDecl, usize),
        callee: usize,
        passing: &Bindings<'_>,
        globals: &[(u8, Box<str>)],
    ) -> Vec<HandedState> {
        let own = key.module == self.cx.module_name();
        passing
            .unbound_defaults(call, decl, offset, globals)
            .map(|(param, name)| HandedState {
                site: call.span,
                callee,
                param,
                state: SharedState::Global(if own {
                    name.to_owned()
                } else {
                    format!("{}.{name}", key.module)
                }),
            })
            .collect()
    }

    /// A change of the object `var` holds, at `span`: a change of the global or closure cell it
    /// is reached from, if any. Whether it changes a module global is known here, where its
    /// effect point is ([`Self::reached_state`]). Which states it changes is found once the
    /// body is read ([`Self::add_object_changes`]).
    fn change_object(&mut self, var: VarId, span: Span) {
        if !self.opt_in.shared_state {
            return;
        }
        let reached = self.reached_state(var);
        if reached.global() {
            self.effect_point(raises::Targets {
                globals: true,
                ..raises::Targets::default()
            });
            self.summary.shared_state_mut().globals = true;
        }
        let before = (self.summary.shared_state.as_ref()).map_or(0, |f| f.changed.len());
        self.object_changes.push((var, span, before, reached));
    }

    /// The changes of shared state of the objects [`Self::change_object`] recorded: each module
    /// global and closure cell an object may be reached from ([`Self::shared_states`]), with
    /// the span of the first change that reaches it, which is the change of it
    /// [`SharedStateFacts::normalize`] keeps. One walk over the changes in the order of their
    /// spans visits each value once: a value an earlier change reached was changed there
    /// first, and so was each value it is reached from. Each change of state goes where its
    /// object change was recorded among the other changes of state, which decides the change
    /// `normalize` keeps of two at one start. Past the budget, each change the walk did not
    /// finish keeps the state it was found to reach when it was recorded ([`Reached::states`]).
    fn add_object_changes(&mut self) {
        let mut changes = std::mem::take(&mut self.object_changes);
        changes.sort_by_key(|&(_, span, ..)| span.start);
        let mut found: Vec<(usize, SharedState, Span)> = Vec::new();
        let mut current = 0;
        let next = |node: ChangeNode, out: &mut Vec<ChangeNode>| match node {
            ChangeNode::Change(i) => out.push(ChangeNode::Value(changes[i].0)),
            ChangeNode::Value(v) => self.root_sources(v, |s| out.push(ChangeNode::Value(s))),
        };
        let visit = |node: ChangeNode| {
            match node {
                ChangeNode::Change(i) => current = i,
                ChangeNode::Value(v) => {
                    let (_, span, before, _) = changes[current];
                    let roots = self.own_roots(v);
                    let states = roots.iter().map(|root| self.root_state(*root));
                    found.extend(states.map(|state| (before, state, span)));
                }
            }
            Visit::<()>::Expand
        };
        let starts = (0..changes.len()).map(ChangeNode::Change);
        let done = match reach(&self.walk_budget, starts, next, visit) {
            Answer::Known(_) => changes.len(),
            Answer::Open => current,
        };
        found.extend(
            (changes[done..].iter()).flat_map(|(_, span, before, reached)| {
                (reached.states()).map(move |state| (*before, state, *span))
            }),
        );
        if found.is_empty() {
            return;
        }
        found.sort_by_key(|&(before, ..)| before);
        let f = self.summary.shared_state_mut();
        // A change kept as more than one closure cell reads as a module global.
        f.globals |= (found.iter()).any(|(_, state, _)| matches!(state, SharedState::Global(_)));
        f.cells
            .extend(found.iter().filter_map(|(_, state, _)| match state {
                SharedState::Cell(cell) => Some(cell.clone()),
                SharedState::Global(_) => None,
            }));
        // A recorded object change goes before the change of state that was recorded at its
        // count of changes.
        let mut all: Vec<(usize, (SharedState, Span))> = (std::mem::take(&mut f.changed))
            .into_iter()
            .enumerate()
            .map(|(i, change)| (2 * i + 1, change))
            .chain(
                found
                    .into_iter()
                    .map(|(before, state, span)| (2 * before, (state, span))),
            )
            .collect();
        all.sort_by_key(|&(order, _)| order);
        f.changed = all.into_iter().map(|(_, change)| change).collect();
    }

    /// [`EffectSummary::new_cells`]: the captured variables every assignment of which binds a
    /// new container (a display, or a copy of one).
    fn find_new_cells(&mut self) {
        let f = self.f;
        if f.captured_vars.is_empty() || !self.opt_in.shared_state {
            return;
        }
        let new_container = |v: VarId| {
            matches!(
                self.defs.get(&v).map(|i| &i.kind),
                Some(InstKind::AllocBuiltin { .. } | InstKind::DictLiteral { .. })
            )
        };
        let mut bound_otherwise: FxHashSet<&str> =
            f.params.iter().map(|p| p.name.as_str()).collect();
        for inst in f.blocks.iter().flat_map(|b| &b.insts) {
            let Some(dst) = inst.kind.dst() else { continue };
            let Some(name) = f.var_name(dst) else {
                continue;
            };
            let new = match &inst.kind {
                InstKind::Copy { src, .. } => new_container(*src),
                kind => matches!(
                    kind,
                    InstKind::AllocBuiltin { .. } | InstKind::DictLiteral { .. }
                ),
            };
            if !new {
                bound_otherwise.insert(name);
            }
        }
        let new_cells: Vec<String> = f
            .captured_vars
            .iter()
            .filter(|c| !bound_otherwise.contains(c.as_str()))
            .cloned()
            .collect();
        if !new_cells.is_empty() {
            self.summary.shared_state_mut().new_cells = new_cells;
        }
    }

    /// The project class a call constructs: a call of a class object (`Model(...)`,
    /// `cls(...)`, a property's or an attribute's value `self.model_type(...)`), or of a class
    /// reached through a module or class (`models.Model(...)`), or an allocation by
    /// `object.__new__` ([`Self::bare_allocation`]).
    fn construction(&self, kind: &InstKind) -> Option<String> {
        let project = self.cx.project;
        match kind {
            InstKind::Call {
                callee_var: Some(c),
                args,
                ..
            } => match self.val(*c) {
                Some(Val::Ref(fqn)) if fqn == "builtins.object.__new__" => {
                    self.bare_allocation(args)
                }
                Some(_) => self.class_called(*c),
                None => self
                    .typed_partial(*c)?
                    .callable
                    .class_object(project)
                    .map(str::to_owned),
            },
            InstKind::MethodCall { recv, method, .. }
                if let Some(class) = self.held_class(*recv, method) =>
            {
                Some(class)
            }
            InstKind::MethodCall {
                recv, method, args, ..
            } => match self.val(*recv)?.tied() {
                Val::Ref(owner) => {
                    let fqn = project.object_named(&format!("{owner}.{method}"), self.cx.asker());
                    if fqn == "builtins.object.__new__"
                        || method == "__new__"
                            && project.is_project_class(owner)
                            && project.new_is_object_new(owner, false, self.cx.kb)
                    {
                        return self.bare_allocation(args);
                    }
                    project.is_project_class(&fqn).then_some(fqn)
                }
                Val::Class(owner)
                    if method == "__new__"
                        && project.new_is_object_new(owner, false, self.cx.kb) =>
                {
                    self.bare_allocation(args)
                }
                Val::Super(owner)
                    if method == "__new__"
                        && project.new_is_object_new(owner, true, self.cx.kb) =>
                {
                    self.bare_allocation(args)
                }
                // `self.factory(...)` of a class body binding `factory` to a class.
                Val::Inst(class, _) | Val::Class(class)
                    if let Some((named, _)) =
                        project.class_alias(class, method, self.cx.asker()) =>
                {
                    let fqn = project.object_named(&named, self.cx.asker());
                    project.is_project_class(&fqn).then_some(fqn)
                }
                recv => self
                    .cx
                    .called_member(recv.closed().recv()?, method)??
                    .class_object(project)
                    .map(str::to_owned),
            },
            _ => None,
        }
    }

    /// The project class `object.__new__(cls, ...)` allocates an instance of, without running
    /// its `__init__`: the class object passed first.
    fn bare_allocation(&self, args: &[VarId]) -> Option<String> {
        self.class_called(*args.first()?)
    }

    /// The callable a call of `var` calls with the call's own positions, and what the object
    /// adds, when `var` holds a `functools.partial` object the function does not make (an item
    /// of a table, `POLICY[kind]`) of a named object, or of one of several, holding no
    /// positions: its type says so, and calling it runs what a call of the callable written out
    /// runs. One the function makes is [`Self::partial`]'s.
    fn typed_partial(&self, var: VarId) -> Option<TypedPartial> {
        if self.partial(var).is_some() {
            return None;
        }
        // A partial object an open value holds is read through, its callable one candidate
        // only ([`Val::Open`]).
        let ty = self.inferred.ty(var)?;
        match ty.through_open() {
            Ty::Partial(callable, held, keywords) if *held != Held::Positions => {
                let val = (**callable).clone().opened_as(ty.opening()).val()?;
                let inner = self.cx.called_keywords(Some(&val));
                Some(TypedPartial {
                    names: Ty::named(callable).to_vec(),
                    callable: val,
                    held: *held,
                    keywords: keywords.over(&inner),
                })
            }
            _ => None,
        }
    }

    /// The project class calling `callee` constructs (`Model`, `cls` in a class method).
    fn class_called(&self, callee: VarId) -> Option<String> {
        self.val(callee)?
            .tied()
            .class_object(self.cx.project)
            .map(str::to_owned)
    }

    /// [`Self::fresh`]: the results of constructing a project class
    /// ([`Self::construction`]), then a monotone fixpoint over copies and phis.
    fn build_fresh(&mut self) {
        for inst in self.f.blocks.iter().flat_map(|b| &b.insts) {
            if let Some(dst) = inst.kind.dst()
                && self.construction(&inst.kind).is_some()
            {
                self.fresh.insert(dst);
            }
        }
        loop {
            let before = self.fresh.len();
            for bb in &self.f.blocks {
                for phi in &bb.phis {
                    let mut inputs = phi
                        .incoming
                        .iter()
                        .map(|(_, v)| *v)
                        .filter(|v| *v != phi.dst);
                    let first = inputs.next();
                    if first.is_some_and(|v| self.fresh.contains(&v))
                        && inputs.all(|v| self.fresh.contains(&v))
                    {
                        self.fresh.insert(phi.dst);
                    }
                }
                for inst in &bb.insts {
                    if let InstKind::Copy { dst, src } = &inst.kind
                        && self.fresh.contains(src)
                    {
                        self.fresh.insert(*dst);
                    }
                }
            }
            if self.fresh.len() == before {
                return;
            }
        }
    }

    /// Whether `var` is an instance the function constructs (`Self::fresh`).
    fn is_fresh(&self, var: VarId) -> bool {
        self.fresh.contains(&var)
    }

    /// The class line of the class `var` is exactly an instance of ([`ArgOrigin::exact`]).
    /// The class `var` is an instance of, with whether it is exactly that class
    /// ([`ArgOrigin::class`], [`ArgOrigin::exact`]).
    ///
    /// A parameter passed as itself has no class here: a test of it is its callers' to decide,
    /// and the call sites stay those of the function whatever its annotations say.
    fn class_line(&self, var: VarId) -> (Option<SharedLine>, bool) {
        if matches!(self.param_alias.get(&var), Some((_, None))) {
            return (None, false);
        }
        match self.val(var) {
            Some(Val::Inst(class, reach)) => {
                (Some(self.cx.project.lineage(class)), reach.is_exact())
            }
            _ => (None, false),
        }
    }

    fn owner_of(&self, var: VarId) -> Owner {
        Owner {
            is_self: self.self_vars.contains(&var),
            param: self.param_alias.get(&var).cloned(),
            typed_classes: self.owner_classes(var),
            may_params: self.may_params.get(&var).copied().unwrap_or(0),
            fresh: self.is_fresh(var),
            reach: self.reach_of(var),
            var: Some(var),
            value: None,
            unknown_class: self.unknown_class(var),
            any_module: self.any_module(var),
            guessed: self.guessed_classes(var),
        }
    }

    /// The project classes `var`'s object may be an instance of ([`Self::project_classes`]),
    /// and, when it may be any module, each project subclass of `types.ModuleType`
    /// (`sys.modules[__name__].__class__ = LazyModule`), as the store walk files a store
    /// through such a value.
    fn owner_classes(&self, var: VarId) -> Vec<String> {
        let mut out = self.project_classes(var);
        if self.any_module(var) {
            let project = self.cx.project;
            let modules = project.subclasses_of("types.ModuleType", self.cx.asker());
            out.extend(
                modules
                    .into_iter()
                    .filter(|c| !out.contains(c))
                    .collect::<Vec<_>>(),
            );
        }
        out
    }

    /// Whether `var`'s object may be any module (`types.ModuleType`, the values of
    /// `sys.modules`): a module heki does not name.
    fn any_module(&self, var: VarId) -> bool {
        match self.val(var) {
            Some(Val::Inst(c, _)) => resolver::is_any_module(c),
            Some(Val::Union(cs)) => cs.iter().any(|c| resolver::is_any_module(c)),
            _ => false,
        }
    }

    /// Whether the classes of `var` are heki's guess ([`crate::infer::Inferred::holds_guess`]):
    /// a check narrowing it to others states them.
    fn guessed_classes(&self, var: VarId) -> bool {
        self.inferred.holds_guess(var) && self.val(var) == self.types.get(&var)
    }

    /// [`RareOrigin::held`] of `var`: of an instance of one class whose type carries what its
    /// construction bound (`Args::Fields`), the attributes holding instances of project
    /// classes, where no other store changes the attribute ([`ProjectDecls::field_holds_given`]).
    fn held_classes(&self, var: VarId) -> Vec<HeldClasses> {
        let Some(Ty::Inst(o)) = self.inferred.ty(var) else {
            return Vec::new();
        };
        let Args::Fields(fields) = &o.args else {
            return Vec::new();
        };
        let mut out: Vec<HeldClasses> = (fields.iter())
            .filter(|(attr, _)| self.cx.project.field_holds_given(&o.class, attr))
            .filter_map(|(attr, held)| match held {
                // An object typed as a protocol may be of a class that does not derive from it.
                Elem::Of(t @ (Ty::Inst(_) | Ty::Union(_)))
                    if (t.members().iter())
                        .all(|m| self.cx.project.protocol(&m.class).is_none()) =>
                {
                    Some(HeldClasses {
                        attr: attr.clone(),
                        classes: (t.members().iter())
                            .map(|m| self.cx.project.lineage(&m.class))
                            .collect(),
                    })
                }
                _ => None,
            })
            .collect();
        out.sort_unstable_by(|a, b| a.attr.cmp(&b.attr));
        out
    }

    fn origin(&self, var: VarId) -> ArgOrigin {
        self.origin_with_paths(var, None)
    }

    fn origin_with_paths(&self, var: VarId, retained: Option<&Budget>) -> ArgOrigin {
        let (class, exact) = self.class_line(var);
        let field = self.obj_attr_alias.get(&var);
        // A helper handed an instance holding items changes them (`fill(imports)`), also one an
        // attribute holds (`fill(model.imports)`), which changes the attribute too.
        let items = self.items_of(var);
        let typed = field.filter(|a| a.classes.len() == 1);
        let typed_field = typed.map(|a| (a.classes[0].clone(), a.attr.clone()));
        let typed_items = (items.as_ref())
            .filter(|a| a.classes.len() == 1)
            .map(|a| a.classes[0].clone());
        let typed_instance = self.project_class(var);
        let implementers = typed_instance
            .as_deref()
            .filter(|_| self.contracts.is_some())
            .and_then(|class| self.cx.project.protocol(class))
            .map(|implemented| match implemented.listed(self.cx.asker()) {
                Some(classes) => Implementers::Listed(classes.to_vec()),
                None => Implementers::Unlisted,
            });
        let param_elements = self.element_paths(var, ItemStep::Below, retained);
        let param_entries = self.entry_params(var, ItemStep::Below, &param_elements);
        let mut origin = ArgOrigin {
            param: self.param_alias.get(&var).cloned(),
            typed_instance,
            may_params: self.may_params.get(&var).copied().unwrap_or(0),
            indexed_params: self.indexed_params(var, ItemStep::Below),
            indexed_item_params: self.indexed_params(var, ItemStep::Items(None)),
            retyped: self.retyped.contains(&var),
            fresh: self.is_fresh(var) || field.or(items.as_ref()).is_some_and(|a| a.fresh),
            class,
            exact,
            binding: None,
            new_object: NewArg::Old,
            handed: false,
            members_handed: false,
            ..ArgOrigin::default()
        };
        origin.set_rare(RareOrigin {
            param_slot: self.param_slot_alias.get(&var).cloned(),
            param_elements,
            param_entries,
            param_copy: self.param_copy_alias.get(&var).cloned(),
            self_attr: self.self_attr_alias.get(&var).cloned(),
            typed_field,
            typed_field_holder: typed.map_or(0, |a| a.obj_params),
            typed_items,
            implementers,
            held: self.held_classes(var),
            reach: self.reach_of(var),
            targets: None,
            origins: None,
        });
        let instances: Vec<&String> = origin.instance_classes().collect();
        if let Some(targets) = self.arg_targets(origin.rare().typed_field.as_ref(), &instances) {
            origin.change_rare(|rare| rare.targets = Some(targets));
        }
        origin
    }

    /// [`RareOrigin::targets`] of an argument that is the field `field` and an instance of one
    /// of `instances` (`None` without an `invalidation` contract naming either).
    fn arg_targets(
        &self,
        field: Option<&(String, String)>,
        instances: &[&String],
    ) -> Option<Box<ArgTargets>> {
        let c = self.contracts.filter(|_| self.events.is_some())?;
        let with_bases = |class: &str| ContractClass::lineage(self.cx.project, class);
        let field = field.map_or(0, |(class, attr)| c.target_of(&with_bases(class), attr));
        let classes: Vec<Vec<ContractClass>> = instances.iter().map(|c| with_bases(c)).collect();
        let classes = if classes.iter().any(|line| c.names_class(line)) {
            classes
        } else {
            Vec::new()
        };
        (field != 0 || !classes.is_empty()).then(|| Box::new(ArgTargets { field, classes }))
    }

    /// The string constant behind `var` ([`TypeCtx::str_constant_with`]).
    fn resolved_str(&self, var: VarId) -> Option<String> {
        self.cx
            .str_constant_with(var, &|v| self.defs.get(&v).copied(), &self.types)
    }

    /// The name the variable `key` holding an attribute name names ([`stores::key_name`]).
    fn key_name(&self, key: VarId) -> AttrName<'static> {
        let def = |v: VarId| self.defs.get(&v).copied();
        stores::key_name(self.cx, self.f, key, &def, &self.types)
    }

    /// Whether `key` names a function the object `var` holds has ([`stores::function_holder`]).
    fn lists(&self, var: VarId, key: VarId) -> bool {
        let def = |v: VarId| self.defs.get(&v).copied();
        stores::function_holder(self.cx, self.f, key, &def, &self.types)
            .is_some_and(|of| self.shape.copy_root(of) == self.shape.copy_root(var))
    }

    /// The names the keys of `other` name, stored by `ns.update(other)` ([`stores::update_keys`]).
    fn update_keys(&self, other: VarId) -> AttrName<'static> {
        let def = |v: VarId| self.defs.get(&v).copied();
        stores::update_keys(self.cx, self.f, other, &def, &self.types)
    }

    /// Whether the call of `symbol` storing or deleting the attribute `name` on `obj`'s object
    /// raises: `setattr` or `delattr` where a plain store would ([`Self::refuses_store`]), not
    /// `object.__setattr__`, which gets past the class's own refusal.
    fn refused(&self, symbol: &str, obj: VarId, name: &AttrName<'_>) -> bool {
        matches!(symbol, "builtins.setattr" | "builtins.delattr")
            && matches!(name, AttrName::Named(attr) if self.refuses_store(obj, attr))
    }

    /// A store (`removes`: a deletion) of the attribute `name` names on `owner`'s object through
    /// its namespace or `setattr`: a write of each name a constant gives, or of a name heki
    /// cannot read ([`Self::computed_name`]).
    fn write_named(
        &mut self,
        owner: Owner,
        (name, name_var): (&AttrName<'_>, Option<VarId>),
        removes: bool,
        kind: WriteKind,
        span: Span,
    ) {
        let name_param = name_var.and_then(|v| self.exact_param_index(v));
        let computed = ComputedName {
            param: name_param,
            ends: name.ends(),
            function: matches!(name, AttrName::Unknown)
                && (name_var.zip(owner.var)).is_some_and(|(n, v)| self.lists(v, n)),
        };
        let own = removes && self.is_own_instance(owner.is_self, owner.param.as_ref());
        let attrs: Vec<&str> = match name {
            AttrName::Named(attr) => vec![attr],
            AttrName::OneOf(attrs) => attrs.iter().map(String::as_str).collect(),
            _ if removes => {
                if let Some(p) = name_param.filter(|_| own) {
                    (self.summary.invalidates_cached).insert(crate::entry_named_by_param(p));
                }
                return self.computed_name(&owner, (Adds::Nothing, computed), kind, span);
            }
            AttrName::KeyOf(sources) => {
                let adds = Adds::UnlessKeysOf(sources);
                return self.computed_name(&owner, (adds, computed), kind, span);
            }
            AttrName::Built { .. } | AttrName::Unknown => {
                return self.computed_name(&owner, (Adds::Any, computed), kind, span);
            }
        };
        for attr in attrs {
            if own {
                self.summary.invalidates_cached.insert(attr.to_owned());
            }
            self.write_owner_attr(owner.clone(), attr, kind, span);
        }
    }

    /// Whether the object the variable `is_self` says is `self`, or is the parameter `param`
    /// gives, is the function's own instance, whose entries [`EffectSummary::invalidates_cached`]
    /// lists: a method's `self`, or a function's first parameter where the function is defined
    /// outside a class ([`cache_flow::is_plain_function`]), the instance a call hands it.
    fn is_own_instance(&self, is_self: bool, param: Option<&(u8, Option<String>)>) -> bool {
        is_self || (cache_flow::is_plain_function(self.f) && param == Some(&(0, None)))
    }

    /// [`Self::memo_fills`]: the writes of the parameters' own attributes that fill a memo or
    /// initialize lazily ([`cache_flow::attr_writes`], each parameter an object of its own), and
    /// the fills of a container a parameter has as its default (`def f(x, _memo={})`).
    fn memo_fills(&self) -> FxHashSet<(BlockId, usize)> {
        if self.f.params.is_empty() {
            return FxHashSet::default();
        }
        let objects: FxHashMap<VarId, u32> = self
            .param_alias
            .iter()
            .filter(|(_, (_, path))| path.is_none())
            .map(|(v, (i, _))| (*v, u32::from(*i)))
            .collect();
        let defaults: Vec<(VarId, cache_flow::Held<'_>)> = objects
            .iter()
            .filter_map(|(v, i)| {
                let p = &self.f.params[*i as usize];
                p.container_default.then_some((*v, (*i, p.name.as_str())))
            })
            .collect();
        cache_flow::container_writes(self.shape, &objects, &defaults)
            .into_iter()
            .filter(|(attr, w)| w.fills_lazily(attr))
            .map(|(_, w)| (w.block, w.index as usize))
            .collect()
    }

    /// The parameter (or the object `p.a` holds) the result of `kind` is a shallow copy of
    /// (`EffectSummary::changed_param_attrs`), holding nothing else ([`readonly::copy_of`]: a copy
    /// call of the catalog or a copy method given it alone, `copy.copy(p)`, `dict(p)`,
    /// `p.copy()`, or a display that only unpacks it, `{**p}`, `[*p]`), of the parameter itself,
    /// of `p.a`, or of such a copy.
    fn shallow_copied_param(&self, kind: &InstKind) -> Option<(u8, Option<String>)> {
        let callee = self.callee_of(kind);
        let copy = readonly::copy_of(self.f, kind, &callee, self.cx.kb).filter(|c| !c.deep)?;
        let mut originals = copy.operands.iter().filter_map(|v| {
            self.param_alias
                .get(v)
                .or_else(|| self.param_copy_alias.get(v))
        });
        let first = originals.next()?;
        originals.all(|o| o == first).then(|| first.clone())
    }

    /// What the call instruction `kind` calls (`Unresolved` for any other instruction).
    fn callee_of(&self, kind: &InstKind) -> Callee {
        match kind {
            InstKind::Call { callee_var, .. } => {
                self.cx.resolve_call(callee_var.and_then(|v| self.val(v)))
            }
            InstKind::MethodCall { recv, method, .. } => self.method_callee(*recv, method),
            _ => Callee::Unresolved,
        }
    }

    /// The keywords calling `var`, a bound method (`m = obj.method`), passes besides those the
    /// call writes: those of a `functools.partial` class attribute ([`Call::held`]).
    fn held_keywords(&self, var: VarId) -> HeldKeywords {
        self.bound_method(var)
            .map_or_else(HeldKeywords::default, |(recv, method)| {
                self.cx.method_keywords(self.val(recv), &method)
            })
    }

    /// The project class `recv.method(...)` constructs when `method` holds it: an attribute of
    /// an instance holding the class ([`TypeCtx::field_held`]), or a class attribute or a module
    /// global bound to a `functools.partial` object of it (`ClassAlias::partial`,
    /// [`TypeCtx::global_partial`]).
    fn held_class(&self, recv: VarId, method: &str) -> Option<String> {
        use crate::resolver::FieldHeld;
        let project = self.cx.project;
        let class = match self
            .inferred
            .ty(recv)
            .and_then(|t| self.cx.field_held(t, method))
        {
            Some(FieldHeld::Built(crate::types::Elem::Of(crate::types::Ty::Ref(fqn)))) => {
                fqn.clone()
            }
            Some(FieldHeld::Joined(crate::types::Ty::Ref(fqn))) => fqn,
            Some(_) => return None,
            None => match self.val(recv)? {
                Val::Ref(owner) if !project.is_project_class(owner) => {
                    let member =
                        project.object_named(&format!("{owner}.{method}"), self.cx.asker());
                    let (callable, ..) = self.cx.global_partial(&member)?;
                    callable.val()?.class_object(project)?.to_owned()
                }
                Val::Ref(owner) | Val::Inst(owner, _) | Val::Class(owner) => {
                    let partial = project
                        .class_aliases(owner, method, self.cx.asker())?
                        .partial?;
                    project.object_named(&partial.callable, self.cx.asker())
                }
                _ => return None,
            },
        };
        project.is_project_class(&class).then_some(class)
    }

    /// What `recv.method(...)` calls ([`TypeCtx::resolve_method_of`]).
    fn method_callee(&self, recv: VarId, method: &str) -> Callee {
        self.cx
            .resolve_method_of(self.val(recv), self.inferred.ty(recv), method)
    }

    /// `MUT202` derivations of a call's result from its receiver and from its first argument
    /// (copies and element views; see [`readonly::call_derivation`]).
    fn derivations(&self, kind: &InstKind) -> Vec<(VarId, Derivation)> {
        let (recv, method, args, kwargs, callee) = match kind {
            InstKind::Call {
                callee_var,
                args,
                kwargs,
                ..
            } => (
                None,
                None,
                args,
                kwargs,
                self.cx.resolve_call(callee_var.and_then(|v| self.val(v))),
            ),
            InstKind::MethodCall {
                recv,
                method,
                args,
                kwargs,
                ..
            } => (
                Some(*recv),
                Some(method.as_str()),
                args,
                kwargs,
                self.method_callee(*recv, method),
            ),
            _ => return Vec::new(),
        };
        let deep =
            readonly::deep_copy_requested(kwargs, |v| self.shape.bool_const(v) == Some(true));
        let own_items = args.len() > 1 || !kwargs.is_empty();
        let mut out = Vec::new();
        if let Some(r) = recv
            && let Some(d) = readonly::call_derivation(method, &callee, self.cx.kb, deep, own_items)
        {
            out.push((r, d));
        }
        if let Some((a, own_items)) = readonly::first_operand(&callee, args, kwargs)
            && let Some(d) = readonly::call_derivation(None, &callee, self.cx.kb, deep, own_items)
        {
            out.push((a, d));
        }
        out
    }

    /// [`Self::pos`] as the construction recorder counts positions.
    fn at(&self) -> Pos {
        let (bb, index) = self.pos;
        (bb.0, u32::try_from(index).unwrap_or(u32::MAX))
    }

    fn run(mut self) -> Extracted {
        let f = self.f;
        self.call_classes = self.call_classes_of();
        if self.opt_in.site_paths() {
            self.path_facts();
        }
        let reads_external =
            self.contracts.is_some_and(|c| c.reads_external()) || self.opt_in.environment;
        let names_namespaces = self.contracts.is_some_and(|c| c.names_namespaces());
        let reads_modules = self.contracts.is_some_and(|c| c.reads_modules());
        let computed_reads = self.contracts.is_some_and(|c| c.computed_reads());
        let imported_modules = self.opt_in.imported_modules;
        for bb in &f.blocks {
            for (index, inst) in bb.insts.iter().enumerate() {
                self.pos = (bb.id, index);
                self.visit(bb.id, index, &inst.kind, inst.span);
                if imported_modules {
                    self.imported_by_statement(&inst.kind, inst.span);
                }
                if reads_external {
                    self.external_read(&inst.kind, inst.span);
                }
                if names_namespaces {
                    self.imported_namespace_read(&inst.kind, inst.span);
                    self.own_global_read(&inst.kind, inst.span);
                }
                if reads_modules {
                    self.module_read(&inst.kind, inst.span);
                }
                if computed_reads {
                    self.namespace_read(&inst.kind, inst.span);
                }
                self.pos = (bb.id, index);
                let own = (own_special_methods(f, &inst.kind))
                    .or_else(|| self.item_by_subscript(&inst.kind))
                    .map(ImplicitMethod::Special);
                let methods = own
                    .into_iter()
                    .chain(std::mem::take(&mut self.pending_methods));
                let calls = self.implicit_calls_at(bb.id, Some(&inst.kind), methods, inst.span);
                self.make_implicit_calls(calls);
            }
            if let (Some(end), Some(span)) = (bb.end_special_methods(), bb.term_span) {
                self.pos = (bb.id, bb.insts.len());
                let calls =
                    self.implicit_calls_at(bb.id, None, [ImplicitMethod::Special(end)], span);
                self.make_implicit_calls(calls);
            }
            // `return vars(self)` hands every attribute to the caller.
            if computed_reads
                && let (Terminator::Return(Some(v)), Some(span)) = (&bb.terminator, bb.term_span)
                && let Some(owner) = self.dict_of.get(v).cloned()
            {
                self.computed_read(&owner, ReadKind::DictDirect, span);
            }
        }
        if self.opt_in.site_paths() {
            self.join_finally_copies();
        }
        let raised = self.raised_classes();
        self.construct_raised(raised);
        self.must_through_one_of();
        self.param_call_facts();
        if self.contracts.is_some() || self.opt_in.imports {
            self.decorator_patches();
        }
        if self.opt_in.imports {
            let (changes, placed) = self.import_system_changes();
            self.loads_dynamically |= changes;
            self.modules_placed = placed;
        }
        if self.contracts.is_some_and(|c| c.import_probes()) {
            self.import_probes();
        }
        let mut references = if self.references {
            self.reference_sites()
        } else {
            Vec::new()
        };
        if self.contracts.is_some_and(|c| c.reference_bases()) {
            references.extend(self.base_sites());
        }
        references.append(&mut self.declared_calls);
        if self.opt_in.kept_values {
            self.kept_value_points();
        }
        self.self_container_changes();
        if self.opt_in.locks {
            self.lock_gives_back();
        }
        self.lock_owner_tests();
        if self.opt_in.guarded {
            self.guarded_facts();
        }
        if self.opt_in.task_scopes {
            self.task_scope_facts();
        }
        if self.opt_in.path_changes {
            self.path_change_facts();
        }
        if self.opt_in.call_cycles {
            self.summary.error_report = cli_boundary::of_function(self.shape, self.cx, &self.types);
        }
        if self.opt_in.raises {
            self.raise_facts();
        }
        self.resolve_construction();
        if self.opt_in.only_read {
            self.only_read_facts();
        }
        if self.opt_in.return_origins {
            self.returned_origins();
        }
        if self.opt_in.raise_effects {
            self.class_returns();
        }
        if !self.pending_starts.is_empty() {
            let pending = std::mem::take(&mut self.pending_starts);
            self.summary.party_starts = starts::with_handle_uses(self.shape, pending);
        }
        self.wait_facts();
        let fresh_return = if self.opt_in.fresh_returns {
            self.fresh_return()
        } else {
            None
        };
        if self.opt_in.set_order {
            let calls: Vec<order_flow::OrderCall<'_>> = self
                .project_calls
                .iter()
                .map(|c| order_flow::OrderCall {
                    at: c.at,
                    dst: c.dst,
                    span: self.sites[c.site].span,
                    candidates: &c.params,
                    recv: c.recv,
                })
                .collect();
            let set_order = order_flow::local_facts(
                order_flow::LocalInput {
                    f,
                    shape: self.shape,
                    cx: self.cx,
                    types: &self.types,
                    inferred: &self.inferred,
                    callees: &self.callees,
                    slots: &|| self.item_slots(),
                },
                &calls,
            );
            self.summary.set_order = set_order;
        }
        let calls: Vec<data_values::DataCall<'_>> =
            if self.opt_in.data_values || self.opt_in.listed_paths {
                (self.project_calls.iter())
                    .map(|c| data_values::DataCall {
                        at: c.at,
                        dst: c.dst,
                        span: self.sites[c.site].span,
                        candidates: &c.params,
                    })
                    .collect()
            } else {
                Vec::new()
            };
        if self.opt_in.listed_paths {
            self.summary.listed_paths = data_values::listed::local_facts(
                data_values::listed::LocalInput {
                    f,
                    shape: self.shape,
                    cx: self.cx,
                    inferred: &self.inferred,
                    callees: &self.callees,
                },
                &calls,
            );
        }
        if self.opt_in.data_values {
            self.summary.data_values = data_values::local_facts(
                data_values::LocalInput {
                    f,
                    shape: self.shape,
                    cx: self.cx,
                    types: &self.types,
                    inferred: &self.inferred,
                    callees: &self.callees,
                    isinstance_classes: &self.isinstance_classes,
                },
                &calls,
            );
        }
        if self.contracts.is_some_and(|c| c.walks()) {
            self.summary.walks = self.walk_facts();
        }
        self.iterations();
        if self.opt_in.iterations {
            let site_spans: FxHashSet<Span> = self.sites.iter().map(|s| s.span).collect();
            let container_iterations = iterations::container_iterations(
                f,
                self.cx,
                &self.types,
                &self.self_attr_alias,
                &site_spans,
                self.summary.is_generator,
            );
            if !container_iterations.is_empty() {
                self.summary.iteration_facts_mut().container_iterations = container_iterations;
            }
        }
        self.apply_declaration();
        if self.summary.is_cached_property && f.kind == FunctionKind::Sync {
            let (returned, constructions) = self.returned_self_attrs();
            self.summary.returns_self_attrs = returned;
            self.summary.self_attrs_held_by_constructions = constructions;
        }
        // A decorator that may replace the method runs other code at construction.
        if f.owner_class_qualname.is_some()
            && self.key.qualname.rsplit('.').next() == Some("__init__")
            && !self.summary.decorator_may_replace
        {
            self.summary.holds_params = self.params_held_as_self_attrs();
        }
        if f.owner_class_qualname.is_some()
            && self.key.qualname.rsplit('.').next() == Some("__hash__")
        {
            let hashed = self.hashed_whole_self_attrs();
            self.summary.hashed_whole_self_attrs = (!hashed.is_empty()).then(|| Box::new(hashed));
        }
        if f.owner_class_qualname.is_some() {
            let items = self.item_read_self_attrs();
            self.summary.item_read_self_attrs = (!items.is_empty()).then(|| Box::new(items));
        }
        self.keep_returned_tuples();
        self.keep_exit_tests();
        let drops = (self.guards).own_drops(&self.guard_inputs());
        self.summary.drops = (!drops.is_empty()).then(|| Box::new(drops));
        self.summary.refresh_typed_field_writes(self.key);
        self.add_object_changes();
        if let Some(state) = &mut self.summary.shared_state {
            Arc::make_mut(state).normalize();
        }
        let flow = self.events.take().map(|events| {
            let n = self.contracts.map_or(0, |c| c.invalidations());
            let (entry, calls, writes) = invalidation::analyze(self.shape, events, n);
            for (site, flow) in calls {
                self.sites[site].flow = Some(flow);
            }
            FuncFlow {
                entries: vec![entry],
                writes,
            }
        });
        let cells = self.own_cell_aliases();
        let passed_functions = (self.passed_values.iter())
            .map(|v| self.passed_function(*v))
            .collect();
        let forwards_to = self.forwarding.then(|| self.forwarded_callees()).flatten();
        Extracted {
            summary: self.summary,
            sites: self.sites,
            flow,
            references,
            external: self.external,
            cells,
            kept_points: self.kept_points,
            types: self.types,
            blind: self.blind,
            imports: self.imports,
            loads_dynamically: self.loads_dynamically,
            modules_placed: self.modules_placed,
            unawaited: self.unawaited,
            passed_functions,
            forwards_to,
            fresh_return,
            class_runs: self.class_runs,
            references_open: self.references_open,
        }
    }

    /// A call of the catalog entry `entry` with `raises` rows ([`EffectSummary::raises`]): a
    /// row raised on input counts where some value the call is given is no constant.
    fn catalog_raises(
        &mut self,
        bb: BlockId,
        entry: &heki_kb::EcosystemEntry,
        symbol: &str,
        passed: Passed<'_>,
        span: Span,
    ) {
        // The module or class the entry is reached through (`json.loads`) is no value it is given.
        let recv = (passed.recv).filter(|r| !matches!(self.val(*r), Some(Val::Ref(_))));
        let mut given =
            (recv.iter().chain(passed.args)).chain(passed.kwargs.iter().map(|(_, v)| v));
        let constant =
            given.all(|v| self.arg_fact(*v).literal.is_some() || self.resolved_str(*v).is_some());
        // A row with `arguments` is judged by those arguments alone; one left out takes its
        // default, a constant. Called unbound (`str.encode(text, name)`) the receiver is the first
        // positional argument. A `*args` or `**kwargs` may carry any of them.
        let spread = passed.star_from.is_some() || passed.kwargs.iter().any(|(n, _)| n.is_none());
        let is_constant =
            |v: &VarId| self.arg_fact(*v).literal.is_some() || self.resolved_str(*v).is_some();
        let named_constant = |row: &heki_kb::RaisesRow| {
            !spread
                && row.arguments.iter().all(|a| {
                    let by_name = passed
                        .kwargs
                        .iter()
                        .find(|(n, _)| n.as_deref() == Some(&a.name));
                    let at = usize::from(a.index) + usize::from(recv.is_none());
                    let given = by_name.map(|(_, v)| v).or_else(|| passed.args.get(at));
                    given.is_none_or(is_constant)
                })
        };
        let flagged = |row: &heki_kb::RaisesRow| {
            !spread
                && row.unless.iter().any(|a| {
                    let by_name = passed
                        .kwargs
                        .iter()
                        .find(|(n, _)| n.as_deref() == Some(&a.name));
                    let at = usize::from(a.index) + usize::from(recv.is_none());
                    let given = by_name.map(|(_, v)| v).or_else(|| passed.args.get(at));
                    given.is_some_and(|v| {
                        self.arg_fact(*v).literal == Some(heki_kb::LiteralValue::Bool(true))
                    })
                })
        };
        let rows = (entry.raises.iter())
            .filter(|r| !flagged(r))
            .filter(|r| {
                r.on == heki_kb::RaisesOn::Environment
                    || if r.arguments.is_empty() {
                        !constant
                    } else {
                        !named_constant(r)
                    }
            })
            .map(|r| (r.class.clone(), r.on))
            .collect();
        self.raise_calls.push(raises::CatalogCall {
            block: bb,
            at: self.pos.1,
            span,
            callee: entry.api.clone().unwrap_or_else(|| symbol.to_owned()),
            rows,
            constant,
        });
    }

    /// Whether `v` is the literal `1` (an exit status).
    fn is_one(&self, v: Option<&VarId>) -> bool {
        v.is_some_and(|v| self.arg_fact(*v).literal == Some(heki_kb::LiteralValue::Int(1)))
    }

    /// Whether the call `def` passes the literal `1` first (`SystemExit(1)`).
    fn passes_one(&self, def: &InstKind) -> bool {
        matches!(def, InstKind::Call { args, .. } if self.is_one(args.first()))
    }

    /// [`EffectSummary::raises`]: the function's `raise` statements and catalog calls, each
    /// less what the clauses around it take, and the clauses around its calls of project
    /// functions ([`raises::LocalRaises`]).
    fn raise_facts(&mut self) {
        let local = raises::LocalRaises::new(self.shape, self.cx);
        // `return 1`: the exit status of a result, for an entry point (51-3 (b)).
        for bb in &self.f.blocks {
            if let Terminator::Return(Some(v)) = bb.terminator {
                self.pos = (bb.id, bb.insts.len());
                self.exits_with_one |= self.is_one(Some(&v));
            }
        }
        let classes = crate::exc_classes::ExcClasses::new(self.cx.project, self.cx.kb.stubs());
        let mut may = raises::MayRaise {
            open: self.summary.unknown_calls,
            exits_with_one: self.exits_with_one,
            ..raises::MayRaise::default()
        };
        let path = self.path.to_path_buf();
        let mut origins: Vec<(String, raises::Place)> = Vec::new();
        let add = |may: &mut raises::MayRaise, block, class: &str, origin, chain| {
            let mro: Option<Arc<[String]>> = classes.mro(class).map(Arc::from);
            let Some(doubt) = raises::past(&local.levels_at(block), mro.as_deref()) else {
                return false;
            };
            let way = raises::RaiseWay {
                origin: Arc::new(origin),
                chain,
                maybe_taken: doubt,
            };
            may.add(class, mro.as_ref(), way);
            true
        };
        for &(block, _) in &self.f.raises {
            let bb = self.f.block(block);
            // A raise in code no path reaches is recorded before its block becomes unreachable.
            let (&Terminator::Raise(Some(exc)), Some(statement)) = (&bb.terminator, bb.term_span)
            else {
                continue;
            };
            let def = self.defs.get(&exc).map(|i| &i.kind);
            if matches!(def, Some(InstKind::CatchException { .. })) {
                // The caught exception raised again: its clause hands it on.
                continue;
            }
            // The value as it is where the statement raises it (a check before narrows it).
            self.pos = (block, bb.insts.len());
            let message = match def {
                Some(InstKind::Call { args, .. }) => match args.first() {
                    None => raises::Message::Absent,
                    Some(a) if self.resolved_str(*a).is_some() => raises::Message::Constant,
                    Some(_) => raises::Message::Built,
                },
                _ => raises::Message::Built,
            };
            // Python constructs a class it is handed with no arguments.
            let held = self.val(exc);
            may.open |= matches!(held, Some(Val::Open(_)));
            let (class, message) = match (self.class_object_of(exc), held.map(Val::closed)) {
                (Some(class), _) => (class, raises::Message::Absent),
                (None, Some(Val::Inst(class, _))) => (class.clone(), message),
                _ => {
                    may.open = true;
                    continue;
                }
            };
            if class == "builtins.SystemExit" && def.is_some_and(|d| self.passes_one(d)) {
                may.exits_with_one = true;
            }
            let origin = raises::Origin {
                path: path.clone(),
                span: statement,
                kind: raises::OriginKind::Raise { message },
            };
            if add(&mut may, block, &class, origin, Vec::new()) {
                origins.push((class, raises::Place::Raise(block)));
            }
        }
        let mut calls = std::mem::take(&mut self.raise_calls);
        calls.sort_by(|a, b| {
            (a.span.start, a.span.end, &a.callee).cmp(&(b.span.start, b.span.end, &b.callee))
        });
        calls.dedup_by(|a, b| a.span == b.span && a.callee == b.callee);
        for call in calls {
            let hop = Arc::new(self.hop(call.callee.clone(), call.span));
            for (class, on) in &call.rows {
                let origin = raises::Origin {
                    path: path.clone(),
                    span: call.span,
                    kind: raises::OriginKind::Catalog {
                        callee: call.callee.clone(),
                        on: *on,
                        constant: call.constant,
                    },
                };
                if add(&mut may, call.block, class, origin, vec![hop.clone()]) {
                    origins.push((class.clone(), raises::Place::At(call.block, call.at)));
                }
            }
        }
        let mut catches: Vec<(Span, Arc<[raises::Level]>)> = (self.project_calls.iter())
            .filter_map(|c| {
                let levels = local.levels_at(c.at.0);
                (!levels.is_empty()).then(|| (self.sites[c.site].span, levels))
            })
            .collect();
        catches.sort_by_key(|(s, _)| (s.start, s.end));
        catches.dedup_by_key(|(s, _)| (s.start, s.end));
        may.catches = catches;
        if self.opt_in.raise_effects {
            may.effects_open = self.summary.unknown_calls;
            may.order = self.effect_order(&local, &origins);
        }
        if may != raises::MayRaise::default() {
            self.summary.raises = Some(Box::new(may));
        }
    }

    /// The outliving effects the catalog declares of the function itself, which may run
    /// wherever it runs. Read from the declaration, as [`Self::apply_declaration`] runs after
    /// [`Self::raise_facts`].
    fn declared_targets(&self) -> raises::Targets {
        let declared = self.cx.kb.declared(&self.key.fqn());
        let effects = declared.iter().flat_map(|entry| &entry.effects);
        raises::Targets {
            output: effects
                .filter(|e| self.opt_in.keeps(**e))
                .any(|e| *e == ExecEffectKind::Output),
            ..raises::Targets::default()
        }
    }

    /// [`raises::MayRaise::order`]: where the function's own effects and its project calls are
    /// relative to its origins `origins` and its calls. `None` when nothing it does outlives it
    /// or nothing in it may raise.
    fn effect_order(
        &mut self,
        local: &raises::LocalRaises<'_, '_>,
        origins: &[(String, raises::Place)],
    ) -> Option<Box<raises::EffectOrder>> {
        let mut calls: Vec<(Span, Position)> = (self.project_calls.iter())
            .map(|c| (self.sites[c.site].span, c.at))
            .collect();
        calls.sort_by_key(|(s, at)| (s.start, s.end, *at));
        calls.dedup_by_key(|(s, _)| (s.start, s.end));
        // A call heki cannot resolve is open where it runs (an effect point); an A1 hazard
        // (`exec`, `locals()`, a body too large to model) everywhere.
        let mut everywhere = self.declared_targets();
        everywhere.open |= !self.f.a1_hazards.is_empty();
        let effects = std::mem::take(&mut self.effect_points);
        if (origins.is_empty() && calls.is_empty())
            || (effects.is_empty() && calls.is_empty() && everywhere.is_empty())
        {
            return None;
        }
        let input = raises::OrderInput {
            effects: &effects,
            calls: &calls,
            origins,
            everywhere,
        };
        Some(Box::new(local.effect_order(&input)))
    }

    /// The task scopes a context-manager generator holds at its yields
    /// ([`EffectSummary::task_scopes`]; [`EffectSummary::holds_task_scope`] before the calls of
    /// project context managers are joined).
    /// The paths the function changes itself whenever it returns normally
    /// (`EffectSummary::path_changes`, [`fs_paths::own_changes`]); the propagation adds those
    /// of its calls.
    fn path_change_facts(&mut self) {
        let every = |at| self.must_run.get(&at).is_some_and(|run| run.called);
        let changes = fs_paths::own_changes(
            &self.path_cx(),
            &self.live,
            self.windows_reached(),
            self.path,
            every,
        );
        if !changes.0.is_empty() {
            self.summary.path_changes = Some(Box::new(changes));
        }
    }

    /// The paths of the function, as `EFF125` names them.
    fn path_cx(&self) -> fs_paths::PathCx<'_, 'a, 'a> {
        fs_paths::PathCx::new(self.cx, self.shape, self.key, &self.types)
    }

    /// The blocks a run on Windows may reach ([`fs_paths::PathCx::windows_blocks`]): past the
    /// function's budget none, so that no change and no call counts as one Windows runs.
    fn windows_reached(&self) -> &FxHashSet<BlockId> {
        self.windows.get_or_init(|| {
            let budget =
                Budget::of_function("heki_effect::summary::Extractor::windows_reached", self.f);
            self.path_cx()
                .windows_blocks(&budget)
                .open_means(FxHashSet::default())
        })
    }

    fn task_scope_facts(&mut self) {
        if self.f.owner_class.is_some()
            && matches!(self.f.name.as_str(), "__aenter__" | "__enter__")
        {
            self.summary.enters_task_scope =
                task_scopes::enters_task_scope(self.cx, self.shape, &self.types);
            return;
        }
        if !crate::decorators::makes_context_manager(self.f, self.cx.module) {
            return;
        }
        let sites: FxHashMap<Position, Span> = (self.project_calls.iter())
            .map(|c| (c.at, self.sites[c.site].span))
            .collect();
        let held = task_scopes::ScopeHeld::of(self.cx, self.shape, &self.types, &self.live, |at| {
            sites.get(&at).copied()
        });
        let facts = held.facts();
        self.summary.holds_task_scope = task_scopes::HoldsScope::of(facts.covered, facts.yields);
        self.summary.task_scopes = Some(Box::new(facts));
    }

    /// The functions calling the value `v` runs, when heki can tie it to functions: a project
    /// function or method named directly, a bound method (every implementation it may run), a
    /// `functools.partial` object of one, or the argument a call of an identity-typed function
    /// passes on (`late(f)`: [`crate::resolver::ProjectDecls::identity_typed`]). None for a class,
    /// whose call constructs an object, and for any other value.
    fn passed_function(&self, v: VarId) -> Option<Vec<FuncKey>> {
        let wrapped = std::iter::successors(Some(v), |&v| self.identity_wrapped(v));
        let v = wrapped.take(MAX_IDENTITY_WRAPPERS).last()?;
        let target = self.partial(v).map_or(v, |p| p.callable);
        if self.class_called(target).is_some() {
            return None;
        }
        project_functions(self.callable_callee(target).0)
    }

    /// The project functions the lambda this extractor summarizes forwards to: its result is the
    /// value of one call, through copies, whose callee [`Self::passed_function`] ties to
    /// functions (or, for a method call, [`Self::callee_of`] resolves to project functions and
    /// no class is constructed), none of them a lambda. A lambda's key is the key every lambda
    /// of its defining function shares, so selecting it would select all of them. What the
    /// arguments run stays the lambda's own: the lambda remains selected.
    fn forwarded_callees(&self) -> Option<Vec<FuncKey>> {
        // A lambda's body is one expression: its function has one return.
        let returned = self.f.blocks.iter().find_map(|b| match b.terminator {
            Terminator::Return(Some(v)) => Some(v),
            _ => None,
        })?;
        let kind = &self.defs.get(&self.shape.copy_root(returned))?.kind;
        let callees = match kind {
            InstKind::Call {
                callee_var: Some(callee),
                ..
            } => self.passed_function(*callee)?,
            InstKind::MethodCall { .. } if self.construction(kind).is_none() => {
                project_functions(self.callee_of(kind))?
            }
            _ => return None,
        };
        let lambda = |key: &FuncKey| key.qualname.rsplit('.').next() == Some("<lambda>");
        (!callees.iter().any(lambda)).then_some(callees)
    }

    /// The argument of the call making `v` when its callee is one identity-typed project function
    /// and the call passes it one argument: a function called by name (`late(f)`) or through its
    /// module (`model.late(f)`, [`Self::callee_of`]).
    fn identity_wrapped(&self, v: VarId) -> Option<VarId> {
        let kind = &self.defs.get(&self.shape.copy_root(v))?.kind;
        let (InstKind::Call {
            args,
            kwargs,
            star_from: None,
            ..
        }
        | InstKind::MethodCall {
            args,
            kwargs,
            star_from: None,
            ..
        }) = kind
        else {
            return None;
        };
        let argument = match (args.as_slice(), kwargs.as_slice()) {
            ([argument], []) | ([], [(Some(_), argument)]) => *argument,
            _ => return None,
        };
        let identity = matches!(self.callee_of(kind), Callee::Project(keys, _)
            if keys.len() == 1 && self.cx.project.identity_typed(&keys[0]));
        identity.then_some(argument)
    }

    /// The instructions that may remove or replace a value kept in some object's `__dict__`
    /// ([`cache_flow::KeptPoint`]), and their union into [`KeptFacts::removes_kept`]. A
    /// project call's own removals are its callees' (propagation adds them), unless its targets
    /// are not every implementation it can run.
    fn kept_value_points(&mut self) {
        let f = self.f;
        if !f.a1_hazards.is_empty() {
            // Code heki cannot follow (`eval`, `exec`, frame introspection) may run in its
            // callers; its own calls are points of their own below.
            self.summary.kept_mut().removes_kept.set_any();
        }
        let mut points = Vec::new();
        let results = self.callees_by_result();
        for bb in &f.blocks {
            for (index, inst) in bb.insts.iter().enumerate() {
                let at = u32::try_from(index).unwrap_or(u32::MAX);
                let kind = self.kept_removal_at((bb.id, index), &inst.kind, &results);
                // A deletion by name that may also run other code still removes the value kept
                // under the name (`FileSummary::kept_removals`).
                if let (InstKind::AttrDelete { obj, attr }, Some(KeptRemovalKind::Any)) =
                    (&inst.kind, &kind)
                    && !NAMESPACE_ATTRS.contains(&attr.as_str())
                    && self.may_keep_under(*obj, attr)
                {
                    points.push((bb.id, at, KeptRemovalKind::Named(attr.clone())));
                }
                if let Some(kind) = kind {
                    points.push((bb.id, at, kind));
                }
            }
            if let Some(kind) = self.kept_removal_at_end(bb, &results) {
                points.push((
                    bb.id,
                    u32::try_from(bb.insts.len()).unwrap_or(u32::MAX),
                    kind,
                ));
            }
        }
        for (block, index, kind) in points {
            match &kind {
                KeptRemovalKind::Named(name) | KeptRemovalKind::Replaces(name) => {
                    self.summary.kept_mut().removes_kept.add(name);
                }
                KeptRemovalKind::Any => self.summary.kept_mut().removes_kept.set_any(),
                // The consumer is the caller; a generator's removals are its summary's, which
                // propagation joins.
                KeptRemovalKind::Suspends | KeptRemovalKind::Runs(_) => {}
            }
            self.kept_points
                .push(cache_flow::KeptPoint { block, index, kind });
        }
    }

    /// What the instruction `kind` at `(bb, index)` may do to the values kept in an object's
    /// `__dict__`. Every instruction kind has an answer: code of the project it may run that no
    /// event stands for (a special method of an operand's class, attribute access through a
    /// hook or a descriptor heki does not resolve, a class statement, an import) may remove
    /// anything.
    fn kept_removal_at(
        &self,
        at: Position,
        kind: &InstKind,
        results: &FxHashMap<VarId, &Callee>,
    ) -> Option<KeptRemovalKind> {
        let any = Some(KeptRemovalKind::Any);
        if self.specials_run_project_code(&self.f.special_methods(kind)) {
            return any;
        }
        if let Some(call) = call_operands(kind) {
            return self.kept_removal_of_call(at, &call);
        }
        // A value kept under a name no property getter of the project has is none a claim is
        // about.
        let kept_name = |name: &str| self.cx.project.names_property(name);
        let attribute_runs = |obj: VarId, attr: &str, access| {
            invokes::attribute_access_runs_project_code(
                self.cx.project,
                self.cx.kb,
                &self.as_handed(obj, None),
                attr,
                access,
            )
        };
        match kind {
            // A property getter the read runs is a project call of its own: what it removes is
            // its own, unless the read's targets are not every implementation it can run.
            InstKind::AttrLoad { obj, attr, .. } => match self.callees.get(&at) {
                Some(Callee::Project(..)) => {
                    (!self.targets_complete_at(at)).then_some(KeptRemovalKind::Any)
                }
                _ => attribute_runs(*obj, attr, invokes::AttrAccess::Read)
                    .then_some(KeptRemovalKind::Any),
            },
            // Rebinding or deleting an object's namespace or class replaces every value it
            // keeps, or what reading one finds.
            InstKind::AttrDelete { attr, .. } | InstKind::AttrStore { attr, .. }
                if NAMESPACE_ATTRS.contains(&attr.as_str()) =>
            {
                any
            }
            // A store or a deletion through any reference may replace or remove the value the
            // object keeps under the name, unless the object is established as one that keeps
            // none ([`invokes::may_keep_under`]).
            InstKind::AttrDelete { obj, attr } => {
                if attribute_runs(*obj, attr, invokes::AttrAccess::Write) {
                    any
                } else {
                    self.may_keep_under(*obj, attr)
                        .then(|| KeptRemovalKind::Named(attr.clone()))
                }
            }
            InstKind::AttrStore { obj, attr, .. } => {
                if attribute_runs(*obj, attr, invokes::AttrAccess::Write) {
                    any
                } else {
                    self.may_keep_under(*obj, attr)
                        .then(|| KeptRemovalKind::Replaces(attr.clone()))
                }
            }
            InstKind::SubscriptStore {
                obj,
                index,
                key_const,
                ..
            } if self.dict_of.contains_key(obj) => {
                match self.key_of(key_const.as_deref(), *index) {
                    Some(k) => kept_name(&k).then_some(KeptRemovalKind::Replaces(k)),
                    None => any,
                }
            }
            InstKind::SubscriptDelete {
                obj,
                index,
                key_const,
            } if self.dict_of.contains_key(obj) => {
                match self.key_of(key_const.as_deref(), *index) {
                    Some(k) => kept_name(&k).then_some(KeptRemovalKind::Named(k)),
                    None => any,
                }
            }
            // Another coroutine or the generator's consumer runs while the function waits: at
            // an `await`, the implicit awaits of `async for` and `async with` (`__anext__`,
            // `__aenter__`, `__aexit__`), and `yield from`.
            kind if kind.suspends() => any,
            InstKind::YieldFrom { .. } => any,
            InstKind::Yield { .. } => Some(KeptRemovalKind::Suspends),
            // Each step of a loop runs the iteration of what it iterates: at the iterator's
            // creation and at every step.
            InstKind::MakeIter { iterable, .. } => (self.f.var_name(*iterable) != Some(".0"))
                .then(|| self.iteration_removal(*iterable, results))
                .flatten(),
            InstKind::IterNext { iter, .. } => {
                let iterable = match self.defs.get(&self.shape.copy_root(*iter)).map(|i| &i.kind) {
                    Some(InstKind::MakeIter { iterable, .. })
                        if self.f.var_name(*iterable) != Some(".0") =>
                    {
                        *iterable
                    }
                    _ => return None,
                };
                self.iteration_removal(iterable, results)
            }
            // A class statement runs the metaclass, the bases' `__init_subclass__`, and the
            // attributes' `__set_name__`.
            kind if class_body_made(self.cx.ir(), kind).is_some() => any,
            // The first import of a project module runs its body.
            InstKind::Import { .. } => {
                let target = self
                    .f
                    .block(at.0)
                    .insts
                    .get(at.1)
                    .and_then(|i| self.cx.import_target(i.span));
                // Whatever the name is bound to, `from pkg import name` loads `pkg`.
                match target {
                    Some(t) if !self.cx.project.in_project_module(t) => None,
                    _ => any,
                }
            }
            // What these run is a special method of an operand or a call (decided above), or
            // nothing.
            InstKind::Call { .. }
            | InstKind::MethodCall { .. }
            | InstKind::Const { .. }
            | InstKind::AllocBuiltin { .. }
            | InstKind::DictLiteral { .. }
            | InstKind::LoadGlobal { .. }
            | InstKind::LoadDeref { .. }
            | InstKind::LoadCell { .. }
            | InstKind::LoadName { .. }
            | InstKind::StoreGlobal { .. }
            | InstKind::StoreDeref { .. }
            | InstKind::Copy { .. }
            | InstKind::Delete { .. }
            | InstKind::BinOp { .. }
            | InstKind::UnaryOp { .. }
            | InstKind::Compare { .. }
            | InstKind::Convert { .. }
            | InstKind::Format { .. }
            | InstKind::BuildString { .. }
            | InstKind::SubscriptLoad { .. }
            | InstKind::SubscriptStore { .. }
            | InstKind::SubscriptDelete { .. }
            | InstKind::MakeGenExpr { .. }
            | InstKind::MakeClosure { .. }
            | InstKind::Await { .. }
            | InstKind::EnterWith { .. }
            | InstKind::ExitWith { .. }
            | InstKind::CatchException { .. } => None,
        }
    }

    /// What the end of `bb` may do to the values kept in an object's `__dict__`: a branch's
    /// truth test may run its condition's `__bool__` or `__len__`, and a `raise` constructs the
    /// exception and its cause (`raise ... from`) when they are classes.
    fn kept_removal_at_end(
        &self,
        bb: &BasicBlock,
        results: &FxHashMap<VarId, &Callee>,
    ) -> Option<KeptRemovalKind> {
        let runs = match &bb.terminator {
            Terminator::Raise(exc) => {
                let span = bb.term_span;
                let cause = self
                    .cx
                    .ir()
                    .statement_uses_of(self.f.id)
                    .filter(|(_, at)| span.is_some_and(|s| s.start <= at.start && at.end <= s.end))
                    .map(|(v, _)| v);
                exc.iter()
                    .copied()
                    .chain(cause)
                    .any(|v| self.raising_runs_project_code(v, results))
            }
            _ => bb
                .end_special_methods()
                .is_some_and(|s| self.specials_run_project_code(&[s])),
        };
        runs.then_some(KeptRemovalKind::Any)
    }

    /// The classes the function's `raise` statements construct ([`IrFunction::raises`]): Python
    /// calls an exception class a statement raises, or names as the cause (`raise ... from C`),
    /// with no arguments. An instance is raised as it is, and a value heki ties to no class is
    /// not judged, as a call of it is not.
    fn raised_classes(&self) -> Vec<RaisedClass> {
        let mut out = Vec::new();
        for &(block, cause) in &self.f.raises {
            let bb = self.f.block(block);
            // A raise in code no path reaches is recorded before its block becomes unreachable.
            let (&Terminator::Raise(Some(exc)), Some(statement)) = (&bb.terminator, bb.term_span)
            else {
                continue;
            };
            let within = |at: Span| statement.start <= at.start && at.end <= statement.end;
            let classes = std::iter::once(exc).chain(cause);
            out.extend(
                classes
                    .filter(|v| self.class_object_of(*v).is_some())
                    .map(|class| {
                        let def = self
                            .defs
                            .get(&class)
                            .map(|i| i.span)
                            .filter(|at| within(*at));
                        RaisedClass {
                            at: (block, bb.insts.len()),
                            class,
                            span: def.unwrap_or(statement),
                            statement,
                        }
                    }),
            );
        }
        out
    }

    /// Record each of `raised` as a call of the class with no arguments, as `C()` is.
    fn construct_raised(&mut self, raised: Vec<RaisedClass>) {
        for r in raised {
            self.pos = r.at;
            self.raised.insert((r.class, r.statement));
            let held = HeldKeywords::default();
            let call = Call {
                dst: None,
                value: Some(r.class),
                recv: None,
                recv_var: None,
                args: &[],
                kwargs: &[],
                star_from: None,
                args_at: None,
                is_awaited: false,
                recv_is_self: false,
                constructs: self.class_called(r.class),
                per_item: None,
                held: &held,
                span: r.span,
                member: None,
                method: None,
            };
            let callee = self.callable_targets(self.cx.resolve_call(self.val(r.class)), &call);
            self.call(r.at.0, &callee, &call);
        }
    }

    /// The class `v` holds when it is a class object: a class of the project (as a call of it
    /// constructs it, [`Self::class_called`]), a value of a class object type (`cls`, `type[E]`,
    /// not `type[Any]`), or a library name whose call heki types as an instance of that name
    /// (`AssertionError`).
    fn class_object_of(&self, v: VarId) -> Option<String> {
        if let Some(class) = self.class_called(v) {
            return Some(class);
        }
        match self.val(v)?.closed() {
            // A class object a library attribute holds (`pool.BROKEN`, `type[BrokenThreadPool]`).
            Val::Class(class) => (!resolver::of_any_class(class)).then(|| class.clone()),
            Val::Ref(symbol) => {
                (matches!(self.cx.project.symbol(symbol), resolver::Symbol::External)
                    && (self.cx)
                        .call_result(symbol, resolver::CalledThrough::Name, |_, _| None)
                        .is_some_and(|t| t == Ty::inst(symbol)))
                .then(|| symbol.clone())
            }
            _ => None,
        }
    }

    /// Whether raising `v` (or making it the cause) may run code of the project: Python
    /// constructs a class it is handed. An instance runs nothing: one heki infers, a value built
    /// here (`from None`), and what calling a class returns (a class of the project, or an
    /// exception class of the builtins, whose names alone are capitalized there); a class
    /// outside the project is a library call handed nothing (R3); anything else may be a class
    /// of the project.
    fn raising_runs_project_code(&self, v: VarId, results: &FxHashMap<VarId, &Callee>) -> bool {
        let root = self.shape.copy_root(v);
        let builtin_exception = |symbol: &str| {
            symbol
                .strip_prefix("builtins.")
                .is_some_and(|name| name.starts_with(char::is_uppercase))
        };
        let constructed = match self.defs.get(&root).map(|i| &i.kind) {
            Some(InstKind::Call {
                callee_var: Some(class),
                ..
            }) => {
                self.val(*class)
                    .is_some_and(|c| c.class_object(self.cx.project).is_some())
                    || matches!(results.get(&root), Some(Callee::External(s)) if builtin_exception(s))
            }
            _ => false,
        };
        if constructed || self.built(v) != Built::Unknown {
            return false;
        }
        match self.val(v) {
            Some(Val::Inst(_, _) | Val::Union(_)) => false,
            Some(Val::Ref(class) | Val::Class(class))
                if !self.cx.project.is_project_class(class) =>
            {
                self.library_call_runs_project_code(class, None, None, &[], &[], false, false)
            }
            _ => true,
        }
    }

    /// Whether one of the special methods `specials` (an instruction's, or a block end's) may
    /// run code of the project, on the class of its value or of its items, the instruction's
    /// other operands handed to a library's implementation too
    /// ([`invokes::special_methods_run_project_code`]).
    fn specials_run_project_code(&self, specials: &[heki_ir::SpecialMethods]) -> bool {
        let operands: Vec<invokes::Handed<'_>> = specials
            .iter()
            .map(|s| self.as_handed(s.value, None))
            .collect();
        let live: Vec<bool> = operands
            .iter()
            .map(|h| !invokes::inert(self.cx.project, h))
            .collect();
        let lives = live.iter().filter(|l| **l).count();
        specials.iter().enumerate().any(|(own, s)| {
            // An object's `__dict__` holds the names of its attributes, strings: looking a key up
            // in it compares the key with strings, whose comparison runs only the key's own
            // methods (the key's operand).
            let keyed = s.keyed && !self.dict_of.contains_key(&s.value);
            invokes::special_methods_run_project_code(
                self.cx.project,
                self.cx.kb,
                &operands[own],
                lives == usize::from(live[own]),
                &heki_ir::SpecialMethods { keyed, ..*s },
            )
        })
    }

    /// Whether the object `obj` holds may keep a value under `attr` that a property getter of
    /// the project computed ([`invokes::may_keep_under`]), a name such a getter has.
    fn may_keep_under(&self, obj: VarId, attr: &str) -> bool {
        self.cx.project.names_property(attr)
            && invokes::may_keep_under(self.cx.project, &self.as_handed(obj, None), attr)
    }

    /// What the call `call` at `(bb, index)` may do to the values kept in an object's
    /// `__dict__`: a project call whose targets are every implementation it can run removes what
    /// they remove (propagated); a call of a library the catalog covers removes nothing unless
    /// it is handed a value whose type is not established as a library class that is not
    /// callable (a callable, an instance of a project class, a `__dict__`, a value of unknown
    /// type), or it runs code (`eval`, `exec`, an import); a method of a `__dict__` removes what
    /// it takes out of it; any other call may remove anything.
    fn kept_removal_of_call(
        &self,
        at: Position,
        call: &CallOperands<'_>,
    ) -> Option<KeptRemovalKind> {
        let any = Some(KeptRemovalKind::Any);
        let (args, kwargs) = (call.args, call.kwargs);
        let recv = call.method.map(|(r, _)| r);
        if let Some((r, method)) = call.method
            && self.dict_of.contains_key(&r)
        {
            return match method {
                "get" | "keys" | "values" | "items" | "copy" | "__contains__" | "__getitem__"
                | "__len__" | "__iter__" | "setdefault" => None,
                "pop" | "__delitem__" => match args.first().and_then(|a| self.resolved_str(*a)) {
                    Some(k) => Some(KeptRemovalKind::Named(k)),
                    None => any,
                },
                _ => any,
            };
        }
        if args
            .iter()
            .chain(kwargs.iter().map(|(_, v)| v))
            .any(|v| self.dict_of.contains_key(v))
        {
            return any;
        }
        let span = self.f.block(at.0).insts.get(at.1).map(|i| i.span);
        match self.callees.get(&at)? {
            Callee::Project(..) => (!self.targets_complete_at(at)).then_some(KeptRemovalKind::Any),
            Callee::External(symbol) => {
                // In `obj.get(x)` the receiver of a getter's `__call__` is the
                // getter held by the member. A hook or another binding may replace it.
                let member = call.method.and_then(|(r, name)| {
                    Getter::class_called(symbol)?;
                    self.established_member_getter(r, name)
                });
                let value = member.as_ref().and_then(Ty::val);
                let recv = if let Some(Ty::Getter(getter)) = &member {
                    Some(invokes::Handed {
                        val: value.as_ref(),
                        getter: Some(getter),
                        ..invokes::Handed::default()
                    })
                } else {
                    recv.or(call.callee_var.filter(|_| symbol.ends_with(".__call__")))
                        .map(|r| self.as_handed(r, None))
                };
                self.library_call_runs_project_code(
                    symbol, span, recv, args, kwargs, call.star, false,
                )
                .then_some(KeptRemovalKind::Any)
            }
            Callee::TooMany(_) | Callee::Unresolved => any,
        }
    }

    /// [`invokes::runs_project_code`] of the library call of `symbol` at `span` with these
    /// operands (`iterated`: the iterator it returned is iterated).
    #[allow(clippy::too_many_arguments)]
    fn library_call_runs_project_code(
        &self,
        symbol: &str,
        span: Option<Span>,
        recv: Option<invokes::Handed<'_>>,
        args: &[VarId],
        kwargs: &[(Option<String>, VarId)],
        star: bool,
        iterated: bool,
    ) -> bool {
        let positional: Vec<invokes::Handed<'_>> = args
            .iter()
            .enumerate()
            .map(|(i, v)| self.as_handed(*v, span.map(|s| (s, u8::try_from(i).ok()))))
            .collect();
        let keywords: Vec<(Option<&str>, invokes::Handed<'_>)> = kwargs
            .iter()
            .map(|(k, v)| (k.as_deref(), self.as_handed(*v, span.map(|s| (s, None)))))
            .collect();
        invokes::runs_project_code(
            self.cx.project,
            self.cx.kb,
            symbol,
            recv.as_ref(),
            &positional,
            &keywords,
            star,
            iterated,
        )
    }

    /// What iterating `iterable` may remove: a generator a project call returns runs its body
    /// here, which removes what the generator's summary says (`Runs`, at the call's span); a
    /// builtin container, string, or range runs its builtin iteration
    /// ([`invokes::iterates_builtin`]); the iterator a library call returned runs, while it is
    /// iterated, what its catalog entry says it runs then (`lazy`); anything else, the value
    /// another project call returns included (its class's iteration has no site), may run
    /// anything.
    fn iteration_removal(
        &self,
        iterable: VarId,
        results: &FxHashMap<VarId, &Callee>,
    ) -> Option<KeptRemovalKind> {
        let root = self.shape.copy_root(iterable);
        let any = Some(KeptRemovalKind::Any);
        match results.get(&root) {
            Some(Callee::Project(keys, _))
                if keys.iter().all(|k| {
                    self.cx
                        .project
                        .function_decl(k)
                        .is_some_and(|d| d.is_generator)
                }) =>
            {
                return self.defs.get(&root).map(|i| KeptRemovalKind::Runs(i.span));
            }
            Some(Callee::External(symbol)) => {
                let lazy = self.cx.kb.invoked(symbol).is_some_and(|e| e.lazy);
                let call = self.defs.get(&root).and_then(|i| call_operands(&i.kind));
                if let (true, Some(call)) = (lazy, call) {
                    let recv = call.method.map(|(r, _)| self.as_handed(r, None));
                    let runs = self.library_call_runs_project_code(
                        symbol,
                        None,
                        recv,
                        call.args,
                        call.kwargs,
                        call.star,
                        true,
                    );
                    return runs.then_some(KeptRemovalKind::Any);
                }
            }
            _ => {}
        }
        if invokes::iterates_builtin(self.cx.project, self.cx.kb, &self.as_handed(iterable, None)) {
            None
        } else {
            any
        }
    }

    /// The builtin function or method the call at `(bb, i)` calls, as the catalog names it.
    fn builtin_result_at(&self, (bb, i): Position) -> Option<String> {
        match self.callees.get(&(bb, i)) {
            Some(Callee::External(symbol)) => Some(symbol.clone()),
            _ => None,
        }
    }

    /// [`invokes::reads_own_namespace`] of `obj`.
    fn reads_own_namespace(&self, obj: VarId) -> bool {
        invokes::reads_own_namespace(self.cx.project, self.cx.kb, self.types.get(&obj))
    }

    /// What the function establishes of the class of the value `v` holds ([`Built`]).
    fn built(&self, v: VarId) -> Built {
        let established = self.established.get_or_init(|| self.established_values());
        established
            .get(v.0 as usize)
            .copied()
            .unwrap_or(Built::Unknown)
    }

    /// Per variable, [`Built`] of the values it may hold: a least fixpoint over the instructions
    /// that make a value from their operands and over phis (a loop's counter), each variable
    /// visited once and again each time an operand's fact grows (at most twice each). A
    /// variable no instruction or phi defines is a parameter or a name bound elsewhere. An
    /// operand whose inferred class runs `object`'s or a builtin type's own special methods for
    /// the instruction ([`invokes::interpreter_own`]) counts whatever the function built.
    fn established_values(&self) -> Vec<Built> {
        let f = self.f;
        let n = f.var_names.len();
        let project = self.cx.project;
        // The operands of `kind` whose inferred classes do not decide its result's class.
        let undecided = |kind: &InstKind, scalar: bool| -> Vec<VarId> {
            f.special_methods(kind)
                .into_iter()
                .filter(|s| {
                    !invokes::interpreter_own(project, self.types.get(&s.value), s.methods, scalar)
                })
                .map(|s| s.value)
                .collect()
        };
        let mut operands: Vec<Vec<usize>> = vec![Vec::new(); n];
        let mut readers: Vec<Vec<usize>> = vec![Vec::new(); n];
        let mut rules: Vec<BuiltRule> = vec![BuiltRule::Is(Built::Unknown); n];
        let mut set = |dst: VarId, rule: BuiltRule, srcs: &mut dyn Iterator<Item = VarId>| {
            let d = dst.0 as usize;
            rules[d] = rule;
            for src in srcs.map(|s| s.0 as usize) {
                operands[d].push(src);
                readers[src].push(d);
            }
        };
        for bb in &f.blocks {
            for phi in &bb.phis {
                set(
                    phi.dst,
                    BuiltRule::Joined,
                    &mut phi.incoming.iter().map(|(_, v)| *v),
                );
            }
            for (i, inst) in bb.insts.iter().enumerate() {
                let Some(dst) = inst.kind.dst() else { continue };
                let none = &mut std::iter::empty();
                match &inst.kind {
                    InstKind::Const { .. }
                    | InstKind::BuildString { .. }
                    | InstKind::UnaryOp {
                        op: UnaryOpKind::Not,
                        ..
                    }
                    | InstKind::Compare {
                        op:
                            CompareOpKind::Is
                            | CompareOpKind::IsNot
                            | CompareOpKind::In
                            | CompareOpKind::NotIn,
                        ..
                    } => set(dst, BuiltRule::Is(Built::Atomic), none),
                    // A list, set, or dict display may be changed after it is made.
                    InstKind::AllocBuiltin {
                        kind: BuiltinKind::Tuple,
                        elems,
                        ..
                    } => set(dst, BuiltRule::Tuple, &mut elems.iter().copied()),
                    InstKind::AllocBuiltin { .. } | InstKind::DictLiteral { .. } => {
                        set(dst, BuiltRule::Is(Built::Exact), none);
                    }
                    // An instance's own namespace (`obj.__dict__`, `vars(obj)`), read without
                    // running code, is a builtin dict.
                    kind @ (InstKind::AttrLoad { .. } | InstKind::Call { .. })
                        if self
                            .namespace_load(kind)
                            .is_some_and(|(_, obj)| self.reads_own_namespace(obj)) =>
                    {
                        set(dst, BuiltRule::Is(Built::Exact), none);
                    }
                    InstKind::Copy { src, .. } => {
                        set(dst, BuiltRule::Joined, &mut std::iter::once(*src));
                    }
                    kind @ InstKind::BinOp { .. } => {
                        set(
                            dst,
                            BuiltRule::Joined,
                            &mut undecided(kind, true).into_iter(),
                        );
                    }
                    kind @ InstKind::UnaryOp { .. } => {
                        set(
                            dst,
                            BuiltRule::OfAtomic,
                            &mut undecided(kind, true).into_iter(),
                        );
                    }
                    // `==` and `!=` of builtin values give a `bool`; an ordering of two
                    // sequences gives what comparing their first differing items gives.
                    kind @ InstKind::Compare {
                        op: CompareOpKind::Eq | CompareOpKind::NotEq,
                        ..
                    } => set(
                        dst,
                        BuiltRule::OfExact,
                        &mut undecided(kind, false).into_iter(),
                    ),
                    kind @ InstKind::Compare { .. } => {
                        set(
                            dst,
                            BuiltRule::OfAtomic,
                            &mut undecided(kind, true).into_iter(),
                        );
                    }
                    // A conversion gives what the value's `__str__`, `__repr__`, or `__format__`
                    // returns, a subclass's instance too.
                    kind @ (InstKind::Format { .. } | InstKind::Convert { .. }) => {
                        set(
                            dst,
                            BuiltRule::OfExact,
                            &mut undecided(kind, false).into_iter(),
                        );
                    }
                    InstKind::Call { args, .. } | InstKind::MethodCall { args, .. } => {
                        let symbol = self.builtin_result_at((bb.id, i));
                        let listed =
                            |list: &[&str]| symbol.as_deref().is_some_and(|s| list.contains(&s));
                        if listed(invokes::BUILT_SCALARS) {
                            set(dst, BuiltRule::Is(Built::Atomic), none);
                        } else if listed(invokes::BUILT_CONTAINERS) {
                            set(dst, BuiltRule::Is(Built::Exact), none);
                        } else if listed(invokes::CONVERSIONS) {
                            let converted = args.first().copied().filter(|a| {
                                !invokes::interpreter_own(
                                    project,
                                    self.types.get(a),
                                    &["__str__", "__repr__", "__format__"],
                                    false,
                                )
                            });
                            set(dst, BuiltRule::OfExact, &mut converted.into_iter());
                        }
                    }
                    _ => {}
                }
            }
        }
        let max_visits = 2 * operands.iter().map(Vec::len).max().unwrap_or(0) + 1;
        let read = |v: usize, out: &mut Vec<usize>| out.extend(&readers[v]);
        let budget = Budget::unmetered("heki_effect::summary::Extractor::established_values");
        let facts = heki_ir::walk::fixpoint(
            &budget,
            heki_ir::walk::Sparse {
                nodes: n,
                readers: &read,
                max_visits: u32::try_from(max_visits).unwrap_or(u32::MAX),
            },
            |v, facts: &heki_ir::walk::Facts<(bool, bool)>| {
                let least = operands[v]
                    .iter()
                    .map(|o| Built::of_fact(facts.get(*o)))
                    .max()
                    .unwrap_or(Built::Atomic);
                rules[v].apply(least).fact()
            },
        );
        facts
            .map(|facts| {
                facts
                    .into_vec()
                    .iter()
                    .map(|f| Built::of_fact(f.as_ref()))
                    .collect()
            })
            .open_means(vec![Built::Unknown; n])
    }

    /// `v` as a library call is handed it ([`invokes::Handed`]); `at`: the call's position and
    /// the argument's (`None` for a keyword), where a callable it is handed has its own site.
    fn as_handed(&self, v: VarId, at: Option<(Span, Option<u8>)>) -> invokes::Handed<'_> {
        let root = self.shape.copy_root(v);
        let def = self.defs.get(&root).map(|i| &i.kind);
        let built = self.built(root);
        // A list, dict, or set display used anywhere else may be changed before the call; a
        // starred element and a `**` unpacking add items of other values.
        let used_here_only = v == root && self.uses.get(&root).is_some_and(|u| u.len() == 1);
        let parts: Option<Vec<VarId>> = match def {
            Some(InstKind::AllocBuiltin { kind, elems, .. })
                if (*kind == BuiltinKind::Tuple || used_here_only)
                    && !elems.iter().any(|e| self.f.is_unpacked(*e)) =>
            {
                Some(elems.clone())
            }
            Some(kind @ InstKind::DictLiteral { entries, .. })
                if used_here_only
                    && !entries
                        .iter()
                        .any(|e| matches!(e, DictEntry::Unpack { .. })) =>
            {
                Some(kind.operands())
            }
            // The items (if any) of a value whose items are established are builtin values.
            _ if built == Built::Atomic => Some(Vec::new()),
            _ => None,
        };
        let elems = parts.map(|parts| {
            parts
                .iter()
                .map(|e| {
                    let built = self.built(*e);
                    invokes::Handed {
                        val: self.val(*e),
                        built: built != Built::Unknown,
                        elems: (built == Built::Atomic).then(Vec::new),
                        ..invokes::Handed::default()
                    }
                })
                .collect()
        });
        let followed_callables = self.followed_callables.get_or_init(|| {
            self.sites
                .iter()
                .filter(|site| !site.project_callees().is_empty())
                .filter_map(|site| Some((site.span, site.handed_callable?.position?)))
                .collect()
        });
        let followed = at.is_some_and(|(span, position)| {
            position.is_some_and(|i| followed_callables.contains(&(span, i)))
        });
        invokes::Handed {
            val: self.val(v),
            getter: match self.inferred.ty(v) {
                Some(Ty::Getter(getter)) => Some(getter),
                _ => None,
            },
            built: built != Built::Unknown,
            elems,
            followed,
        }
    }

    /// The [`CellAlias`] of each closure cell the function binds, when its bindings have one.
    fn own_cell_aliases(&mut self) -> Vec<(CellKey, CellAlias)> {
        let mut out = Vec::new();
        for (name, vars) in crate::infer::cell_bindings(self.f) {
            let mut held = vars.iter().map(|&v| {
                if let Def::Inst(b, i) = self.shape.def(v) {
                    self.pos = (b, i as usize);
                }
                self.held_container(v).map(|(held, _)| held)
            });
            let first = held.next().flatten();
            let held = first.and_then(|first| held.try_fold(first, |f, u| f.joined(&u?)));
            let held = held.map(|h| HeldContainer {
                // A parameter of this function is none of the nested scope's.
                entry: h.entry.map(|key| match key {
                    (None, EntryKey::Param(_)) => (None, EntryKey::Unknown),
                    key => key,
                }),
                ..h
            });
            let attr = joined_obj_attr(vars.iter().map(|v| self.obj_attr_alias.get(v)));
            let attr = attr.map(|a| ObjAttr {
                obj_params: 0,
                fresh: false,
                holder: None,
                ..a
            });
            let item = joined_item(vars.iter().map(|v| self.item_alias.get(v)));
            let item = item.map(|i| ItemOf {
                // A parameter of this function is none of the nested scope's.
                key: match i.key {
                    (None, EntryKey::Param(_)) => (None, EntryKey::Unknown),
                    key => key,
                },
                obj_params: 0,
                fresh: false,
                holder: None,
                items: i.items.map(|a| {
                    Box::new(ObjAttr {
                        obj_params: 0,
                        fresh: false,
                        holder: None,
                        ..*a
                    })
                }),
                ..i
            });
            let dict = joined_owner(vars.iter().map(|v| self.dict_of.get(v)));
            let dict = dict.map(|o| Owner {
                is_self: false,
                param: None,
                may_params: 0,
                fresh: false,
                var: None,
                ..o
            });
            if attr.is_some() || item.is_some() || dict.is_some() || held.is_some() {
                let alias = CellAlias {
                    attr,
                    item,
                    dict,
                    held,
                };
                out.push(((self.f.id, name.to_owned()), alias));
            }
        }
        out
    }

    /// The site at `span` of what calling `var`, loaded in block `bb`, calls: a project class it
    /// constructs, or the project functions it calls (a bound method's included, with its
    /// receiver's origin bound to `self`). An instance of a class defining `__call__` is no
    /// function or class handed on.
    fn reference_site(&self, var: VarId, bb: BlockId, span: Span) -> Option<CallSite> {
        // An open value is a reference to the object it may hold ([`Val::closed`]).
        let held = self.val(var).map(Val::closed);
        let constructs = held.and_then(|v| v.class_object(self.cx.project));
        let constructs = constructs.map(str::to_owned);
        let (callee, recv) = self.callable_callee(var);
        if constructs.is_none() && recv.is_none() && !matches!(held, Some(Val::Ref(_))) {
            return None;
        }
        // A bound method binds its receiver to the method's `self`, as calling it does: the
        // ownership exemptions (a class's own initialization) read where that object comes from.
        let receiver = recv.map(|r| self.receiver(r, bb).0);
        let binds_self = |key: &FuncKey| {
            let decl = self.cx.project.function_decl(key);
            decl.is_some_and(|d| !d.is_staticmethod && !d.is_classmethod)
        };
        let callees: Vec<BoundCallee> = match callee {
            Callee::Project(keys, binds) => keys
                .into_iter()
                .map(|callee| BoundCallee {
                    params: receiver
                        .iter()
                        .filter(|_| binds && binds_self(&callee))
                        .cloned()
                        .collect(),
                    callee,
                })
                .collect(),
            _ => Vec::new(),
        };
        if constructs.is_none() && callees.is_empty() {
            let (recv, name) = self.bound_method(var)?;
            return self.declared_site(recv, &[&name], span, Declared::HandedOn);
        }
        let attr = match self.defs.get(&var).map(|d| &d.kind) {
            Some(InstKind::AttrLoad { attr, .. }) => Some(attr.as_str()),
            _ => None,
        };
        let member = match self.defs.get(&var).map(|d| &d.kind) {
            Some(InstKind::AttrLoad { obj, attr, .. }) => {
                let target = constructs
                    .clone()
                    .or_else(|| (callees.len() == 1).then(|| callees[0].callee.fqn()));
                target.and_then(|t| self.member_of_module(*obj, attr, &t))
            }
            _ => None,
        };
        // `allowed-protocols` allows a reference by the protocol the receiver is typed with; a
        // reference keeps no declaration of it ([`Dispatch::declared`]).
        let protocol = self.receiver_protocol(recv, attr, &callees);
        let dispatch = protocol.map(|(protocol, _)| {
            Box::new(Dispatch {
                protocol: Some(protocol),
                ..Dispatch::default()
            })
        });
        Some(CallSite {
            module_member: member,
            dispatch,
            ..self.handed_site(span, self.f.block_loop_depth(bb), callees, constructs)
        })
    }

    /// The bases of the class statements in the function ([`Contracts::reference_bases`]), each
    /// as a reference site of the project class it is (`Base`, `core.Base`, `Base[int]`), or of
    /// the class outside the project a contract names ([`Self::named_outside_class`]). A base
    /// is the value the statement passes ([`heki_ir::ModuleIr::class_base_values`]), typed in
    /// the statement's block as any value is, so a name it reads is what the statement's scope
    /// binds (a parameter, a local, a closure cell, a class-body name), whatever the module
    /// imports under that name. A site is at the base when the statement loads it, else at the
    /// statement (a name an import or the module body binds is read without a load of its own).
    fn base_sites(&mut self) -> Vec<CallSite> {
        let (cx, shape) = (self.cx, self.shape);
        let bases = cx
            .ir()
            .class_base_values(shape)
            .map(|b| (b.block, b.statement.span, b.value));
        let mut out = Vec::new();
        for (bb, statement, base) in bases {
            self.pos = (bb, 0);
            let class = |v: VarId| (self.class_called(v)).or_else(|| self.named_outside_class(v));
            let named = class(base).or_else(|| match &self.defs.get(&base)?.kind {
                InstKind::SubscriptLoad { obj, .. } => class(*obj),
                _ => None,
            });
            let Some(named) = named else {
                continue;
            };
            let span = self
                .defs
                .get(&base)
                .map(|def| def.span)
                .filter(|at| statement.start <= at.start && at.end <= statement.end)
                .unwrap_or(statement);
            let loop_depth = self.loops_around(bb).iter().map(|l| l.depth).max();
            out.push(CallSite {
                is_base: true,
                ..self.handed_site(span, loop_depth.unwrap_or(0), Vec::new(), Some(named))
            });
        }
        out
    }

    /// The class outside the project `v` names (`unittest.TestCase`), when a contract names it
    /// ([`Contracts::external_call`]).
    fn named_outside_class(&self, v: VarId) -> Option<String> {
        let Some(Val::Ref(class)) = self.val(v) else {
            return None;
        };
        // A name under a project module no definition holds is no class outside the project.
        (!self.cx.project.in_project_module(class)
            && self
                .contracts
                .is_some_and(|c| Contracts::external_call(c, class)))
        .then(|| class.clone())
    }

    /// The site of a value handed on at `span`, inside `loop_depth` loops, calling `callees` or
    /// constructing `constructs` when it is called.
    fn handed_site(
        &self,
        span: Span,
        loop_depth: u16,
        callees: Vec<BoundCallee>,
        constructs: Option<String>,
    ) -> CallSite {
        CallSite {
            cleanup: self.in_cleanup(self.pos.0, span),
            ..CallSite::project(self.key.clone(), span, loop_depth, callees, constructs)
        }
    }

    /// Whether the summary keeps the calls (`read` false) or the reads (`read` true) of `symbol`
    /// without a contract naming it: the catalog tags it as a read of the environment of that
    /// form, and [`OptInFacts::environment`] keeps those (`heki recommend`).
    fn keeps_environment(&self, symbol: &str, read: bool) -> bool {
        self.opt_in.environment
            && (self.cx.kb.lookup(symbol))
                .and_then(EcosystemEntry::environment_access)
                .is_some_and(|access| (access == EnvironmentAccess::Read) == read)
    }

    /// Record `inst` when it reads an attribute of a module outside the project that a contract
    /// names (`sys.platform`, or `platform` bound by `from sys import platform`). The value
    /// read must be that object by name, an open one ([`Val::closed`]) the object it may hold, as
    /// a call through it is the call of that object: a value of unknown origin reads nothing, nor
    /// does a closure cell (`LoadDeref`), whose value is not typed. A name loaded only to be called
    /// there (`getframe(1)` of an imported function) is the call's, as `sys._getframe(1)` is,
    /// unless a library object's `__getattr__` serves the name (`@pytest.mark.skip(...)`): the
    /// read runs the hook, which makes the object the call calls.
    fn external_read(&mut self, inst: &InstKind, span: Span) {
        let read = match inst {
            InstKind::AttrLoad { dst, .. }
            | InstKind::LoadGlobal { dst, .. }
            | InstKind::LoadName { dst, .. }
            | InstKind::Import { dst, .. } => match self.types.get(dst).map(Val::closed) {
                Some(Val::Ref(fqn))
                    if matches!(inst, InstKind::Import { .. }) || !self.only_called(*dst) =>
                {
                    Cow::Borrowed(fqn.as_str())
                }
                _ => return,
            },
            // `pytest.mark.skip(...)`, also with `*args`, looks the name up on the object as it
            // calls it, with no load of its own.
            InstKind::MethodCall { recv, method, .. } => {
                match self.types.get(recv).map(Val::closed) {
                    Some(Val::Ref(object)) if self.cx.kb.getattr_object_serves(object, method) => {
                        Cow::Owned(format!("{object}.{method}"))
                    }
                    _ => return,
                }
            }
            _ => return,
        };
        if (self.contracts.is_some_and(|c| c.external_read(&read))
            || self.keeps_environment(&read, true))
            && matches!(self.cx.project.symbol(&read), resolver::Symbol::External)
        {
            let read = ExternalAccess::new(AccessKind::Read, read.into_owned(), span);
            self.external.push(read);
        }
    }

    /// Record `inst` when it imports a name of a project module's namespace that a contract
    /// names (`from pkg.api import LIMIT`), or loads a name such an import binds in this module
    /// (`LIMIT` in a function), not to call it there. The name is judged at its definition, the
    /// module binding it that the import's re-exports lead to, as `call-owners` judges an
    /// imported name. A name the module binds again after importing it may hold another object.
    fn imported_namespace_read(&mut self, inst: &InstKind, span: Span) {
        let imported = match inst {
            InstKind::Import { .. } => self.cx.import_target(span),
            _ => self
                .global_load(inst)
                .filter(|(dst, _)| !self.only_called(*dst))
                .and_then(|(_, name)| self.cx.module.fixed_import(name).map(String::as_str)),
        };
        if let Some((module, name)) = imported.and_then(|i| self.imported_definition(i)) {
            self.namespace_access(&module, &name, AccessKind::NamespaceRead(None), span);
        }
    }

    /// The project module and the name of its namespace an import of `imported` binds, at its
    /// definition: the module binding it that the import's re-exports lead to.
    fn imported_definition(&self, imported: &str) -> Option<(String, String)> {
        let definition = self.cx.project.canonical(imported);
        let (module, name) = definition.rsplit_once('.')?;
        self.cx.project.module(module)?;
        Some((module.to_owned(), name.to_owned()))
    }

    /// The project module whose name `name`, loaded as a global in a function, is, and the name
    /// at its definition: a name only an import binds is the defining module's
    /// ([`Self::imported_definition`]), one the module binds itself its own. Only when a contract
    /// names a name of a module's namespace.
    fn global_definition(&self, name: &str) -> Option<(String, String)> {
        if !self.contracts.is_some_and(|c| c.names_namespaces()) {
            return None;
        }
        let module = self.cx.module;
        match module.fixed_import(name) {
            Some(imported) => self.imported_definition(imported),
            None => (module.binds(name)).then(|| (module.module_name.clone(), name.to_owned())),
        }
    }

    /// Record `inst` when it loads a global its own module binds, other than by an import
    /// (`REGISTRY` in a function or lambda of the module assigning it), not to call it there,
    /// and an effect boundary's read entry names it. A name only its import binds is read at its
    /// definition ([`Self::imported_namespace_read`]); an import the module rebinds is its own.
    fn own_global_read(&mut self, inst: &InstKind, span: Span) {
        let Some((dst, name)) = self.global_load(inst) else {
            return;
        };
        let module = self.cx.module;
        if self.only_called(dst) || module.fixed_import(name).is_some() || !module.binds(name) {
            return;
        }
        if (self.contracts).is_some_and(|c| c.names_own_global(&module.module_name, name)) {
            let named = format!("{}:{name}", module.module_name);
            let read = ExternalAccess::new(AccessKind::OwnGlobalRead, named, span);
            self.external.push(read);
        }
    }

    /// Record `inst` when its value is a project module it reaches without importing it
    /// ([`AccessKind::ModuleRead`]): an attribute (`pkg._impl`, `pkg.helpers.impl` holding
    /// it), a subscript, or a call giving the module (`getattr(pkg, "_impl")`), and an import
    /// of a name holding another module than the one it names (`from pkg.helpers import
    /// impl`). `sys.modules["m"]` reaches any module heki can name. A call importing a module
    /// by name is an import ([`Self::import_by_name`]), and a load of a name or a copy reaches
    /// nothing: the import or the read binding it does.
    fn module_read(&mut self, inst: &InstKind, span: Span) {
        let held = |v: VarId| self.val(v).map(Val::closed);
        let Some(Val::Ref(module)) = inst.dst().and_then(held) else {
            return;
        };
        let project = self.cx.project;
        let of_project = || matches!(project.symbol(module), resolver::Symbol::Module);
        let reached = match inst {
            InstKind::SubscriptLoad { obj, .. } if matches!(held(*obj), Some(Val::Ref(h)) if h == "sys.modules") => {
                true
            }
            InstKind::Import { .. } => {
                self.cx
                    .import_target(span)
                    .is_some_and(|named| named != module)
                    && of_project()
            }
            InstKind::AttrLoad { .. } | InstKind::SubscriptLoad { .. } => of_project(),
            // A call that recorded an import site of its own (`Self::import_by_name`) is that
            // import, which its report already counts.
            InstKind::Call { .. } | InstKind::MethodCall { .. } => {
                !self.imports.last().is_some_and(|site| site.span == span) && of_project()
            }
            _ => false,
        };
        if reached {
            let timing = AccessKind::ModuleRead(self.timing_at(span));
            let read = ExternalAccess::new(timing, module.clone(), span);
            self.external.push(read);
        }
    }

    /// Record the access `kind` of `name` of the project module `module`'s namespace when a
    /// contract names it ([`AccessKind::NamespaceRead`], [`AccessKind::NamespaceWrite`]).
    fn namespace_access(&mut self, module: &str, name: &str, kind: AccessKind, span: Span) {
        if self
            .contracts
            .is_some_and(|c| c.names_namespace(module, name))
        {
            let named = format!("{module}:{name}");
            self.external.push(ExternalAccess::new(kind, named, span));
        }
    }

    /// The project module (`Some(true)`) or the module or class outside the project
    /// (`Some(false)`) `var` holds by name (`pkg.api`, `sys`, `pathlib.Path`), whose names an
    /// access through it reads or writes. An open value is read as the object it may hold
    /// ([`Val::closed`]): the contracts judging the access claim nothing exact.
    fn named_holder(&self, var: VarId) -> Option<(&str, bool)> {
        let c = self.contracts?;
        let Some(Val::Ref(fqn)) = self.val(var).map(Val::closed) else {
            return None;
        };
        if !c.names_namespaces() && !c.writes_external() {
            return None;
        }
        match self.cx.project.symbol(fqn) {
            resolver::Symbol::Module => Some((fqn, true)),
            resolver::Symbol::External => Some((fqn, false)),
            _ => None,
        }
    }

    /// The module or class outside the project `var` holds by name, whose entries a change of
    /// the container it is changes ([`Self::named_holder`]).
    fn outside_holder(&self, var: VarId) -> Option<&str> {
        self.named_holder(var)
            .and_then(|(holder, project)| (!project).then_some(holder))
    }

    /// Record a write of `kind` of the name `attr` on `var`'s object: of the class attribute
    /// when it is a project class by name (`Client.send = f`, as a patch of it records), or of
    /// the name when it is a project module or a module or class outside the project and a
    /// contract names the name. A module's own body binding its names defines them: it writes
    /// through no module object.
    fn named_write(&mut self, var: VarId, attr: &str, kind: WriteKind, span: Span) {
        if let Some(class) = self.named_class(var) {
            let key = (None, EntryKey::Written);
            let written = self.class_written(Some(var));
            return self.typed_site(class, attr, key, kind, span, written);
        }
        match self.named_holder(var) {
            Some((module, true)) => {
                let module = module.to_owned();
                self.namespace_access(&module, attr, AccessKind::NamespaceWrite(Some(kind)), span);
            }
            Some((holder, false)) => {
                let fqn = format!("{holder}.{attr}");
                self.external_write(fqn, None, kind, span);
            }
            None => {}
        }
    }

    /// The project class `var` holds as a class object, by name (`Client`, `pkg.api.Client`, a
    /// copy of either) or as one that is it or a subclass (`cls` of a class method, a parameter
    /// typed `type[Client]`, `type(obj)`, `obj.__class__`): a write of an attribute through it
    /// writes the class attribute.
    fn named_class(&self, var: VarId) -> Option<String> {
        let project = self.cx.project;
        let class = match self.val(var)?.tied() {
            Val::Ref(fqn) => {
                matches!(project.symbol(fqn), resolver::Symbol::Class(_)).then_some(fqn)
            }
            Val::Class(class) => project.is_project_class(class).then_some(class),
            _ => None,
        };
        class.map(|c| project.canonical(c))
    }

    /// How a write through the class object `var` holds ([`Self::named_class`]) is written: an
    /// object of the parameters it may be (a class method's `cls`), never a new one.
    fn class_written(&self, var: Option<VarId>) -> Written {
        let params = var.and_then(|v| self.may_params.get(&v)).copied();
        Written {
            params: params.unwrap_or(0),
            ..Written::default()
        }
    }

    /// Record a write of `kind` of `fqn`, a name outside the project (of the entry `key` under
    /// it), when a contract names it.
    fn external_write(&mut self, fqn: String, key: Option<String>, kind: WriteKind, span: Span) {
        if self.contracts.is_some_and(|c| c.external_write(&fqn)) {
            self.external.push(ExternalAccess {
                key,
                ..ExternalAccess::new(AccessKind::Write(kind), fqn, span)
            });
        }
    }

    /// Whether every use of `var` calls it, passing it nowhere.
    fn only_called(&self, var: VarId) -> bool {
        let readers = self.shape.readers(var);
        !readers.is_empty()
            && readers.iter().all(|u| {
                let Use::Inst(bb, i) = *u else {
                    return false;
                };
                matches!(
                    &self.f.block(bb).insts[i as usize].kind,
                    InstKind::Call { callee_var: Some(callee), args, kwargs, .. }
                        if *callee == var
                            && !args.contains(&var)
                            && kwargs.iter().all(|(_, k)| *k != var)
                )
            })
    }

    /// Record the imports that probe whether their module is installed
    /// ([`environment::import_probes`]): the module a plain import names (`black.mode`), or
    /// what a `from` import binds (`yaml.CSafeLoader`, a relative one resolved).
    fn import_probes(&mut self) {
        for (span, module, name) in environment::import_probes(self.shape) {
            let written = match module {
                Some(m) => format!("{m}.{name}"),
                None => name.to_owned(),
            };
            // `import a.b` binds `a`, but probes `a.b`.
            let name = match module {
                None if name.contains('.') => written,
                _ => self.cx.import_target(span).map_or(written, str::to_owned),
            };
            (self.external).push(ExternalAccess::new(AccessKind::ImportProbe, name, span));
        }
    }

    /// `IterationFacts::result_iterations`: what runs between the steps of each iteration (by
    /// position, `iterated`, per project call) of the object a project call returns (a
    /// generator, or one a plain function hands on).
    fn result_iterations(&mut self, iterated: &[Vec<(Span, u16, Position)>]) {
        if iterated.iter().all(Vec::is_empty) {
            return;
        }
        let site_spans: FxHashSet<Span> = self.sites.iter().map(|s| s.span).collect();
        let objects = CallObjects::new(self);
        // The calls whose results each iteration steps, by its position: one fact per iteration.
        let mut stepping: BTreeMap<Position, Vec<(Span, &ProjectCall)>> = BTreeMap::new();
        for (call, uses) in self.project_calls.iter().zip(iterated) {
            for &(_, _, at) in uses {
                let span = self.sites[call.site].span;
                stepping.entry(at).or_default().push((span, call));
            }
        }
        let mut found = Vec::new();
        for ((block, index), calls) in stepping {
            let inst = &self.f.block(block).insts[index];
            if let Some(between) =
                BetweenSteps::of(self.f, inst, &site_spans, self.summary.is_generator)
            {
                found.push(objects.iteration(between, &calls));
            }
        }
        self.summary
            .iteration_facts_mut()
            .result_iterations
            .extend(found);
    }

    /// Where the function iterates its parameters and the objects its project calls return
    /// (`consumption::IterFlow`): the parameter facts (`consumes_params`,
    /// `unconditional_forwards`, `iterates_params`), and one more site of a call's callees
    /// wherever the object it returns is iterated, returned by this (plain) function, or passed
    /// to a project call (`SiteRole`). Any other use (stored, passed to an external or
    /// unresolved call, yielded, stepped with `next()`) runs nothing here; a result that outlives
    /// one of its uses is `CallSite::result_held`.
    fn iterations(&mut self) {
        let f = self.f;
        if f.params.is_empty() && self.project_calls.is_empty() {
            return;
        }
        let callees = std::mem::take(&mut self.callees);
        // A call of one of several callables records no one callee, but its project targets
        // are project calls whose result is the call's.
        let one_of_calls: FxHashSet<Position> = (self.project_calls.iter())
            .map(|c| c.at)
            .filter(|at| self.alternative_calls.contains(at))
            .collect();
        let flow = IterFlow::with_callees(
            self.shape,
            self.cx,
            &self.types,
            Roots::Summary,
            callees,
            &one_of_calls,
        );
        let it = param_iteration(self.shape, &flow);
        self.summary.consumes_params = it.consumes;
        self.summary.unconditional_forwards = it.unconditional;
        self.summary.iterates_params = it.iterates;
        if self.project_calls.is_empty() {
            return;
        }
        // The project calls by the result each defines: the targets of a call of one of several
        // callables share one.
        let mut by_dst: Vec<(VarId, usize)> = (self.project_calls.iter().enumerate())
            .map(|(i, c)| (c.dst, i))
            .collect();
        by_dst.sort_unstable();
        let calls_in = |roots: &[VarId]| -> Vec<usize> {
            (roots.iter())
                .flat_map(|r| {
                    let from = by_dst.partition_point(|(d, _)| d < r);
                    (by_dst[from..].iter())
                        .take_while(move |(d, _)| d == r)
                        .map(|&(_, c)| c)
                })
                .collect()
        };
        // Where each call's result is iterated.
        // With the position of the iteration (for `MUT208`'s flow at the site).
        let mut iterated: Vec<Vec<(Span, u16, Position)>> =
            vec![Vec::new(); self.project_calls.len()];
        for e in &flow.events {
            let (span, depth) = (e.span, self.shape.loop_depth(e.block));
            for c in calls_in(&e.stepped) {
                if !iterated[c].iter().any(|i| (i.0, i.1) == (span, depth)) {
                    iterated[c].push((span, depth, (e.block, e.index)));
                }
            }
        }
        if self.opt_in.iterations {
            self.result_iterations(&iterated);
        }
        // Which call results a plain function returns (a generator's `return` value ends its
        // iteration and is no iterator handed out).
        let mut returned = vec![false; self.project_calls.len()];
        let plain = f.kind == FunctionKind::Sync && !f.is_module_body;
        if plain {
            for bb in &f.blocks {
                if let Terminator::Return(Some(v)) = bb.terminator {
                    for c in calls_in(&flow.expand_steps(&[v])) {
                        returned[c] = true;
                    }
                }
            }
        }
        if self.opt_in.iterations {
            let results: FxHashSet<VarId> = by_dst.iter().map(|&(d, _)| d).collect();
            let held = iterations::held_results(f, &flow, &results, plain);
            for call in &self.project_calls {
                if held.contains(&call.dst) {
                    self.sites[call.site].result_held = true;
                }
            }
        }
        // Each site with the position where the callee's body runs into this function's body
        // (`None`: it runs where this function's result is iterated).
        let mut extra = Vec::new();
        for (c, call) in self.project_calls.iter().enumerate() {
            let site = &self.sites[call.site];
            for &(span, depth, at) in &iterated[c] {
                extra.push((
                    role_site(site, SiteRole::Iterate, span, depth, None),
                    Some(at),
                ));
            }
            if returned[c] {
                extra.push((
                    role_site(site, SiteRole::Return, site.span, site.loop_depth, None),
                    None,
                ));
            }
        }
        // Coroutines awaited after they are made (`pending = work(); ...; await pending`): the
        // body runs at the `await`, as for `await work()`.
        for bb in &f.blocks {
            for (index, inst) in bb.insts.iter().enumerate() {
                let InstKind::Await { value, .. } = &inst.kind else {
                    continue;
                };
                for c in calls_in(&flow.expand_steps(&[*value])) {
                    let site = &self.sites[self.project_calls[c].site];
                    if !site.is_awaited {
                        let depth = self.shape.loop_depth(bb.id);
                        extra.push((
                            role_site(
                                site,
                                SiteRole::Call,
                                inst.span,
                                depth,
                                Some((true, false, false)),
                            ),
                            Some((bb.id, index)),
                        ));
                    }
                }
            }
        }
        // A `contextmanager` generator's body runs where the manager its call makes is entered,
        // counted at the call. Only a function its decorators replace may be one, and the caller
        // enters the manager unless it only hands it on: returns it, stores it, or passes it to a
        // call other than `ExitStack.enter_context`. Any other use may enter it (`with tx:`,
        // `tx.__enter__()`, a tuple of managers a loop enters, a decorator the manager is).
        let replaced = (self.project_calls.iter()).any(|c| {
            (self.sites[c.site].project_callees().iter()).any(|bc| {
                (self.cx.project.function_decl(&bc.callee)).is_some_and(|d| !d.called_as_defined)
            })
        });
        let statement_uses = self.cx.ir().statement_uses_of(f.id).map(|(v, _)| v);
        let made_here = |v: VarId| {
            matches!(
                self.defs.get(&self.shape.copy_root(v)).map(|i| &i.kind),
                Some(InstKind::AllocBuiltin { .. } | InstKind::DictLiteral { .. })
            )
        };
        let entering = (f.blocks.iter().filter(|_| replaced))
            .flat_map(|bb| {
                (bb.insts.iter().enumerate()).flat_map(|(i, inst)| {
                    entering_operands(&inst.kind, flow.callees.get(&(bb.id, i)), made_here)
                })
            })
            .chain(statement_uses.filter(|_| replaced));
        let entering: Vec<VarId> = entering.collect();
        for c in calls_in(&flow.roots_of_any(&entering)) {
            self.sites[self.project_calls[c].site].enters_result = true;
        }
        // Results passed to a project call (`consume(rows())`, `chunked(rows(), 100)`).
        for (x, call) in self.project_calls.iter().enumerate() {
            let mut via_by_arg: Vec<(VarId, Vec<(FuncKey, u8)>)> = Vec::new();
            for (key, bound) in &call.params {
                for &(param, arg) in bound {
                    match via_by_arg.iter_mut().find(|(a, _)| *a == arg) {
                        Some((_, via)) => via.push((key.clone(), param)),
                        None => via_by_arg.push((arg, vec![(key.clone(), param)])),
                    }
                }
            }
            let x_site = &self.sites[call.site];
            for (arg, via) in via_by_arg {
                for y in calls_in(&flow.expand_steps(&[arg]))
                    .into_iter()
                    .filter(|&y| y != x)
                {
                    let y_site = &self.sites[self.project_calls[y].site];
                    // Already iterated right there (a 3.11 comprehension frame `__comp_<id>(it)`).
                    if !iterated[y].iter().any(|(s, _, _)| *s == x_site.span) {
                        let role = SiteRole::Through {
                            via: via.clone(),
                            iterated: false,
                            returned: false,
                        };
                        // The callees of `x` iterate the result where `x`'s call runs their
                        // bodies: awaited, driven or entered as it is.
                        let flags = Some((
                            x_site.is_awaited,
                            x_site.drives_coroutine_manually,
                            x_site.enters_result,
                        ));
                        extra.push((
                            role_site(y_site, role, x_site.span, x_site.loop_depth, flags),
                            Some(call.at),
                        ));
                    }
                    for &(span, depth, at) in &iterated[x] {
                        let role = SiteRole::Through {
                            via: via.clone(),
                            iterated: true,
                            returned: false,
                        };
                        extra.push((role_site(y_site, role, span, depth, None), Some(at)));
                    }
                    // A returned adapter iterates its input where the caller's result is
                    // iterated.
                    if returned[x] {
                        let role = SiteRole::Through {
                            via: via.clone(),
                            iterated: true,
                            returned: true,
                        };
                        extra.push((
                            role_site(y_site, role, x_site.span, x_site.loop_depth, None),
                            None,
                        ));
                    }
                }
            }
        }
        let base = self.sites.len();
        for (k, (mut site, at)) in extra.into_iter().enumerate() {
            // The body runs at `at`, which the call making the object reaches first.
            site.on_every_return.unreached |=
                at.is_some_and(|(b, _)| self.dead_blocks.contains(&b));
            if let Some((b, _)) = at {
                let cx = self.guard_inputs();
                let drops = (self.guards).kept_drops(&cx, b, self.loops_around(b));
                guards::rebase_drops(&mut site, drops);
                site.caught_in_loops = (self.guards).caught_in_loops(&cx, b, self.loops_around(b));
            }
            if let (Some(events), Some((b, i))) = (self.events.as_mut(), at) {
                events.calls.push((b, i, base + k));
            }
            self.sites.push(site);
        }
    }

    /// [`EffectSummary::returns_self_attrs`] of a `@cached_property` getter, from its own body
    /// (the reads of the `self` methods and properties it calls are taken away when its final
    /// summary is computed, `callgraph::apply_edge`), with
    /// [`EffectSummary::self_attrs_held_by_constructions`].
    fn returned_self_attrs(&self) -> (BTreeSet<String>, BTreeMap<String, BTreeSet<String>>) {
        let f = self.f;
        let Some(loads) = self.self_attr_loads().filter(|l| !l.is_empty()) else {
            return Default::default();
        };
        let mut phi_uses: FxHashMap<VarId, Vec<VarId>> = FxHashMap::default();
        let mut tested: FxHashSet<VarId> = FxHashSet::default();
        for bb in &f.blocks {
            for phi in &bb.phis {
                for (_, v) in &phi.incoming {
                    phi_uses.entry(*v).or_default().push(phi.dst);
                }
            }
            if let Terminator::Branch { cond: v, .. } | Terminator::Raise(Some(v)) = bb.terminator {
                tested.insert(v);
            }
        }
        // The attributes each value may be or hold, from the loads forward: through copies and
        // phis, into displays (not as a starred element), dict values, and containers filled by
        // item assignment or `append` / `add` / `insert`. Any other use reads the attributes.
        let mut held: FxHashMap<VarId, BTreeSet<&str>> = FxHashMap::default();
        let mut work: Vec<VarId> = Vec::new();
        for &(v, attr) in &loads {
            held.entry(v).or_default().insert(attr);
            work.push(v);
        }
        let mut read: BTreeSet<&str> = BTreeSet::new();
        let mut constructions: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        while let Some(v) = work.pop() {
            let attrs = held[&v].clone();
            // The value `v` is put into `dst`.
            let mut into: Vec<VarId> = phi_uses.get(&v).cloned().unwrap_or_default();
            let mut read_here = tested.contains(&v);
            for kind in self.uses.get(&v).into_iter().flatten() {
                match kind {
                    InstKind::Copy { dst, .. } if !f.is_unpacked(*dst) => into.push(*dst),
                    InstKind::AllocBuiltin {
                        dst,
                        kind: BuiltinKind::List | BuiltinKind::Tuple | BuiltinKind::Set,
                        ..
                    } => into.push(*dst),
                    InstKind::DictLiteral { dst, entries }
                        if entries.iter().all(|e| match e {
                            DictEntry::KeyValue { key, .. } => *key != v,
                            DictEntry::Unpack { dict } => *dict != v,
                        }) =>
                    {
                        into.push(*dst);
                    }
                    // Exactly one of the container and the stored value is `v`.
                    InstKind::SubscriptStore {
                        obj, index, value, ..
                    } if *index != v && (*obj == v) != (*value == v) => {
                        if *value == v {
                            into.push(*obj);
                        }
                    }
                    InstKind::MethodCall {
                        recv,
                        method,
                        args,
                        kwargs,
                        ..
                    } if kwargs.is_empty() => {
                        let value_at = match method.as_str() {
                            "append" | "add" => Some(0),
                            "insert" => Some(1),
                            _ => None,
                        };
                        let as_arg: Vec<usize> =
                            (0..args.len()).filter(|&i| args[i] == v).collect();
                        match (*recv == v, as_arg.as_slice()) {
                            // Filling the container with other values.
                            (true, [])
                                if value_at.is_some()
                                    || method == "extend"
                                    || method == "update" => {}
                            // Put into the receiver, as itself.
                            (false, [i]) if value_at == Some(*i) => into.push(*recv),
                            _ => read_here = true,
                        }
                    }
                    InstKind::Call {
                        dst,
                        callee_var: Some(c),
                        args,
                        kwargs,
                        star_from,
                        ..
                    } if let Some((attr, class)) =
                        self.construction_holding(*c, args, kwargs, *star_from, v) =>
                    {
                        constructions.entry(attr).or_default().insert(class);
                        into.push(*dst);
                    }
                    _ => read_here = true,
                }
            }
            if read_here {
                read.extend(attrs.iter().copied());
            }
            for dst in into {
                let to = held.entry(dst).or_default();
                let before = to.len();
                to.extend(attrs.iter().copied());
                if to.len() != before {
                    work.push(dst);
                }
            }
        }
        let returned: BTreeSet<String> = loads
            .iter()
            .map(|(_, attr)| *attr)
            .filter(|attr| !read.contains(attr))
            .map(str::to_owned)
            .collect();
        constructions.retain(|attr, _| returned.contains(attr));
        (returned, constructions)
    }

    /// The attribute and the class of a call constructing a project class named directly
    /// (`AdjView(self._adj)`) that is handed `v`, the object of exactly one `self` attribute,
    /// once and by position, whose `__new__` is `object.__new__`: the call site the final summary
    /// checks the class's `__init__` at
    /// ([`EffectSummary::self_attrs_held_by_constructions`]) names that attribute.
    fn construction_holding(
        &self,
        c: VarId,
        args: &[VarId],
        kwargs: &[(Option<String>, VarId)],
        star_from: Option<u8>,
        v: VarId,
    ) -> Option<(String, String)> {
        // A class named directly: a class object value may be a subclass.
        let named = matches!(self.val(c), Some(Val::Ref(_)));
        let class = named.then(|| self.class_called(c)).flatten()?;
        // `__new__` gets the arguments too, and may read them or hand back another object.
        let project = &self.cx.project;
        if !project.new_is_object_new(&class, false, self.cx.kb)
            || project.may_reuse_instances(&class, self.cx.asker())
        {
            return None;
        }
        let by_position = args.iter().position(|a| *a == v)?;
        let once = c != v
            && args.iter().filter(|a| **a == v).count() == 1
            && !kwargs.iter().any(|(_, k)| *k == v)
            && star_from.is_none_or(|s| by_position < usize::from(s));
        let attr = self.self_attr_alias.get(&v)?;
        once.then(|| (attr.clone(), class))
    }

    /// [`EffectSummary::holds_params`] of an `__init__` method, from its own body.
    fn params_held_as_self_attrs(&self) -> u64 {
        let f = self.f;
        let owner = f.owner_class_qualname.as_deref().unwrap_or_default();
        let class = format!("{}.{owner}", self.key.module);
        let merged_or_tested = merged_or_tested(f);
        // The attribute keeps the parameter's object only when no other store or delete of the
        // body binds it again (`self._d = dict(self._d)` after `self._d = d` holds a copy): the
        // stores and deletes of each attribute of `self`, counted in one pass.
        let mut binds: FxHashMap<&str, usize> = FxHashMap::default();
        for inst in f.blocks.iter().flat_map(|b| &b.insts) {
            if let InstKind::AttrStore { obj, attr, .. } | InstKind::AttrDelete { obj, attr, .. } =
                &inst.kind
                && self.self_vars.contains(obj)
            {
                *binds.entry(attr.as_str()).or_default() += 1;
            }
        }
        // A read of the attribute a parameter is stored in may copy or derive a value from the
        // parameter's object (`self._snapshot = dict(self._d)` after `self._d = d`), and the
        // instance may keep that instead. So may code `self` is handed to, a read that runs a
        // getter, and a store or delete that runs a setter or deleter: the parameter is held
        // only when `self` goes to no code but project methods called on it, each read finds
        // what the instance stores, none names the attribute, and every store and delete runs
        // no code. What those methods do is decided with their summaries
        // (`callgraph::apply_edge`).
        let finds_stored = |attr: &str| {
            (self.cx.project).attr_read_finds_stored(&class, attr, |base| self.catalog_stores(base))
        };
        let stored: Vec<&str> = binds.keys().copied().collect();
        let stores_run_no_code =
            (self.cx.project)
                .attr_write_runs_no_code(&class, &stored, |base| self.catalog_stores(base));
        let self_reads: Option<FxHashSet<&str>> = stores_run_no_code
            .then(|| self.self_attr_loads())
            .flatten()
            .map(|loads| {
                loads
                    .into_iter()
                    .map(|(_, attr)| attr)
                    .collect::<FxHashSet<_>>()
            })
            .filter(|reads| reads.iter().all(|attr| finds_stored(attr)));
        let mut held = 0u64;
        for (i, p) in f.params.iter().enumerate().skip(1).take(63) {
            if p.is_vararg || p.is_kwarg || merged_or_tested.contains(&p.var) {
                continue;
            }
            // Each use of the parameter stores it into an attribute of `self`. A copy counts as
            // another use.
            let mut uses = self.uses.get(&p.var).into_iter().flatten().peekable();
            let stored = uses.peek().is_some()
                && uses.all(|kind| {
                    matches!(kind, InstKind::AttrStore { obj, attr, value }
                    if *value == p.var
                        && *obj != p.var
                        && self.self_vars.contains(obj)
                        && binds.get(attr.as_str()) == Some(&1)
                        && self_reads.as_ref().is_some_and(|r| !r.contains(attr.as_str()))
                        // The store binds the object itself: no hook, property or other
                        // descriptor (`__set__` may store a copy) takes it.
                        && (self.cx.project).attr_write_stores_value(
                            &class,
                            &[attr.as_str()],
                            |base| self.catalog_stores(base),
                        ))
                });
            if stored {
                held |= 1 << i;
            }
        }
        held
    }

    /// The reads `self.<attr>` of a method that hands `self` to no other code, each with the
    /// value it defines: `self` is only read from, written to, and called on (project methods,
    /// whose reads count), never merged with another value, tested, raised, or returned. `None`
    /// when `self` goes anywhere else (code that gets it may read any attribute) or its
    /// `__dict__` is read.
    fn self_attr_loads(&self) -> Option<Vec<(VarId, &'a str)>> {
        let f = self.f;
        let is_self = |v: &VarId| self.self_vars.contains(v);
        let mut loads = Vec::new();
        for inst in f.blocks.iter().flat_map(|b| &b.insts) {
            let allowed: Option<VarId> = match &inst.kind {
                InstKind::AttrLoad { obj, .. } | InstKind::AttrDelete { obj, .. } => Some(*obj),
                InstKind::AttrStore { obj, value, .. } if !is_self(value) => Some(*obj),
                InstKind::Copy { dst, src } if is_self(dst) => Some(*src),
                InstKind::MethodCall { recv, method, .. }
                    if is_self(recv) || matches!(self.val(*recv), Some(Val::Super(_))) =>
                {
                    if !matches!(self.method_callee(*recv, method), Callee::Project(..)) {
                        return None;
                    }
                    Some(*recv)
                }
                _ => None,
            };
            if inst
                .kind
                .operands()
                .iter()
                .any(|v| is_self(v) && Some(*v) != allowed)
            {
                return None;
            }
            if let InstKind::AttrLoad { dst, obj, attr } = &inst.kind
                && is_self(obj)
            {
                if attr == "__dict__" {
                    return None;
                }
                loads.push((*dst, attr.as_str()));
            }
        }
        for bb in &f.blocks {
            let merged = bb
                .phis
                .iter()
                .any(|phi| !is_self(&phi.dst) && phi.incoming.iter().any(|(_, v)| is_self(v)));
            let escapes = match bb.terminator {
                Terminator::Return(Some(v))
                | Terminator::Branch { cond: v, .. }
                | Terminator::Raise(Some(v)) => is_self(&v),
                _ => false,
            };
            if merged || escapes {
                return None;
            }
        }
        Some(loads)
    }

    /// [`EffectSummary::hashed_whole_self_attrs`] of a `__hash__` method, from its own body
    /// (the reads of the `self` methods and properties it calls are taken away when its final
    /// summary is computed, `EffectSummary::add_self_reads`).
    fn hashed_whole_self_attrs(&self) -> BTreeSet<String> {
        let f = self.f;
        let Some(loads) = self.self_attr_loads() else {
            return BTreeSet::new();
        };
        let escaping = merged_or_tested(f);
        let uses = |v: VarId| self.uses.get(&v).into_iter().flatten().copied();
        let hashes = |kind: &InstKind, v: VarId| match kind {
            InstKind::Call {
                callee_var: Some(c),
                args,
                kwargs,
                ..
            } => {
                args.as_slice() == [v]
                    && kwargs.is_empty()
                    && matches!(self.val(*c), Some(Val::Ref(s)) if s == "builtins.hash")
            }
            InstKind::MethodCall {
                recv,
                method,
                args,
                kwargs,
                ..
            } => *recv == v && method == "__hash__" && args.is_empty() && kwargs.is_empty(),
            _ => false,
        };
        // Every use of the value read (through copies) hashes it, or puts it into a tuple
        // display that is only hashed.
        let hashed_whole = |load: VarId| {
            let mut work = vec![load];
            let mut seen: FxHashSet<VarId> = std::iter::once(load).collect();
            while let Some(v) = work.pop() {
                if escaping.contains(&v) {
                    return false;
                }
                for kind in uses(v) {
                    match kind {
                        InstKind::Copy { dst, .. } if !f.is_unpacked(*dst) => {
                            // Copies in dead code can close a cycle.
                            if seen.insert(*dst) {
                                work.push(*dst);
                            }
                        }
                        InstKind::AllocBuiltin {
                            dst,
                            kind: BuiltinKind::Tuple,
                            ..
                        } if !escaping.contains(dst) && uses(*dst).all(|k| hashes(k, *dst)) => {}
                        kind if hashes(kind, v) => {}
                        _ => return false,
                    }
                }
            }
            true
        };
        let mut whole: BTreeSet<&str> = BTreeSet::new();
        let mut read_otherwise: BTreeSet<&str> = BTreeSet::new();
        for &(v, attr) in &loads {
            if hashed_whole(v) {
                whole.insert(attr);
            } else {
                read_otherwise.insert(attr);
            }
        }
        whole
            .difference(&read_otherwise)
            .map(|a| (*a).to_owned())
            .collect()
    }

    /// The values the function returns (`returned`, each with its block) grouped by the tests of
    /// parameters themselves that hold where each is returned ([`ReturnOrigins::ways`]): a
    /// returned phi (through copies) is each value its live edges bring, under the tests holding
    /// in the edge's source block, through any number of phis, each value from each block once.
    /// A phi the function stores somewhere (`kept`) is one value, as the origin walk takes it:
    /// held state whichever value it is, which a way from an incoming parameter would not say.
    /// Empty unless the values fall into more than one group and one group has a test. A value
    /// returned under more than [`crate::MAX_GIVEN_TESTS`] tests is grouped by the outermost
    /// ones ([`LocalGuards::outer_param_facts_at`]). Past [`MAX_RETURN_WAYS`] groups, or past
    /// the walk's budget, there are no ways.
    fn returned_by_tests(
        &self,
        returned: &[(VarId, BlockId)],
        phis: &FxHashMap<VarId, (BlockId, &PhiNode)>,
        kept: &ownership::Kept<'_>,
    ) -> Vec<(Vec<InputGuard>, OriginRoots)> {
        // Past the walk's budget there are no values, and no ways.
        let values = (self.returned_values(returned, phis, Some(kept))).unwrap_or_default();
        let mut seen: FxHashSet<(VarId, BlockId)> = FxHashSet::default();
        let values: Vec<(VarId, BlockId)> = (values.into_iter())
            .map(|(v, at, _)| (v, at))
            .filter(|value| seen.insert(*value))
            .collect();
        if values.len() < 2 {
            return Vec::new();
        }
        let cx = self.guard_inputs();
        let mut groups: BTreeMap<Vec<InputGuard>, OriginRoots> = BTreeMap::new();
        for (v, at) in values {
            let mut needs = self.guards.outer_param_facts_at(&cx, at);
            needs.sort();
            groups
                .entry(needs)
                .or_default()
                .push((v, ownership::Part::Object, None));
        }
        if groups.len() < 2 || groups.len() > MAX_RETURN_WAYS {
            return Vec::new();
        }
        groups.into_iter().collect()
    }

    /// The values the function returns (`returned`, each with its block): a returned phi
    /// (through copies) is each value its live edges bring, through any number of phis, each
    /// value from each block into each phi's block once, with the block it comes from and the
    /// phi's block. A phi the function stores somewhere (`kept`) is one value, as the origin
    /// walk takes it. `None` past the walk's budget.
    fn returned_values(
        &self,
        returned: &[(VarId, BlockId)],
        phis: &FxHashMap<VarId, (BlockId, &PhiNode)>,
        kept: Option<&ownership::Kept<'_>>,
    ) -> Option<Vec<(VarId, BlockId, Option<BlockId>)>> {
        let live = &self.live;
        // A store keeps the values a stored copy or phi copies too (`kept`), so the end of a
        // copy chain is kept whenever a value on it is.
        let split_phi = |v: VarId| {
            let root = self.shape.copy_root(v);
            phis.get(&root)
                .filter(|_| kept.is_none_or(|kept| !kept.contains_key(&root)))
        };
        let mut values = Vec::new();
        let walked = heki_ir::walk::reach(
            &Budget::of_function("summary::returned_by_tests", self.f),
            returned.iter().map(|(v, at)| (*v, *at, None)),
            |(v, _, _), next| {
                next.extend(split_phi(v).into_iter().flat_map(|(block, phi)| {
                    (phi.incoming.iter())
                        .filter(|(from, _)| live.edge(*from, *block))
                        .map(|(from, w)| (*w, *from, Some(*block)))
                }));
            },
            |(v, at, into)| {
                if split_phi(v).is_none() {
                    values.push((v, at, into));
                }
                heki_ir::walk::Visit::<()>::Expand
            },
        );
        (!walked.is_open()).then_some(values)
    }

    /// `EFF124`: what the function returns where its parameters are instances of some classes
    /// ([`EffectSummary::returns_by_class`]): each value a `return` gives
    /// ([`Self::returned_values`], a phi the function stores split too: what it is does not
    /// depend on where it is kept) and `None` for a bare `return`, with what it is
    /// ([`Self::returned_kind`]) and the instances the checks before it leave each narrowed
    /// parameter ([`crate::infer::Inferred::narrowed_in`]). None for a function that is no
    /// plain synchronous one, past [`attempts::MAX_CLASS_RETURNS`] values or the walk's budget,
    /// and when no value tells anything.
    fn class_returns(&mut self) {
        use attempts::{ClassReturn, Instance, Returned};
        let f = self.f;
        if f.kind != FunctionKind::Sync || f.is_module_body || self.summary.decorator_may_replace {
            return;
        }
        let live = &self.live;
        let mut returned: Vec<(VarId, BlockId)> = Vec::new();
        let mut bare: Vec<BlockId> = Vec::new();
        for b in f.blocks.iter().filter(|b| live.block(b.id)) {
            match b.terminator {
                Terminator::Return(Some(v)) => returned.push((v, b.id)),
                Terminator::Return(None) => bare.push(b.id),
                _ => {}
            }
        }
        let phis: FxHashMap<VarId, (BlockId, &PhiNode)> = f
            .blocks
            .iter()
            .flat_map(|b| b.phis.iter().map(move |p| (p.dst, (b.id, p))))
            .collect();
        let values = self.returned_values(&returned, &phis, None);
        let narrowed = |at: BlockId| -> Vec<(u8, Vec<Instance>)> {
            (f.params.iter().enumerate())
                .filter_map(|(i, p)| {
                    let members = self.inferred.narrowed_in(at, p.var)??.members();
                    let instances = members.iter().map(|o| Instance {
                        class: o.class.clone(),
                        excluded: o.excluded.ruled_out().to_vec(),
                    });
                    (!members.is_empty())
                        .then(|| Some((u8::try_from(i).ok()?, instances.collect())))?
                })
                .collect()
        };
        let mut out: Vec<ClassReturn> = (values.iter().flatten())
            .map(|&(v, at, into)| ClassReturn {
                value: self.returned_kind(v, at, into),
                narrowed: narrowed(at),
            })
            .chain(bare.into_iter().map(|at| ClassReturn {
                value: Returned::None,
                narrowed: narrowed(at),
            }))
            .collect();
        out.sort();
        out.dedup();
        let tells = |r: &ClassReturn| r.value != Returned::Other || !r.narrowed.is_empty();
        // Past the walk's budget the values are not known.
        if values.is_some() && out.len() <= attempts::MAX_CLASS_RETURNS && out.iter().any(tells) {
            self.summary.returns_by_class = Some(Box::new(attempts::ReturnsByClass(out)));
        }
    }

    /// What the value `v` a return gives is ([`attempts::Returned`]), coming from block `at`
    /// into the returned phi of block `into` (`None`: returned itself): a constant, the
    /// condition of `at`'s branch on the edge into `into`, an `isinstance` test of a parameter
    /// ([`Self::param_isinstance`]), a parameter itself, or a construction.
    fn returned_kind(&self, v: VarId, at: BlockId, into: Option<BlockId>) -> attempts::Returned {
        use attempts::Returned;
        let root = self.shape.copy_root(v);
        let kind = self.defs.get(&root).map(|i| &i.kind);
        if let Some(InstKind::Const { literal, .. }) = kind {
            if matches!(literal, ConstLiteral::None) {
                return Returned::None;
            }
            if let Some(truth) = ConstArg::of_literal(literal).and_then(|c| c.truthy) {
                return Returned::Constant(truth);
            }
        }
        if let (
            Some(into),
            Terminator::Branch {
                cond,
                then_bb,
                else_bb,
            },
        ) = (into, &self.f.block(at).terminator)
            && self.shape.copy_root(*cond) == root
            && then_bb != else_bb
            && (into == *then_bb || into == *else_bb)
        {
            return Returned::Condition(into == *then_bb);
        }
        if let Some((param, classes, holds)) = self.param_isinstance(root) {
            return Returned::IsInstance {
                param,
                classes,
                holds,
            };
        }
        if let Some(p) = self.param_position(root) {
            return Returned::Param(p);
        }
        if kind.is_some_and(|k| self.construction(k).is_some()) {
            return Returned::New;
        }
        Returned::Other
    }

    /// The position of the parameter whose value `v` is.
    fn param_position(&self, v: VarId) -> Option<u8> {
        let p = self.f.params.iter().position(|p| p.var == v)?;
        u8::try_from(p).ok()
    }

    /// The test the value `v` makes of a parameter itself: `isinstance(p, C)` with classes heki
    /// names ([`Self::isinstance_classes`]), through any `not`, and the outcome of the test the
    /// value is true for.
    fn param_isinstance(&self, v: VarId) -> Option<(u8, Vec<String>, bool)> {
        let (mut v, mut holds) = (v, true);
        loop {
            match &self.defs.get(&self.shape.copy_root(v))?.kind {
                InstKind::UnaryOp {
                    op: UnaryOpKind::Not,
                    operand,
                    ..
                } => {
                    v = *operand;
                    holds = !holds;
                }
                InstKind::Call {
                    callee_var: Some(c),
                    args,
                    kwargs,
                    ..
                } if kwargs.is_empty()
                    && args.len() == 2
                    && matches!(self.types.get(c), Some(Val::Ref(n)) if n == "builtins.isinstance") =>
                {
                    let classes = self.isinstance_classes.get(&args[1])?.clone();
                    let param = self.param_position(self.shape.copy_root(args[0]))?;
                    return Some((param, classes, holds));
                }
                _ => return None,
            }
        }
    }

    /// `MUT112`: what the object the function returns may be and the project calls whose results
    /// it may be ([`EffectSummary::return_origins`]), and what each argument of those calls may
    /// be, in turn through the calls whose results the arguments may be ([`RareOrigin::origins`]:
    /// a callee returning its parameter returns the argument). A memoizing decorator returns
    /// state it keeps; another decorator may return anything.
    fn returned_origins(&mut self) {
        let f = self.f;
        if f.kind != FunctionKind::Sync || f.is_module_body {
            return;
        }
        if matches!(self.summary.result_cache, Some(ResultCache::Decorator)) {
            self.summary.return_origins = Some(Box::new(ReturnOrigins {
                returned: LocalOrigins {
                    known: Origins {
                        held: true,
                        ..Origins::default()
                    },
                    ..LocalOrigins::default()
                },
                ..ReturnOrigins::default()
            }));
            return;
        }
        let live = &self.live;
        let returned: Vec<(VarId, BlockId)> = f
            .blocks
            .iter()
            .filter(|b| live.block(b.id))
            .filter_map(|b| match b.terminator {
                Terminator::Return(Some(v)) => Some((v, b.id)),
                _ => None,
            })
            .collect();
        if returned.is_empty() || self.summary.decorator_may_replace {
            return;
        }
        let callees = self.callees_by_result();
        let phis: FxHashMap<VarId, (BlockId, &PhiNode)> = f
            .blocks
            .iter()
            .flat_map(|b| b.phis.iter().map(move |p| (p.dst, (b.id, p))))
            .collect();
        let params: FxHashMap<VarId, ParamRole> = f
            .params
            .iter()
            .enumerate()
            .filter_map(|(i, p)| {
                let role = if p.is_vararg || p.is_kwarg {
                    ParamRole::Packed
                } else {
                    ParamRole::Plain(u8::try_from(i).ok()?)
                };
                Some((p.var, role))
            })
            .collect();
        let slice_copies = |v: VarId| {
            ownership::slice_copies(match self.types.get(&v) {
                Some(Val::Inst(c, _)) => Some(c.as_str()),
                _ => None,
            })
        };
        // The objects the function stores somewhere, and where: a stored value, and each value
        // it copies through copies and phis, is kept there. One walk serves every store and
        // takes each (value, place) pair once; past a budget of pairs proportional to the
        // function's source, what it returns is unknown.
        let budget = KEPT_PAIRS_PER_SOURCE_BYTE * f.span.end.saturating_sub(f.span.start) as usize
            + MIN_KEPT_PAIRS;
        let mut kept: ownership::Kept<'_> = FxHashMap::default();
        type Store<'k> = (VarId, ownership::Place<'k>, BlockId, Option<&'k str>);
        let mut seen: FxHashSet<Store<'_>> = FxHashSet::default();
        let mut work: Vec<Store<'_>> = f
            .blocks
            .iter()
            .filter(|b| live.block(b.id))
            .flat_map(|b| b.insts.iter().map(move |inst| (b.id, inst)))
            .flat_map(|(at, inst)| {
                // `G.setdefault("k", v)` stores `v` in the item `G["k"]`, as `G["k"] = v` does.
                let key = match &inst.kind {
                    InstKind::SubscriptStore { key_const, .. } => key_const.as_deref(),
                    InstKind::MethodCall { method, args, .. } if method == "setdefault" => {
                        (args.first()).and_then(|k| ownership::str_const(&self.defs, *k))
                    }
                    _ => None,
                };
                ownership::stores(&inst.kind)
                    .into_iter()
                    .map(move |(v, place)| (v, place, at, key))
            })
            .collect();
        while let Some((v, place, at, key)) = work.pop() {
            if !seen.insert((v, place, at, key)) {
                continue;
            }
            if seen.len() > budget {
                return;
            }
            kept.entry(v).or_default().push((place, at, key));
            match (self.defs.get(&v).map(|i| &i.kind), phis.get(&v)) {
                (Some(InstKind::Copy { src, .. }), _) => work.push((*src, place, at, key)),
                (None, Some((_, phi))) => {
                    work.extend(phi.incoming.iter().map(|(_, x)| (*x, place, at, key)));
                }
                _ => {}
            }
        }
        // To the caller, an attribute of the object a parameter binds is part of its argument, as
        // an element of it is (`return x.data`): an object the caller made has it. A method's
        // receiver keeps its attributes held, as callers also pass it as `super()`, whose origins
        // no walk knows; so does a parameter whose default is an object, which every call leaving
        // it out shares, and one the function stores in an object it did not make
        // (`SAVED.append(x)`), which holds it too.
        let receiver = usize::from(
            f.owner_class_qualname.is_some()
                && !f.has_decorator(&["staticmethod"], heki_ast::Branches::Any),
        );
        let handed: FxHashSet<VarId> = (f.params.iter().skip(receiver))
            .filter(|p| !p.is_vararg && !p.is_kwarg && (!p.has_default || p.default.is_some()))
            .filter(|p| {
                let into = kept.get(&p.var).into_iter().flatten();
                into.map(|(place, ..)| place).all(|place| {
                    matches!(place, ownership::Place::Object(c) if self.made_here(*c, &callees))
                })
            })
            .map(|p| p.var)
            .collect();
        let parts =
            |v: VarId| self.made_here(v, &callees) || handed.contains(&self.shape.copy_root(v));
        let source_of = |inst: &'a Inst| self.ownership_source_given(inst, &callees, &parts);
        let mut nodes = ownership::OriginNodes::default();
        // Whether a run can go on from the block `from` to `to`, by the edges it can take (a
        // store reaches the returns after it). The blocks that reach a return are kept per
        // return block, within the size of the function's origin walks: past it a store counts
        // for every return, as it did before.
        let reach_budget = ORIGIN_STEPS_PER_SOURCE_BYTE
            * f.span.end.saturating_sub(f.span.start) as usize
            + MIN_ORIGIN_STEPS;
        let reach_spent = std::cell::Cell::new(0usize);
        let preds: OnceCell<FxHashMap<BlockId, Vec<BlockId>>> = OnceCell::new();
        let reached: RefCell<FxHashMap<BlockId, FxHashSet<BlockId>>> = RefCell::default();
        let reaches = |from: BlockId, to: BlockId| {
            let preds = preds.get_or_init(|| {
                let mut preds: FxHashMap<BlockId, Vec<BlockId>> = FxHashMap::default();
                for block in f.blocks.iter().filter(|b| live.block(b.id)) {
                    let next = block
                        .terminator
                        .successors()
                        .into_iter()
                        .chain(block.exc_target);
                    for n in next.filter(|n| live.edge(block.id, *n)) {
                        preds.entry(n).or_default().push(block.id);
                    }
                }
                preds
            });
            let mut reached = reached.borrow_mut();
            if !reached.contains_key(&to) && reach_spent.get() > reach_budget {
                return true;
            }
            reached
                .entry(to)
                .or_insert_with(|| {
                    let mut seen = FxHashSet::from_iter([to]);
                    let mut stack = vec![to];
                    while let Some(b) = stack.pop() {
                        for p in preds.get(&b).into_iter().flatten() {
                            if seen.insert(*p) {
                                stack.push(*p);
                            }
                        }
                    }
                    reach_spent.set(reach_spent.get() + seen.len());
                    seen
                })
                .contains(&from)
        };
        let origins = |roots: &[ownership::Root], nodes: &mut ownership::OriginNodes| {
            ownership::origins_of(
                &self.defs,
                &phis,
                live,
                roots,
                source_of,
                |v| params.get(&v).copied(),
                slice_copies,
                &kept,
                reaches,
                nodes,
            )
        };
        let roots: Vec<ownership::Root> = returned
            .iter()
            .map(|(v, at)| (*v, ownership::Part::Object, Some(*at)))
            .collect();
        let returns = origins(&roots, &mut nodes);
        // The arguments of the project calls whose results the function may return, and in
        // turn of the calls whose results those arguments or the phis the walks meet may be.
        let mut calls_at: FxHashMap<Span, Vec<&ProjectCall>> = FxHashMap::default();
        for call in &self.project_calls {
            calls_at
                .entry(self.sites[call.site].span)
                .or_default()
                .push(call);
        }
        let budget = ORIGIN_STEPS_PER_SOURCE_BYTE
            * f.span.end.saturating_sub(f.span.start) as usize
            + MIN_ORIGIN_STEPS;
        let mut queue: Vec<Span> = returns.results.iter().map(|r| r.span).collect();
        let mut done: FxHashSet<Span> = FxHashSet::default();
        let mut args: Vec<(usize, usize, usize, LocalOrigins)> = Vec::new();
        loop {
            if nodes.steps > budget {
                return;
            }
            if let Some(span) = queue.pop() {
                if !done.insert(span) {
                    continue;
                }
                for call in calls_at.get(&span).into_iter().flatten() {
                    for (ci, (_, bound)) in call.params.iter().enumerate() {
                        for (slot, var) in bound {
                            let o = origins(&[(*var, ownership::Part::Object, None)], &mut nodes);
                            queue.extend(o.results.iter().map(|r| r.span));
                            if !o.is_empty() {
                                args.push((call.site, ci, usize::from(*slot), o));
                            }
                        }
                    }
                }
                continue;
            }
            let Some((id, root)) = nodes.next_pending() else {
                break;
            };
            let o = origins(&[(root.0, root.1, None)], &mut nodes);
            queue.extend(o.results.iter().map(|r| r.span));
            nodes.set(id, o);
        }
        // Each way walks values the walks above took, and meets the phis and calls they met: at
        // most `MAX_RETURN_WAYS` times their steps, within their budget.
        let ways: Vec<ownership::ReturnWay> = self
            .returned_by_tests(&returned, &phis, &kept)
            .into_iter()
            .map(|(needs, roots)| ownership::ReturnWay {
                needs,
                origins: origins(&roots, &mut nodes),
            })
            .collect();
        let facts = ReturnOrigins {
            returned: returns,
            nodes: nodes.into_origins(),
            ways,
        };
        self.summary.return_origins = (!facts.is_empty()).then(|| Box::new(facts));
        for (site, ci, slot, o) in args {
            let callees = self.sites[site]
                .project_callees_mut()
                .expect("a project call's site has project callees");
            // Every bound slot carries its binding, so the binder kept it in `params`.
            callees[ci].params[slot].change_rare(|rare| rare.origins = Some(Box::new(o)));
        }
    }

    /// What the function's loads of a constant key of a builtin container read
    /// ([`ownership::Slots`]).
    fn item_slots(&self) -> ownership::Slots {
        let callees = self.callees_by_result();
        let class_of = |v: VarId| match self.types.get(&v) {
            Some(Val::Inst(c, _)) => Some(c.as_str()),
            _ => None,
        };
        ownership::Slots::in_function(self.f, self.shape, &self.live, &class_of, &|v| {
            self.made_here(v, &callees)
        })
    }

    /// [`ownership::made_here`] of the object `var` holds.
    fn made_here(&self, var: VarId, callees: &FxHashMap<VarId, &Callee>) -> bool {
        ownership::made_here(self.shape.copy_root(var), &self.defs, &|i, made_here| {
            self.ownership_source_given(i, callees, made_here)
        })
    }

    /// [`ownership::source`] of `inst`, with the project callees of the function's calls by
    /// their results (`callees`), where `parts` tells the values whose attributes are parts of
    /// the object they hold.
    fn ownership_source_given(
        &self,
        inst: &'a Inst,
        callees: &FxHashMap<VarId, &Callee>,
        parts: &dyn Fn(VarId) -> bool,
    ) -> Source<'a> {
        let callee = inst.kind.dst().and_then(|d| callees.get(&d).copied());
        match (&inst.kind, callee) {
            // A property read calls its getter.
            (InstKind::AttrLoad { .. }, Some(Callee::Project(..))) => Source::Project,
            (kind, callee) => {
                let constructs = self.construction(kind).is_some();
                ownership::source(self.f, kind, callee, constructs, self.cx.kb, parts)
            }
        }
    }

    /// The local fact of [`crate::OptInTables::fresh_returns`] of the visited function, from
    /// the callees its calls and property reads resolve to.
    fn fresh_return(&self) -> Option<fresh::FreshReturn> {
        let shape = self.shape;
        let class_of = |v: VarId| match self.types.get(&v).map(Val::closed) {
            Some(Val::Inst(class, _)) => Some(class.as_str()),
            _ => None,
        };
        let source_of = |v: VarId| {
            let Def::Inst(b, i) = shape.def(v) else {
                return None;
            };
            let at = (b, i as usize);
            let callee = self.callees.get(&at);
            let complete =
                matches!(callee, Some(Callee::Project(..))) && self.targets_complete_at(at);
            let made = self.types.get(&v);
            let inst = &shape.inst(v)?.kind;
            match fresh::source(inst, callee, complete, made, class_of, self.cx.kb)? {
                // What an open callee gives may be another object, as a copy may.
                fresh::Source::Built(kind) if matches!(made, Some(Val::Open(_))) => {
                    Some(fresh::Source::Copied(kind))
                }
                source => Some(source),
            }
        };
        let inspects = |b: BlockId, i: u32| {
            matches!(
                self.callees.get(&(b, i as usize)),
                Some(Callee::External(s)) if inspecting_builtin(s, true)
            )
        };
        fresh::fresh_return(shape, &self.summary, &self.live, source_of, inspects)
    }

    /// Answer the construction queries of the visited function (`construction`): the
    /// construction of its typed writes, `ArgOrigin::new_object` of its call arguments, and
    /// `EffectSummary::returns_new`.
    fn resolve_construction(&mut self) {
        let mut rec = std::mem::take(&mut self.rec);
        for (item, elem) in &self.unpacked {
            rec.handed_back(*item, *elem);
        }
        let param_alias = &self.param_alias;
        let param_of = |v: VarId| match param_alias.get(&v) {
            Some((i, None)) => Some(*i),
            _ => None,
        };
        // Calling a generator or an `async def` returns a generator or a coroutine.
        let returns = self.f.kind == FunctionKind::Sync
            && !self.f.is_module_body
            && !self.summary.decorator_may_replace;
        let sites = &self.sites;
        // Hand-overs are to project callees of the function's own call sites.
        let handed_to = |site: u32, callee: u16, known: &[InputGuard]| {
            let bc = &sites[site as usize].project_callees()[usize::from(callee)];
            (bc.callee.clone(), CallTests::of_call(&bc.params, known))
        };
        let element_of = |v: VarId| self.element_of_params(v);
        let shape = self.shape;
        let unpacked = &self.unpacked;
        // An unpacked item is its element (`Recorder::handed_back`), no part of the display.
        let reads_of = |v: VarId, out: &mut Vec<VarId>| {
            if let Some(inst) = shape.inst(v)
                && !unpacked.contains_key(&v)
                && !self.holds_no_operand_part(v)
            {
                match self.read_out_of(&inst.kind) {
                    Some(read) => out.push(read),
                    None => out.extend(inst.kind.operands()),
                }
            }
        };
        // A store into a container hands the value to code of the project when the call does,
        // on the receiver's class, the items', or the values handed; an item store, only when
        // the container's `__setitem__` does, and for the key also when hashing it or comparing
        // it with the keys held does.
        rec.adds_running_code(|pos, var| match &self.added[&pos] {
            AddedBy::Call {
                symbol,
                recv,
                args,
                kwargs,
                star,
            } => self.library_call_runs_project_code(
                symbol,
                None,
                Some(self.as_handed(*recv, None)),
                args,
                kwargs,
                *star,
                false,
            ),
            AddedBy::Item { obj, value } => {
                let kind = &self.f.block(BlockId(pos.0)).insts[pos.1 as usize].kind;
                let mut specials = self.f.special_methods(kind);
                if var == *value {
                    specials.retain(|s| s.value == *obj);
                    for s in &mut specials {
                        s.keyed = false;
                    }
                }
                self.specials_run_project_code(&specials)
            }
        });
        // An instance the constructor made is new when its own construction runs only plain
        // initializers, which keep nothing of it.
        let made = |class: &str, exact: bool, attr: &str| {
            let Constructor::KeepsNothing {
                containers,
                instances,
                ..
            } = self.constructor(class, exact)
            else {
                return None;
            };
            let named = |a: &str| a == attr;
            let plain = |built| matches!(built, Constructor::KeepsNothing { plain: true, .. });
            let new_instance =
                |c: &str| self.cx.project.is_project_class(c) && plain(self.constructor(c, true));
            let part = (containers.iter())
                .find_map(|(a, k)| named(a).then_some(Made::Container(*k)))
                .or_else(|| {
                    (instances.iter())
                        .find(|(a, c)| named(a) && new_instance(c))
                        .map(|(_, c)| Made::Instance(c.clone()))
                })?;
            (self.cx.project)
                .attr_read_finds_stored(class, attr, |base| self.catalog_stores(base))
                .then_some(part)
        };
        let (answers, returned) = rec.resolve(
            self.shape,
            &self.may_params,
            &param_of,
            (&element_of, &reads_of),
            &handed_to,
            &self.pending_args,
            &made,
            returns,
        );
        for p in std::mem::take(&mut self.pending_sites) {
            let mut site = p.site;
            site.construction = construction_of(&answers[p.query], p.rebinds);
            self.summary.typed_field_write_sites.insert(site);
        }
        for (mut site, q) in std::mem::take(&mut self.pending_unresolved) {
            site.construction = construction_of(&answers[q], site.kind.rebinds());
            self.summary.unresolved_write_sites.insert(site);
        }
        for (i, q) in std::mem::take(&mut self.pending_receivers) {
            self.blind[i].member_receiver = Some(Box::new(answers[q].clone()));
        }
        for (si, ci, pi, q) in std::mem::take(&mut self.pending_args) {
            if let NewArg::New { .. } | NewArg::Param { .. } = &answers[q] {
                let callees = self.sites[si]
                    .project_callees_mut()
                    .expect("only the arguments of project callees are pending");
                let params = &mut callees[ci].params;
                if params.len() <= pi {
                    params.resize(pi + 1, ArgOrigin::default());
                }
                params[pi].new_object = answers[q].clone();
            }
        }
        if returned != ReturnsNew::No {
            self.summary.returns_new = returned;
        }
    }

    /// The parameters the object `var` holds is an element of by its definition (`0`: none): an
    /// item, `get`, `pop`, `setdefault`, or an iteration step ([`Source::Element`]) of a
    /// parameter itself, or of an iterator over one.
    fn element_of_params(&self, var: VarId) -> u64 {
        let shape = self.shape;
        let (Def::Inst(b, i), Some(inst)) = (shape.def(var), shape.inst(var)) else {
            return 0;
        };
        let callee = self.callees.get(&(b, i as usize));
        let constructs = self.construction(&inst.kind).is_some();
        let made_here = |_: VarId| false;
        let source = ownership::source(
            self.f, &inst.kind, callee, constructs, self.cx.kb, &made_here,
        );
        let Source::Element(of) = source else {
            return 0;
        };
        let holder = match shape.inst(of).map(|i| &i.kind) {
            Some(InstKind::MakeIter { iterable, .. }) => *iterable,
            _ => of,
        };
        match self.param_alias.get(&holder) {
            Some((p, None)) if *p < 64 => 1u64 << p,
            _ => 0,
        }
    }

    /// Record an escape of `var`'s object at the current instruction; a definite escape of a
    /// parameter, or its store in another object, keeps it (`EffectSummary::retains_params`).
    /// Only reached when an ownership contract is declared ([`Self::store_escapes`],
    /// [`Self::call_escapes`]).
    fn escape(&mut self, var: VarId, how: Escape) {
        // A stored bound method keeps its receiver through __self__. Loading
        // the method alone leaves the receiver local.
        let bound = self.bound_method(var).and_then(|(recv, name)| {
            let Callee::Project(targets, true) = self.method_callee(recv, &name) else {
                return None;
            };
            targets
                .iter()
                .any(|key| {
                    self.cx
                        .project
                        .function_decl(key)
                        .is_some_and(|d| !d.is_staticmethod && !d.is_classmethod && !d.is_property)
                })
                .then_some(recv)
        });
        for var in std::iter::once(var).chain(bound) {
            let params = self.may_params.get(&var).copied().unwrap_or(0);
            let recorded = self.track && (params != 0 || self.may_hold_or_read_new(var));
            let keeps_params = !matches!(how, Escape::Handed(..)) && params != 0;
            if !recorded && !keeps_params {
                continue;
            }
            let known = self.guards.facts_at(&self.guard_inputs(), self.pos.0);
            if keeps_params {
                self.summary
                    .keep_params(params, &MayGiven::given(known.clone()));
            }
            if recorded {
                self.rec.escape(self.at(), var, how.clone(), known);
            }
        }
    }

    /// [`Self::unpacked`]: a tuple or list display without `*` whose every use is a read of one
    /// of its items by a target unpacking ([`crate::consumption::is_unpacking`]).
    fn build_unpacked_displays(&mut self) {
        let shape = self.shape;
        let mut reads: FxHashMap<VarId, Vec<(i64, VarId)>> = FxHashMap::default();
        for inst in self.f.blocks.iter().flat_map(|b| &b.insts) {
            if let InstKind::SubscriptLoad {
                dst,
                obj,
                index,
                is_slice: false,
                ..
            } = &inst.kind
                && crate::consumption::is_unpacking(shape, *index, inst.span)
                && let Some(InstKind::Const {
                    literal: ConstLiteral::Int(i),
                    ..
                }) = shape.inst(*index).map(|i| &i.kind)
            {
                reads.entry(*obj).or_default().push((*i, *dst));
            }
        }
        if reads.is_empty() {
            return;
        }
        let in_phi: FxHashSet<VarId> = (self.f.blocks.iter().flat_map(|b| &b.phis))
            .flat_map(|p| p.incoming.iter().map(|(_, v)| *v))
            .collect();
        for inst in self.f.blocks.iter().flat_map(|b| &b.insts) {
            let InstKind::AllocBuiltin {
                dst,
                kind: BuiltinKind::Tuple | BuiltinKind::List,
                elems,
            } = &inst.kind
            else {
                continue;
            };
            let Some(items) = reads.get(dst) else {
                continue;
            };
            // A starred element (`*xs, Node()`) adds as many items as `xs` holds, so a target's
            // position is no element's.
            if in_phi.contains(dst)
                || shape.first_starred(*dst).is_some()
                || self.uses.get(dst).map_or(0, Vec::len) != items.len()
            {
                continue;
            }
            // An item past the display's end raises before any target is bound.
            let element = |i: i64| usize::try_from(i).ok().and_then(|i| elems.get(i));
            self.unpacked_displays.insert(*dst);
            self.unpacked
                .extend((items.iter()).filter_map(|(i, item)| Some((*item, *element(*i)?))));
        }
    }

    /// [`Self::track`], and [`Self::maybe_new`] when it is set.
    fn may_construct(&mut self, handed: bool) -> bool {
        self.build_unpacked_displays();
        let mut seeds: FxHashSet<VarId> = FxHashSet::default();
        for i in self.f.blocks.iter().flat_map(|b| &b.insts) {
            // Any instance result (a superset: the recorder learns the allocations).
            let instance =
                |v: &VarId| matches!(self.types.get(v).map(Val::tied), Some(Val::Inst(..)));
            let maybe = match &i.kind {
                InstKind::Call { dst, callee_var, .. } => {
                    (instance(dst)
                        || callee_var.is_some_and(|c| {
                            matches!(self.types.get(&c), Some(Val::Ref(s)) if matches!(s.as_str(), "copy.copy" | "copy.deepcopy" | "dataclasses.replace"))
                        }))
                    .then_some(*dst)
                }
                InstKind::MethodCall { dst, method, .. } => (instance(dst)
                    || matches!(
                        method.as_str(),
                        "copy" | "deepcopy" | "model_copy" | "__copy__" | "__deepcopy__" | "replace"
                    ))
                .then_some(*dst),
                _ => None,
            };
            seeds.extend(maybe);
        }
        let name = func_qualname(self.f);
        let synthetic = name.rsplit('.').next().is_some_and(|n| n.starts_with('<'));
        let private = crate::callgraph::is_private_name(name) || synthetic && name != "<module>";
        self.maybe_new = seeds;
        private || handed && !self.f.params.is_empty() || !self.maybe_new.is_empty()
    }

    /// Whether `var` may hold what a call in [`Self::maybe_new`] returned: through copies; a
    /// phi (no defining instruction) may.
    fn may_be_new(&self, var: VarId) -> bool {
        let mut cur = var;
        for _ in 0..16 {
            if let Some(elem) = self.unpacked.get(&cur) {
                cur = *elem;
                continue;
            }
            match self.defs.get(&cur).map(|i| &i.kind) {
                Some(InstKind::Copy { src, .. }) => cur = *src,
                Some(_) => return self.maybe_new.contains(&cur),
                None => return !self.maybe_new.is_empty(),
            }
        }
        false
    }

    /// Whether the value `v` holds no part of the operands of its definition: it is established
    /// to be a builtin value of its exact class that holds only such values ([`Built::Atomic`]),
    /// such as a constant, the `bool` of `not`, `is`, or `in`, an f-string's new `str`, or an
    /// operator or a conversion whose operands' classes run only `object`'s or a builtin type's
    /// special methods for it. A project class's operator may return anything, an object read
    /// out of its operand too (`__neg__` returning `self.parent`).
    fn holds_no_operand_part(&self, v: VarId) -> bool {
        self.built(v) == Built::Atomic
    }

    /// The one operand the result of `kind` is read out of when no other operand can be part of
    /// it: the object of an attribute read, the iterable or the iterator of an iteration step,
    /// and the object of an item looked up by a builtin type's own lookup, which gives an item
    /// the object holds and never the key: every class the object may be (R2) runs `object`'s
    /// or a builtin type's `__getitem__` and `__missing__` ([`invokes::interpreter_own`]). A
    /// project class's `__getitem__` may return its key.
    fn read_out_of(&self, kind: &InstKind) -> Option<VarId> {
        match kind {
            InstKind::AttrLoad { obj, .. }
            | InstKind::MakeIter { iterable: obj, .. }
            | InstKind::IterNext { iter: obj, .. } => Some(*obj),
            InstKind::SubscriptLoad { obj, .. } => invokes::interpreter_own(
                self.cx.project,
                self.types.get(obj),
                &["__getitem__", "__missing__"],
                false,
            )
            .then_some(*obj),
            _ => None,
        }
    }

    /// Whether `var` may hold what a call in [`Self::maybe_new`] returned, or a part of it:
    /// through copies and the value an attribute read, an item, or an iteration step reads its
    /// result out of ([`Self::read_out_of`]); anything else past the first step, a phi, or a
    /// definition with operands may. The resolution leaves out the operands of a value that
    /// holds no part of them ([`Self::holds_no_operand_part`]), which is asked only after the
    /// visit: it reads the callees the visit records.
    fn may_hold_or_read_new(&self, var: VarId) -> bool {
        if self.maybe_new.is_empty() {
            return false;
        }
        let mut cur = var;
        for _ in 0..16 {
            if let Some(elem) = self.unpacked.get(&cur) {
                cur = *elem;
                continue;
            }
            match self.defs.get(&cur).map(|i| &i.kind) {
                Some(InstKind::Copy { src, .. }) => cur = *src,
                Some(kind) => match self.read_out_of(kind) {
                    Some(next) => cur = next,
                    None => return self.maybe_new.contains(&cur) || !kind.operands().is_empty(),
                },
                None => return true,
            }
        }
        true
    }

    /// What a construction of the project class `class` keeps of its instance, by a call of the
    /// class by name (`exact`) or of a class object that may be a subclass
    /// ([`resolver::ProjectDecls::constructor`]).
    fn constructor(&self, class: &str, exact: bool) -> Constructor<'a> {
        let key = (class.into(), exact);
        if let Some(known) = self.constructors.borrow().get(&key) {
            return *known;
        }
        let catalog_stores = |base: &str| self.catalog_stores(base);
        let found = (self.cx.project).constructor(class, exact, catalog_stores, self.cx.asker());
        self.constructors.borrow_mut().insert(key, found);
        found
    }

    /// Whether the call `call` constructs exactly the class it names: the value called is the
    /// class named by its name (`Model(...)`), or a member of a module or class named by its name
    /// (`models.Model(...)`), not a class object that may be a subclass (`cls(...)`, a
    /// `type[Model]`).
    fn constructs_exactly(&self, call: &Call<'_>) -> bool {
        let named = |v: VarId| matches!(self.val(v), Some(Val::Ref(_)));
        match call.value {
            Some(v) => named(v),
            None => call.recv_var.is_some_and(named),
        }
    }

    /// Whether the catalog says storing an attribute on an instance of the library class `base`
    /// stores it in the instance (R3, `pydantic.BaseModel`).
    fn catalog_stores(&self, base: &str) -> bool {
        (self.cx.kb.lookup(&format!("{base}.__setattr__"))).is_some_and(|e| e.stores_on_instance)
    }

    /// The holder of an attribute store of `attr` into the object `obj` holds, when that store
    /// may link a new object into another one ([`Escape::Into`]): `obj` may be new and is an
    /// instance of a project class whose write of `attr` stores the value itself and runs no
    /// code (`ProjectDecls::attr_write_stores_value`).
    fn link_holder(&self, obj: VarId, attr: &str) -> Option<VarId> {
        let Some(Val::Inst(class, _)) = self.types.get(&obj).map(Val::tied) else {
            return None;
        };
        (self.may_be_new(obj)
            && (self.cx.project)
                .attr_write_stores_value(class, &[attr], |base| self.catalog_stores(base)))
        .then_some(obj)
    }

    /// Record, when `var` may hold a container the constructor of a new object made for it (what
    /// a read of an attribute of an object that may be new gives, which `Recorder::resolve`
    /// decides), the read for the store `how` ([`Escape::Added`]) into it at the current
    /// instruction names; `how` otherwise.
    fn added_to(&mut self, var: VarId, how: (ContainerKind, AddedBy)) -> Option<Escape> {
        let shape = self.shape;
        let read = shape.copy_root(var);
        let Some(InstKind::AttrLoad { obj, attr, .. }) = shape.inst(read).map(|i| &i.kind) else {
            return None;
        };
        if NAMESPACE_ATTRS.contains(&attr.as_str()) || !self.may_be_new(*obj) {
            return None;
        }
        self.rec.part_read(read, *obj, attr);
        self.added.insert(self.at(), how.1);
        Some(Escape::Added(var, how.0))
    }

    /// Record a write of the attribute `attr` (`None`: of any, also its namespace or class) of
    /// the object `obj` holds, which may rebind a container its constructor made.
    fn attr_written(&mut self, obj: VarId, attr: Option<&str>) {
        if self.track && self.may_hold_or_read_new(obj) {
            let attr = attr.filter(|a| !NAMESPACE_ATTRS.contains(a));
            self.rec.write(self.at(), obj, attr);
        }
    }

    /// Ask about the object `var` holds just before the current instruction, for a write
    /// changing in place what its attribute `changing` holds (`None`: any other question), when
    /// the answer can be anything but "no" ([`Self::trackable`]), or `var` is what a read of an
    /// attribute of an object that may be new gives, which may be a part its constructor made
    /// (`Recorder::part_read`). The query id.
    fn ask(&mut self, var: VarId, changing: Option<&str>) -> Option<usize> {
        if !self.track {
            return None;
        }
        if !self.trackable(var) {
            let shape = self.shape;
            let read = shape.copy_root(var);
            let Some(InstKind::AttrLoad { obj, attr, .. }) = shape.inst(read).map(|i| &i.kind)
            else {
                return None;
            };
            if NAMESPACE_ATTRS.contains(&attr.as_str()) || !self.may_be_new(*obj) {
                return None;
            }
            self.rec.part_read(read, *obj, attr);
        }
        Some(self.rec.query(self.at(), var, changing))
    }

    /// The object and attribute `var` is the value of, through copies (`order.data`), when
    /// the object is a parameter or may be new.
    fn part_of(&self, var: VarId) -> Option<(VarId, &'a str)> {
        let shape = self.shape;
        match shape.inst(shape.copy_root(var)).map(|i| &i.kind) {
            Some(InstKind::AttrLoad { obj, attr, .. })
                if !NAMESPACE_ATTRS.contains(&attr.as_str()) && self.holds_parts(*obj) =>
            {
                Some((*obj, attr.as_str()))
            }
            _ => None,
        }
    }

    /// Whether the object `obj` holds is a parameter, may be new, or is read out of an attribute
    /// of an object that may be new (a part its constructor may have made): one whose parts a
    /// question may ask about.
    fn holds_parts(&self, obj: VarId) -> bool {
        let read_out_of_new = || {
            matches!(self.shape.inst(self.shape.copy_root(obj)).map(|i| &i.kind),
                Some(InstKind::AttrLoad { obj: holder, .. }) if self.may_be_new(*holder))
        };
        matches!(self.param_alias.get(&obj), Some((_, None)))
            || self.may_be_new(obj)
            || read_out_of_new()
    }

    /// Whether `obj` holds a container or an object the function made (a display, or a value
    /// that may be new): a store into it keeps nothing outside the function's own objects.
    fn locally_made(&self, obj: VarId) -> bool {
        let made = self.shape.inst(self.shape.copy_root(obj)).map(|i| &i.kind);
        matches!(
            made,
            Some(InstKind::AllocBuiltin { .. } | InstKind::DictLiteral { .. })
        ) || self.may_be_new(obj)
    }

    /// Record a store of `value` at the current instruction (an attribute, a global, a cell, an
    /// item, an element added to a container, a yield) into `into` (`None`: no object) when it is
    /// the value of an attribute of an object ([`Self::part_of`]): the object stays new, but what
    /// the attribute holds may be anyone's from then on. A store into an object the function
    /// made keeps it among the function's own objects.
    fn store_part(&mut self, value: VarId, into: Option<VarId>) {
        if !self.track || into.is_some_and(|c| self.locally_made(c)) {
            return;
        }
        // A display stored holds what it is made of (`QUEUE.append({"order": o.data})`).
        let shape = self.shape;
        let held = match shape.inst(shape.copy_root(value)).map(|i| &i.kind) {
            Some(kind @ (InstKind::AllocBuiltin { .. } | InstKind::DictLiteral { .. })) => {
                kind.operands()
            }
            _ => vec![value],
        };
        let parts: Vec<(VarId, &str)> = held.into_iter().filter_map(|v| self.part_of(v)).collect();
        for (obj, attr) in parts {
            let known = self.guards.facts_at(&self.guard_inputs(), self.pos.0);
            self.rec.part_stored(self.at(), obj, attr, known);
        }
    }

    /// Whether a query about `var` can be answered with anything but "no".
    fn trackable(&self, var: VarId) -> bool {
        matches!(self.param_alias.get(&var), Some((_, None))) || self.may_be_new(var)
    }

    /// The operands an instruction other than a call stores, yields, or captures.
    fn store_escapes(&mut self, kind: &InstKind) {
        if !self.ownership {
            return;
        }
        match kind {
            InstKind::AttrStore { obj, attr, value } => {
                let how = self
                    .link_holder(*obj, attr)
                    .map_or(Escape::Definite, Escape::Into);
                self.escape(*value, how);
                self.store_part(*value, Some(*obj));
                if self.track && self.holds_parts(*obj) {
                    self.rec.part_rebound(self.at(), *obj, attr);
                }
                self.attr_written(*obj, Some(attr));
            }
            InstKind::AttrDelete { obj, attr } => self.attr_written(*obj, Some(attr)),
            InstKind::AttrLoad { obj, attr, .. } if NAMESPACE_ATTRS.contains(&attr.as_str()) => {
                self.attr_written(*obj, None);
            }
            InstKind::StoreGlobal { value, .. }
            | InstKind::StoreDeref { value, .. }
            | InstKind::Yield {
                value: Some(value), ..
            } => {
                self.escape(*value, Escape::Definite);
                self.store_part(*value, None);
            }
            InstKind::YieldFrom { value, .. }
            | InstKind::Await { value, .. }
            | InstKind::EnterWith { mgr: value, .. } => self.escape(*value, Escape::Definite),
            // A slice store iterates the value, which may run code of the project that keeps it.
            InstKind::SubscriptStore {
                obj,
                index,
                value,
                is_slice,
                ..
            } => {
                let kind = (self.types.get(obj).map(Val::instance_classes))
                    .filter(|_| !*is_slice)
                    .and_then(|classes| classes.first().filter(|_| classes.len() == 1))
                    .and_then(|class| ContainerKind::of_class(class))
                    .filter(|k| matches!(k, ContainerKind::List | ContainerKind::Dict));
                let item = AddedBy::Item {
                    obj: *obj,
                    value: *value,
                };
                let how = kind.and_then(|kind| self.added_to(*obj, (kind, item)));
                let how = how.unwrap_or(Escape::Definite);
                self.escape(*index, how.clone());
                self.escape(*value, how);
                self.store_part(*value, Some(*obj));
            }
            // The targets an unpacking binds hold the elements; the display is never seen.
            InstKind::AllocBuiltin { dst, .. } if self.unpacked_displays.contains(dst) => {}
            InstKind::MakeClosure { captured, .. }
            | InstKind::AllocBuiltin {
                elems: captured, ..
            } => {
                for v in captured {
                    self.escape(*v, Escape::Definite);
                }
            }
            InstKind::MakeGenExpr {
                captured,
                outer_iter,
                ..
            } => {
                for v in captured.iter().chain([outer_iter]) {
                    self.escape(*v, Escape::Definite);
                }
            }
            InstKind::DictLiteral { .. } => {
                for v in kind.operands() {
                    self.escape(v, Escape::Definite);
                }
            }
            _ => {}
        }
    }

    fn visit(&mut self, bb: BlockId, index: usize, kind: &'a InstKind, span: Span) {
        // (The subscript instructions bind `index` to their key.)
        let index_in_block = index;
        self.store_escapes(kind);
        // A nested function may change the items of the values it keeps (`candidates[at].x = v`
        // in `def select(at)`), where no call ties the change to a parameter. Those of an
        // enclosing function's parameter are the call's ([`Self::bind_captured`]).
        // A module body has no parameter to set a bit of, and what its `def`s keep (annotation
        // names among them) is no change.
        if !self.f.is_module_body
            && let InstKind::MakeClosure {
                func_id: Some(_),
                captured,
                ..
            } = kind
        {
            // One walk per captured variable, until every parameter is counted. An own parameter
            // is the call's, whatever its position.
            let own = |v: &VarId| matches!(self.shape.def(*v), Def::Param);
            let mut kept = 0;
            for v in (captured.iter()).filter(|v| !own(v) && self.exact_param(**v) == 0) {
                kept |= self.indexed_params(*v, ItemStep::Items(None));
                if kept == u64::MAX {
                    break;
                }
            }
            self.summary.indexed_element_params |= kept;
        }
        if self.opt_in.locks {
            self.lock_acquired((bb, index), kind, span);
        }
        // `EFF125` asks whether a function may bind the name of a path its caller holds open.
        if self.opt_in.locks || self.opt_in.exclusive || self.opt_in.path_changes {
            self.name_rebound(kind);
        }
        if self.opt_in.exclusive {
            self.exclusive_use(bb, index, kind, span);
        }
        match kind {
            InstKind::AttrLoad { dst, obj, attr } if attr != "__dict__" => {
                if self.self_vars.contains(obj) {
                    self.record_self_read(*dst, attr);
                }
                let owner = self.owner_of(*obj);
                self.typed_read(owner, attr, ReadKind::DirectAttr, span);
                // A returned attribute that `readonly-returns` names (`Class.attr`).
                if self.may_return(*dst)
                    && let Some(Val::Inst(class, _)) = self.val(*obj)
                    && let Some(c) = self.contracts
                {
                    let class = ContractClass::with_qualname(self.cx.project, class.clone());
                    let (fqn, qualname) = class.member(attr);
                    if let Some(produced) = c.readonly_producer(&fqn, &qualname) {
                        self.seed_protected(*dst, fqn, produced, span);
                    }
                }
                self.property_read(bb, index, Some(*dst), *obj, attr, span);
            }
            InstKind::Compare {
                op: CompareOpKind::Is | CompareOpKind::IsNot,
                lhs,
                rhs,
                ..
            } => {
                self.sentinel_test(*lhs, *rhs, span);
                self.sentinel_test(*rhs, *lhs, span);
            }
            InstKind::SubscriptLoad {
                dst,
                obj,
                index,
                key_const,
                is_slice,
                ..
            } => {
                // `obj.__dict__["attr"]`, `obj.__dict__[KEY]`, or a key heki cannot read.
                if let Some(owner) = self.dict_of.get(obj).cloned() {
                    match self.key_of(key_const.as_deref(), *index) {
                        Some(k) => self.typed_read(owner, &k, ReadKind::DictDirect, span),
                        None => self.computed_read(&owner, ReadKind::DictDirect, span),
                    }
                }
                // Reading a missing key of a `defaultdict` inserts it.
                if self.opt_in.iterations
                    && !is_slice
                    && !crate::consumption::is_unpacking(self.shape, *index, span)
                    && matches!(self.val(*obj), Some(Val::Inst(c, _)) if c == "collections.defaultdict")
                    && !self.key_present(bb, index_in_block, *obj, *index)
                {
                    self.container_change(*obj, ContainerChange::Resizes, span);
                }
                if let Some(symbol) = self.subscript_symbol(self.val(*obj)) {
                    let passed = Passed {
                        args: std::slice::from_ref(index),
                        ..Passed::NOTHING
                    };
                    self.external_call(
                        (bb, span),
                        symbol.clone(),
                        passed,
                        false,
                        true,
                        Runner::Caller,
                    );
                    self.note_returned_realloc(&symbol, Some(*dst), std::slice::from_ref(index));
                }
            }
            // `obj.__dict__ |= other` updates the namespace in place, whatever the result is
            // stored to.
            InstKind::BinOp {
                op: BinOpKind::BitOr,
                lhs,
                rhs,
                in_place: true,
                ..
            } if self.dict_of.contains_key(lhs) => {
                let method = BinOpKind::BitOr.in_place_method();
                self.container_method(*lhs, method, (std::slice::from_ref(rhs), &[]), true, span);
            }
            InstKind::BinOp {
                dst,
                op,
                lhs,
                in_place: true,
                ..
            } if self.has_in_place_operator(*lhs, *op) => {
                let (method, key) = (op.in_place_method(), (None, EntryKey::Written));
                if self.changes_in_place(*dst, *lhs, *op) {
                    self.container_mut(*lhs, method, false, None, key, span);
                } else {
                    // `self.imports |= other` stores the instance back to the attribute, whose
                    // store is the attribute's write, after changing its items.
                    self.instance_items_change(*lhs, method, false, key, span);
                }
                // `self.items |= other` changes the container before storing it back.
                self.container_change(*lhs, ContainerChange::Resizes, span);
            }
            // `os.environ |= d`: the in-place operator of a container outside the project
            // changes its entries; the store back binds the name again.
            InstKind::BinOp {
                op,
                lhs,
                in_place: true,
                ..
            } if self.outside_holder(*lhs).is_some() => {
                let key = (None, EntryKey::Written);
                self.container_mut(*lhs, op.in_place_method(), false, None, key, span);
            }
            // A value stored in a module global or a closure variable outlives the call.
            InstKind::StoreGlobal { name, value } => {
                self.note_escape(*value);
                self.bind_global(name, span);
            }
            InstKind::StoreDeref { name, value } => {
                self.note_escape(*value);
                self.change_cell(name, true, span);
            }
            InstKind::Delete {
                name, global: true, ..
            } => self.bind_global(name, span),
            InstKind::Delete {
                name,
                nonlocal: true,
                ..
            } => self.change_cell(name, true, span),
            InstKind::AttrStore { obj, attr, value } => {
                if self.may_change_before_store(*value) {
                    let owner = self.owner_of(*obj);
                    self.write_owner_attr(owner, attr, WriteKind::DirectAttr, span);
                } else {
                    self.write_attr(*obj, attr, WriteKind::DirectAttr, span);
                }
                self.note_escape(*value);
            }
            InstKind::AttrDelete { obj, attr } => {
                if self.is_own_instance(self.self_vars.contains(obj), self.param_alias.get(obj)) {
                    self.summary.invalidates_cached.insert(attr.clone());
                }
                self.write_attr(*obj, attr, WriteKind::AttrDelete, span);
            }
            InstKind::SubscriptStore {
                obj,
                index,
                key_const,
                value,
                ..
            } => {
                self.subscript_write(*obj, key_const.as_deref(), *index, false, span);
                // A store under a key the container holds changes no iterator's step.
                if !self.key_present(bb, index_in_block, *obj, *index) {
                    self.container_change(*obj, ContainerChange::StoresItems, span);
                }
                self.note_escape(*value);
            }
            InstKind::SubscriptDelete {
                obj,
                index,
                key_const,
            } => {
                self.subscript_write(*obj, key_const.as_deref(), *index, true, span);
                self.container_change(*obj, ContainerChange::Resizes, span);
            }
            InstKind::MethodCall {
                dst,
                recv,
                method,
                args,
                kwargs,
                is_awaited,
                star_from,
                ..
            } => {
                if crate::callgraph::is_private_name(method) {
                    self.summary.private_calls.insert(method.clone());
                }
                let callee = self.method_callee(*recv, method);
                self.unresolved_access(method, Access::Call, *recv, span);
                // `obj.prop(...)` reads the property and calls the value read, which binds no
                // receiver and changes no container `obj` is.
                let calls_property = self.cx.calls_property(self.val(*recv), method);
                if calls_property {
                    self.property_read(bb, index, None, *recv, method, span);
                }
                // A container method changes its receiver in place, unless the receiver's
                // class defines the method itself: then what that method does is in its
                // summary (`Stats.clear()` may change nothing).
                let changes_recv = !calls_property && !matches!(callee, Callee::Project(..));
                let handed = self.unbound_receiver(*recv, args, *star_from);
                let changed = handed.filter(|_| changes_recv);
                if let Some((obj, obj_args)) = changed
                    && container_mutator(method)
                {
                    let listed = star_from.is_none();
                    self.container_method(obj, method, (obj_args, kwargs), listed, span);
                    for a in obj_args {
                        if matches!(method.as_str(), "append" | "insert" | "add" | "setdefault") {
                            self.note_escape(*a);
                        }
                    }
                }
                if let Some((obj, _)) = changed
                    && let Some(change) = iterations::method_change(method)
                {
                    self.container_change(obj, change, span);
                }
                // `obj.__dict__.get("attr"[, default])`, `.pop(key)`, `.setdefault(key, v)` and
                // `.popitem()` return a value of the namespace: a read of that key, or of a name
                // heki cannot read. A change whose entry the function drops reads nothing:
                // `obj.__dict__.pop("prop", None)` only invalidates.
                let returns_entry = match method.as_str() {
                    "get" | "__getitem__" => true,
                    "pop" | "setdefault" | "popitem" => !self.shape.readers(*dst).is_empty(),
                    _ => false,
                };
                if returns_entry
                    && let Some((obj, obj_args)) = handed
                    && let Some(owner) = self.dict_of.get(&obj).cloned()
                {
                    let key = match method.as_str() {
                        "popitem" => None,
                        _ => obj_args.first().and_then(|a| self.resolved_str(*a)),
                    };
                    match key {
                        Some(k) => self.typed_read(owner, &k, ReadKind::DictDirect, span),
                        None => self.computed_read(&owner, ReadKind::DictDirect, span),
                    }
                }
                let (recv_origin, recv_is_self) = match calls_property {
                    true => (None, false),
                    false => {
                        let (origin, is_self) = self.receiver(*recv, bb);
                        (Some(origin), is_self)
                    }
                };
                let constructs = self.construction(kind);
                let held = match (calls_property, &callee) {
                    (true, _) | (false, Callee::Unresolved | Callee::TooMany(_)) => {
                        HeldKeywords::default()
                    }
                    (false, _) => self.cx.method_keywords(self.val(*recv), method),
                };
                let call = Call {
                    dst: Some(*dst),
                    value: None,
                    recv_var: recv_origin.as_ref().map(|_| *recv),
                    recv: recv_origin,
                    args,
                    kwargs,
                    star_from: *star_from,
                    args_at: Some(0),
                    is_awaited: *is_awaited,
                    recv_is_self,
                    constructs,
                    per_item: None,
                    held: &held,
                    span,
                    member: None,
                    method: Some(method),
                };
                self.deep_copy(&callee, call.passed(), span);
                // A member of one of several objects (`_http.get(url)`), or a method of an
                // instance of one of several classes: each object's or class's.
                let alternatives = match (&callee, self.val(*recv)) {
                    (Callee::Unresolved, Some(recv_val)) if !calls_property => {
                        let other = self.may_hold_unstored(*recv);
                        self.cx.alternative_method_callees(recv_val, method, other)
                    }
                    _ => None,
                };
                match alternatives {
                    Some(alternatives) => {
                        let facts = self.guards.facts_at(&self.guard_inputs(), bb);
                        let alternatives = self.held_alternatives(alternatives, *recv, &facts);
                        self.one_of_calls((bb, index), method, alternatives, &call);
                    }
                    None => self.call_inst((bb, index), method, callee, &call),
                }
            }
            InstKind::Call {
                dst,
                callee_var,
                callee,
                args,
                kwargs,
                is_awaited,
                star_from,
            } => {
                // A non-inlined comprehension iterates its first argument.
                if callee_var.is_none()
                    && let Some(id) = callee
                        .strip_prefix("__comp_")
                        .and_then(|n| n.parse::<u32>().ok())
                    && let Some(iterable) = args.first()
                {
                    self.child_iteration(bb, FunctionId(id), *iterable, span);
                }
                // `getattr(obj, "prop")` runs the getters `obj.prop` runs. The call keeps its
                // own result, which `getattr` gives as `obj.prop` does.
                if let Some(read) = self.attr_read(kind).filter(|r| r.by_getattr) {
                    self.property_read(bb, index, None, read.obj, &read.attr, span);
                }
                let parts = CallParts {
                    kind,
                    dst,
                    callee,
                    args,
                    kwargs,
                    star_from,
                    is_awaited,
                    span,
                };
                match callee_var.and_then(|v| self.value_alternatives(v)) {
                    Some(alternatives) => {
                        self.alternative_calls.insert((bb, index));
                        for alternative in alternatives {
                            self.call_value((bb, index), &Some(alternative), &parts);
                        }
                        // Each alternative recorded its own targets: no one of them is the call's.
                        self.callees.insert((bb, index), Callee::Unresolved);
                        self.held_calls_complete.insert((bb, index), false);
                    }
                    None => self.call_value((bb, index), callee_var, &parts),
                }
            }
            // A generator expression's body runs where it is consumed — almost always
            // immediately in the creating frame (`sum(f(x) for x in xs)`).
            InstKind::MakeGenExpr {
                dst,
                func_id: Some(id),
                outer_iter,
                ..
            } => {
                // Creating it iterates the outermost iterable at once.
                self.child_iteration(bb, *id, *outer_iter, span);
                let target = self.child_callee(*id);
                let call = Call {
                    dst: Some(*dst),
                    value: None,
                    recv: None,
                    recv_var: None,
                    args: &[],
                    kwargs: &[],
                    star_from: None,
                    args_at: Some(0),
                    is_awaited: false,
                    recv_is_self: false,
                    constructs: None,
                    per_item: None,
                    held: HeldKeywords::NONE,
                    span,
                    member: None,
                    method: None,
                };
                self.call(bb, &target, &call);
            }
            // A comprehension scope's `.0` is the iterator its creator built, where the
            // iteration starts (`child_iteration`).
            InstKind::MakeIter {
                iterable, is_async, ..
            } if self.f.var_name(*iterable) != Some(".0") => self.protocol_call(
                bb,
                *iterable,
                iteration_protocol(*is_async),
                false,
                span,
                true,
            ),
            InstKind::EnterWith {
                mgr,
                is_async: false,
                ..
            } => self.protocol_call(bb, *mgr, "__enter__", false, span, true),
            // Entering an async context manager awaits its `__aenter__` (a lock's acquisition).
            InstKind::EnterWith {
                mgr,
                is_async: true,
                ..
            } if self.opt_in.checkpoints => {
                self.protocol_call(bb, *mgr, "__aenter__", true, span, true);
            }
            _ => {}
        }
    }

    /// A call of `callee_var` (a variable holding the value called, or none for a name no value
    /// holds) at `(bb, index)`: a `functools.partial` object's callable, a bound method, or the
    /// value's targets.
    fn call_value(
        &mut self,
        (bb, index): Position,
        callee_var: &Option<VarId>,
        parts: &CallParts<'a>,
    ) {
        let CallParts {
            kind,
            dst,
            callee,
            args,
            kwargs,
            star_from,
            is_awaited,
            span,
        } = *parts;
        // `make = functools.partial(f, ...); make(...)` calls `f` here.
        let passed = Passed::written(args, kwargs, *star_from);
        if let Some(v) = callee_var.filter(|v| self.val(*v).is_none())
            && let Some(partial) = self
                .partial(v)
                .and_then(|p| p.called_with(passed.args, passed.kwargs, passed.star_from))
        {
            let (target, recv_var) = self.callable_callee(partial.callable);
            let complete = self.callable_targets_complete(partial.callable, &target);
            self.held_calls_complete.insert((bb, index), complete);
            let (recv, recv_is_self) = match recv_var {
                Some(r) => {
                    let (origin, is_self) = self.receiver(r, bb);
                    (Some(origin), is_self)
                }
                None => (None, false),
            };
            if self.references {
                // The callable the object holds is called here: its use there is a
                // call, not a reference.
                self.handed.extend(partial.calls.iter().copied());
            }
            let held = self.held_keywords(partial.callable);
            let call = Call {
                dst: Some(*dst),
                value: Some(partial.callable),
                recv,
                recv_var,
                args: &partial.args,
                kwargs: &partial.kwargs,
                star_from: partial.star_from,
                args_at: None,
                is_awaited: *is_awaited,
                recv_is_self,
                constructs: self.class_called(partial.callable),
                per_item: None,
                held: &held,
                span,
                member: None,
                method: None,
            };
            // A callable of one of several named objects (`partial(get, timeout=30)`, `get`
            // imported with a fallback) is each of them, as when the call names it.
            let alternatives = match (&target, recv_var, self.val(partial.callable)) {
                (Callee::Unresolved, None, Some(value)) => self.cx.alternative_callees(value),
                _ => None,
            };
            match alternatives {
                Some(alternatives) => {
                    let alternatives = alternatives.into_iter().map(|c| (c, false)).collect();
                    self.one_of_calls((bb, index), callee, alternatives, &call);
                }
                None => self.call_inst((bb, index), callee, target, &call),
            }
            return;
        }
        let callee_val = callee_var.and_then(|v| self.val(v));
        // `m = obj.method; m(...)` and `getattr(obj, "method")(...)` call a method of
        // the receiver, as `obj.method(...)` does.
        if callee_val.is_none()
            && let Some(held) = *callee_var
            && let Some((recv, method)) = self.bound_method(held)
        {
            let target = self.method_callee(recv, &method);
            let complete = self.callable_targets_complete(held, &target);
            self.held_calls_complete.insert((bb, index), complete);
            self.unresolved_access(&method, Access::Call, recv, span);
            let (recv_origin, recv_is_self) = self.receiver(recv, bb);
            let held = self.cx.method_keywords(self.val(recv), &method);
            let call = Call {
                dst: Some(*dst),
                value: *callee_var,
                recv: Some(recv_origin),
                recv_var: Some(recv),
                args,
                kwargs,
                star_from: *star_from,
                args_at: Some(0),
                is_awaited: *is_awaited,
                recv_is_self,
                constructs: None,
                per_item: None,
                held: &held,
                span,
                member: None,
                method: None,
            };
            self.call_inst((bb, index), &method, target, &call);
            return;
        }
        // A partial object read here (`TABLE[kind](x)`) calls its callable.
        let partial = match (callee_val, callee_var) {
            (None, Some(v)) => self.typed_partial(*v),
            _ => None,
        };
        let callable = callee_val.or(partial.as_ref().map(|p| &p.callable));
        let held = match &partial {
            Some(p) => p.keywords.clone(),
            None => self.cx.called_keywords(callable),
        };
        let target = match (callee_var, &partial) {
            (Some(_), Some(p)) => {
                let named = |c: &str| self.cx.call_targets(Some(Recv::Ref(c)));
                (self.cx).partial_targets(&p.names, p.held, &p.keywords, named)
            }
            (Some(_), None) => self.cx.resolve_call(callable),
            // Non-inlined comprehension (Python 3.11, `__comp_<function id>`) runs
            // immediately.
            (None, _) => callee
                .strip_prefix("__comp_")
                .and_then(|n| n.parse::<u32>().ok())
                .map_or(Callee::Unresolved, |id| self.child_callee(FunctionId(id))),
        };
        // One of several library functions or classes (`{"a": len, "b": sorted}[key](x)`) is
        // each of them: a call of a join no single callee covers runs one of its alternatives.
        let alternatives = match (&target, callable, &partial) {
            (Callee::Unresolved, Some(value), None) => self.cx.alternative_callees(value),
            _ => None,
        };
        if partial.is_some() {
            let complete = self.cx.call_targets_complete(callable, &target)
                && !self.cx.of_unknown_construction(callable);
            self.held_calls_complete.insert((bb, index), complete);
        }
        let constructs = self.construction(kind);
        let call = Call {
            dst: Some(*dst),
            value: *callee_var,
            recv: None,
            recv_var: None,
            args,
            kwargs,
            star_from: *star_from,
            args_at: Some(0),
            is_awaited: *is_awaited,
            recv_is_self: false,
            constructs,
            per_item: None,
            held: &held,
            span,
            member: None,
            method: None,
        };
        self.deep_copy(&target, call.passed(), span);
        match alternatives {
            Some(alternatives) => {
                let alternatives = alternatives.into_iter().map(|c| (c, false)).collect();
                self.one_of_calls((bb, index), callee, alternatives, &call);
            }
            None => self.call_inst((bb, index), callee, target, &call),
        }
    }

    /// The call at `(bb, index)` of a value that is one of several named objects, or of a method
    /// of an instance of one of several classes, no one callee covers, by the targets of each
    /// (`TypeCtx::alternative_callees`, `TypeCtx::alternative_method_callees`) the call can take
    /// ([`Self::callable_alternatives`]): each target's sites are the call's, none complete, each
    /// marked with the target it is of ([`CallSite::one_of`]). A method one class of a union
    /// runs is called on an instance of that class (`Call::member`).
    fn one_of_calls(
        &mut self,
        (bb, index): Position,
        name: &str,
        alternatives: Vec<(Alternative, bool)>,
        call: &Call<'_>,
    ) {
        self.alternative_calls.insert((bb, index));
        let alternatives = self.callable_alternatives(alternatives, call);
        if !(alternatives.iter()).any(|(a, _)| matches!(a.callee, Callee::Project(..))) {
            self.called_by_declaration(name, call);
        }
        // A target is left out only beside a target that runs (`Self::held_alternatives`): not
        // once the call can take none of those.
        let runs = (alternatives.iter()).any(|(a, out)| !out && a.callee != Callee::Unresolved);
        let of = u16::try_from(alternatives.len()).unwrap_or(u16::MAX);
        for (at, (alternative, left_out)) in (0..=u16::MAX).zip(alternatives) {
            let Alternative { callee, member, .. } = alternative;
            let on_member = member.as_ref().map(|member| Call {
                member: Some(member),
                ..call.clone()
            });
            let before = self.sites.len();
            self.one_of = Some(crate::OneOfTarget { at, of });
            self.left_out = left_out && runs;
            self.call_inst(
                (bb, index),
                name,
                callee,
                on_member.as_ref().unwrap_or(call),
            );
            self.one_of = None;
            self.left_out = false;
            // The call's own sites, not those of a callable it hands on.
            for site in &mut self.sites[before..] {
                if site.runs_targets_here() && site.handed_callable.is_none() {
                    site.one_of = Some(crate::OneOfTarget { at, of });
                }
            }
        }
        // Each alternative recorded its own targets: no one of them is the call's.
        self.callees.insert((bb, index), Callee::Unresolved);
        self.held_calls_complete.insert((bb, index), false);
    }

    /// The targets of a method call on `recv` running one of several, each with the classes
    /// whose method it is (`TypeCtx::alternative_method_callees`), as the tests `facts` the
    /// call's block establishes decide them, each with whether the call leaves it out
    /// ([`CallSite::left_out`]). A target whose stores passed a test ([`Self::binding_guards`])
    /// runs where the block establishes the test and is none of the call's where the block makes
    /// it fail. A library target whose stores' tests the block neither establishes nor rules out
    /// is left out while another target runs. Tests that would rule out every target decide none.
    fn held_alternatives(
        &self,
        alternatives: Vec<Alternative>,
        recv: VarId,
        facts: &[InputGuard],
    ) -> Vec<(Alternative, bool)> {
        let fails = |t: &InputGuard| {
            (facts.iter()).any(|g| g.subject == t.subject && g.test == t.test && g.holds != t.holds)
        };
        let held = |callee: &Callee, classes: &[String]| {
            let bound = self.binding_guards(recv, classes);
            if bound.iter().any(fails) {
                TargetHeld::RuledOut
            } else if bound.iter().all(|t| facts.contains(t))
                || !matches!(callee, Callee::External(_))
            {
                TargetHeld::Runs
            } else {
                TargetHeld::LeftOut
            }
        };
        let decided: Vec<(Alternative, TargetHeld)> = (alternatives.into_iter())
            .map(|a| {
                let h = held(&a.callee, &a.classes);
                (a, h)
            })
            .collect();
        let resolved = |(a, _): &&(Alternative, TargetHeld)| a.callee != Callee::Unresolved;
        let every_out = decided
            .iter()
            .filter(resolved)
            .all(|(_, h)| *h == TargetHeld::RuledOut);
        let some_run = decided
            .iter()
            .filter(resolved)
            .any(|(_, h)| *h == TargetHeld::Runs);
        (decided.into_iter())
            .filter(|(_, h)| every_out || *h != TargetHeld::RuledOut)
            .map(|(c, h)| (c, h == TargetHeld::LeftOut && some_run))
            .collect()
    }

    /// The parameter and the attribute of it that `recv` reads (`self._file`), with the class of
    /// the parameter's object, when it is one: also through an item a target takes from a tuple
    /// display (`file, self._file = self._file, None`), which is the display's item.
    fn receiver_slot(&self, recv: VarId) -> Option<(u8, String, String)> {
        let shape = self.shape;
        let item = |inst: &Inst| {
            if let InstKind::SubscriptLoad {
                obj,
                index,
                is_slice: false,
                ..
            } = &inst.kind
                && let Some(InstKind::Const {
                    literal: ConstLiteral::Int(at),
                    ..
                }) = shape.inst(*index).map(|i| &i.kind)
                && let Some(InstKind::AllocBuiltin {
                    kind: BuiltinKind::Tuple | BuiltinKind::List,
                    elems,
                    ..
                }) = shape.inst(shape.copy_root(*obj)).map(|i| &i.kind)
                && crate::consumption::is_unpacking(shape, *index, inst.span)
                && shape.first_starred(shape.copy_root(*obj)).is_none()
            {
                return usize::try_from(*at)
                    .ok()
                    .and_then(|at| elems.get(at).copied());
            }
            None
        };
        let recv = shape
            .inst(shape.copy_root(recv))
            .and_then(item)
            .unwrap_or(recv);
        match self.param_slot_alias.get(&recv) {
            Some((param, Slot::Attr(attr))) => (self.f.params.get(usize::from(*param)))
                .filter(|p| !p.is_vararg && !p.is_kwarg)
                .and_then(|p| self.val(p.var))
                .and_then(|v| {
                    v.instance_classes()
                        .first()
                        .filter(|_| matches!(v, Val::Inst(..)))
                })
                .map(|holder| (*param, attr.clone(), holder.clone())),
            _ => None,
        }
    }

    /// The tests of the function's inputs under which the attribute of a parameter's object that
    /// `recv` reads (`self._file`) holds an instance of one of `classes`: the tests of another
    /// attribute of the same object, one only its constructor binds, that every store that may
    /// bind such an instance there has passed, so they hold wherever it is read. With
    /// `self._file = Path(p).open("rb")` stored only under `isinstance(self._input, PathLike)`,
    /// and `_input` bound in `__init__` alone, a method of the file runs only where that test
    /// holds.
    fn binding_guards(&self, recv: VarId, classes: &[String]) -> Vec<InputGuard> {
        let Some((param, attr, holder)) = self.receiver_slot(recv) else {
            return Vec::new();
        };
        let each: Vec<Rc<[InputGuard]>> = (classes.iter())
            .map(|c| self.bound_tests(&holder, &attr, c))
            .collect();
        let common = each.first().into_iter().flat_map(|first| first.iter());
        (common.filter(|g| each.iter().all(|tests| tests.contains(g))))
            .filter(|g| {
                (g.subject.attr.as_deref()).is_some_and(|a| !self.stored_attrs.contains(&a))
            })
            .map(|g| InputGuard {
                subject: GuardSubject {
                    param,
                    attr: g.subject.attr.clone(),
                },
                ..g.clone()
            })
            .collect()
    }

    /// The tests of the attributes of an instance of the project class `holder` (as parameter
    /// 0) that hold wherever its attribute `attr` holds an instance of `class`
    /// ([`Self::binding_guards`]): the tests of another attribute that only the constructor
    /// binds, of its identity with `None`, its class or its equality to literals, that hold at
    /// every store that may bind such an instance there, each one a method makes through
    /// `self`. Kept for the module ([`BindingTests::tests`]).
    fn bound_tests(&self, holder: &str, attr: &str, class: &str) -> Rc<[InputGuard]> {
        let key = (holder.to_owned(), attr.to_owned(), class.to_owned());
        let kept = self.cx.binding_tests.tests.borrow().get(&key).cloned();
        kept.unwrap_or_else(|| {
            let stable = |g: &InputGuard| {
                g.subject.param == 0
                    && lasts(&g.test)
                    && (g.subject.attr.as_deref())
                        .is_some_and(|b| b != attr && self.bound_once(holder, b))
            };
            let stores = self
                .module_bindings(holder, attr, Some(class))
                .unwrap_or_default();
            let at_stores = self.cx.binding_tests.at_stores.get();
            let mut common: Option<Vec<InputGuard>> = None;
            let binding =
                |s: &&&AttrBinding| (self.cx.project).may_be_instance(s.classes.as_deref(), class);
            for store in stores.iter().filter(binding) {
                let tests = at_stores.and_then(|t| t.get(&(store.function, store.block)));
                let tests: Vec<InputGuard> = (tests.into_iter().flatten())
                    .filter(|g| stable(g))
                    .cloned()
                    .collect();
                let kept = common.take().unwrap_or_else(|| tests.clone());
                common = Some(kept.into_iter().filter(|g| tests.contains(g)).collect());
                if common.as_ref().is_some_and(Vec::is_empty) {
                    break;
                }
            }
            let found: Rc<[InputGuard]> = common.unwrap_or_default().into();
            (self.cx.binding_tests.tests.borrow_mut()).insert(key, Rc::clone(&found));
            found
        })
    }

    /// Whether only the constructor (`__init__`, `__post_init__`) binds the attribute `attr` of
    /// an instance of the project class `holder`, kept for the module
    /// ([`BindingTests::bound_once`]).
    fn bound_once(&self, holder: &str, attr: &str) -> bool {
        let key = (holder.to_owned(), attr.to_owned());
        let kept = self.cx.binding_tests.bound_once.borrow().get(&key).copied();
        kept.unwrap_or_else(|| {
            let found = (self.module_bindings(holder, attr, None))
                .is_some_and(|stores| matches!(stores.as_slice(), [s] if s.init && !s.deletes));
            (self.cx.binding_tests.bound_once.borrow_mut()).insert(key, found);
            found
        })
    }

    /// Every binding or deletion of the attribute `attr` on an instance of the project class
    /// `holder`, when the module's methods of the classes of its family make each through
    /// `self` ([`ProjectDecls::attr_bound_in_module`], with `value` as it takes it): `None`
    /// where other code may bind it, a store or deletion of the module through another receiver
    /// that may be such an instance included.
    fn module_bindings(
        &self,
        holder: &str,
        attr: &str,
        value: Option<&str>,
    ) -> Option<Vec<&'a AttrBinding>> {
        let module = self.cx.module_name();
        let family = (self.cx.project).attr_bound_in_module(holder, attr, module, value)?;
        let stores = self.cx.binding_tests.stores.get();
        let names = [Some(attr.to_owned()), None];
        let mut out = Vec::new();
        for named in names.iter().filter_map(|n| stores.and_then(|s| s.get(n))) {
            let may_be_holder = |s: &AttrBinding| {
                (s.receiver.as_ref())
                    .is_none_or(|classes| classes.iter().any(|c| family.contains(c)))
            };
            if named.other.iter().any(may_be_holder) {
                return None;
            }
            out.extend(family.iter().filter_map(|c| named.own.get(c)).flatten());
        }
        Some(out)
    }

    /// A non-reentrant lock `kind` takes (`LockFacts::acquires`), with the guards on the
    /// function's inputs (the tests of state on every path to it are added once every
    /// acquisition is known, [`Self::lock_owner_tests`]).
    fn lock_acquired(&mut self, (bb, index): (BlockId, usize), kind: &InstKind, span: Span) {
        // A branch on a constant never takes the lock its dead side would.
        if !matches!(
            kind,
            InstKind::EnterWith { .. } | InstKind::MethodCall { .. }
        ) || !self.live.block(bb)
        {
            return;
        }
        let def = |v: VarId| self.defs.get(&v).copied();
        let class_of = |v: VarId| locks::lock_class(self.cx, self.f, &self.types, &def, v);
        let Some(LockStep::Acquire(var)) = locks::lock_step(self.cx, kind, &def, &class_of) else {
            return;
        };
        let (Some(class), Some(lock)) = (
            class_of(var),
            locks::obj_ref(self.cx, self.f, self.key, &self.types, &def, var),
        ) else {
            return;
        };
        let guards = self.guards.occurrence(&self.guard_inputs(), bb);
        self.lock_blocks.entry(lock.clone()).or_default().insert(bb);
        let every = self.takes_on_every_return.contains(&(bb, index));
        let acq = locks::own_acquisition(self.key, self.path, (class, span), guards, every);
        locks::add_acquisition(&mut self.summary.lock_facts_mut().acquires, lock, acq);
    }

    /// The locks the function gives back where its own acquisitions do not hold them
    /// (`LockFacts::gives_back`), which it then takes on no return.
    fn lock_gives_back(&mut self) {
        if !locks::calls_release(self.f) {
            return;
        }
        let def = |v| self.defs.get(&v).copied();
        let steps = locks::lock_steps(
            self.cx,
            self.f,
            self.key,
            &self.types,
            &def,
            &self.live,
            &|_| Vec::new(),
        );
        let given = locks::unheld_releases(self.shape, &steps);
        if given.is_empty() {
            return;
        }
        let facts = self.summary.lock_facts_mut();
        for lock in given {
            if let Some(acq) = facts.acquires.get_mut(&lock) {
                acq.on_every_return = false;
            }
            facts.gives_back.insert(lock);
        }
    }

    /// A module global or a closure variable `kind` binds or deletes (`LockFacts::rebinds`;
    /// the attributes of parameters are in `mutated_param_paths`).
    fn name_rebound(&mut self, kind: &InstKind) {
        if self.f.is_module_body {
            return;
        }
        let def = |v: VarId| self.defs.get(&v).copied();
        let name = locks::rebound_name(self.cx, self.f, self.key, &self.types, &def, kind);
        if let Some(name @ (ObjRef::Global(_) | ObjRef::Cell { .. })) = name {
            self.summary.lock_facts_mut().rebinds.insert(name);
        }
    }

    /// The tests of state on every path to each block a run reaches, over the edges it can
    /// take.
    fn state_tests(&self) -> &locks::BlockTests {
        self.state_tests.get_or_init(|| {
            let dom = heki_ir::DominatorTree::over(self.shape, |p, b| self.live.edge(p, b));
            let def = |v: VarId| self.defs.get(&v).copied();
            let resolve = |recv: VarId, method: &str| match self.method_callee(recv, method) {
                Callee::Project(keys, _) => keys,
                _ => Vec::new(),
            };
            let global = |name: &str| self.cx.global_fqn(name);
            locks::BlockTests::of(self.shape, dom, &def, &resolve, &global)
        })
    }

    /// An object `kind` uses one operation at a time (`EffectSummary::exclusive_uses`), unless
    /// the function holds a lock there.
    fn exclusive_use(&mut self, bb: BlockId, index: usize, kind: &InstKind, span: Span) {
        if !matches!(
            kind,
            InstKind::MethodCall { .. } | InstKind::MakeIter { is_async: true, .. }
        ) || !self.live.block(bb)
        {
            return;
        }
        let class_of = |v: VarId| one_at_a_time::instance_class(&self.types, v);
        let Some((obj, method, one)) = one_at_a_time::use_step(self.cx, kind, &class_of) else {
            return;
        };
        let def = |v: VarId| self.defs.get(&v).copied();
        let Some(obj) = locks::obj_ref(self.cx, self.f, self.key, &self.types, &def, obj) else {
            return;
        };
        if self.lock_held_at((bb, index)) {
            return;
        }
        let u = one_at_a_time::own_use(self.key, self.path, method, one, span);
        one_at_a_time::add_use(self.summary.exclusive_uses_mut(), obj, u);
    }

    /// The tests of state on every path to every acquisition of each lock
    /// (`LockAcquire::tests`).
    fn lock_owner_tests(&mut self) {
        if self.lock_blocks.is_empty() {
            return;
        }
        let blocks = std::mem::take(&mut self.lock_blocks);
        let tests = self.state_tests();
        let found: Vec<_> = blocks
            .into_iter()
            .map(|(lock, blocks)| {
                let t = tests
                    .common(&blocks)
                    .expect("a lock with acquiring blocks a run reaches");
                let owner = locks::owner_tests(&lock, t);
                (lock, owner)
            })
            .collect();
        let acquires = &mut self.summary.lock_facts_mut().acquires;
        for (lock, tests) in found {
            let acq = acquires
                .get_mut(&lock)
                .expect("a lock with acquiring blocks was taken");
            acq.tests = tests;
        }
    }

    /// The comprehension or generator expression `child` created here iterates `iterable`
    /// (its outermost one) at once, as its first clause does (`__iter__`, or `__aiter__` for an
    /// `async for`): [`Self::protocol_call`]. A later `async for` clause does not change how the
    /// first one starts. The creating instruction calls the child, which runs only its own code:
    /// what it tells of its targets is not of the iterable's `__iter__`.
    fn child_iteration(&mut self, bb: BlockId, child: FunctionId, iterable: VarId, span: Span) {
        let first_is_async = self
            .cx
            .ir()
            .function(child)
            .blocks
            .iter()
            .flat_map(|b| &b.insts)
            .find_map(|i| match i.kind {
                InstKind::MakeIter { is_async, .. } => Some(is_async),
                _ => None,
            });
        if let Some(is_async) = first_is_async {
            self.protocol_call(
                bb,
                iterable,
                iteration_protocol(is_async),
                false,
                span,
                false,
            );
        }
    }

    /// The special method `protocol` of the class of `value`, run by the statement at `span`
    /// (`__iter__`, `__aiter__` when a `for` loop, a comprehension, or a consuming call such as
    /// `list(...)` iterates it; `__enter__` when a `with` enters it): the catalog's entry for
    /// it is a call at `span` (`for row in session.query(User):` runs the query,
    /// `with fsspec.open(path):` opens the file; `__aenter__`, awaited, when an `async with`
    /// enters it). [`Self::implicit_calls_at`] follows a project class's `__enter__` and
    /// `__exit__`. Its iteration and asynchronous protocols are not followed. `own` as for
    /// [`Self::external_call`]. An open value ([`Val::Open`]) is read as the value it holds, which
    /// it may not be, so the call through it is not complete.
    fn protocol_call(
        &mut self,
        bb: BlockId,
        value: VarId,
        protocol: &str,
        is_awaited: bool,
        span: Span,
        own: bool,
    ) {
        let Some(val) = self.val(value) else {
            return;
        };
        let open = matches!(val, Val::Open(_));
        let Val::Inst(class, _) = val.closed() else {
            return;
        };
        if class.starts_with("builtins.") || self.cx.project.is_project_class(class) {
            return;
        }
        let symbol = format!("{class}.{protocol}");
        if self.cx.catalog(&symbol).is_some() {
            self.external_call(
                (bb, span),
                symbol,
                Passed::NOTHING,
                is_awaited,
                own && !open,
                Runner::Caller,
            );
        }
    }

    /// What taking the next item of a `for` loop or a comprehension (`kind`) runs where
    /// iterating reads subscripts ([`TypeCtx::may_iterate_by_subscript`]): `Sequence.__iter__`
    /// yields `self[0]`, `self[1]`, ..., each what `__getitem__` of the iterated object gives.
    fn item_by_subscript(&self, kind: &InstKind) -> Option<heki_ir::SpecialMethods> {
        if let InstKind::IterNext {
            iter,
            is_async: false,
            ..
        } = kind
            && let Some(InstKind::MakeIter { iterable, .. }) =
                self.shape.inst(*iter).map(|i| &i.kind)
            && self.cx.may_iterate_by_subscript(self.val(*iterable))
        {
            return Some(heki_ir::SpecialMethods {
                value: *iterable,
                methods: &["__getitem__"],
                item_methods: &[],
                keyed: false,
            });
        }
        None
    }

    /// The methods instruction `kind` (`None` for the block's end) runs on its operands and
    /// the values a getter reads. An iterable's item keeps the iterable's provenance.
    fn implicit_calls_at(
        &mut self,
        bb: BlockId,
        kind: Option<&InstKind>,
        methods: impl IntoIterator<Item = ImplicitMethod>,
        span: Span,
    ) -> Vec<ImplicitCall> {
        // `a, b = x` and `case [a, b]:` are lowered to subscripts of `x`, but Python iterates
        // `x`, which runs `__getitem__` only where iterating reads subscripts.
        if let Some(InstKind::SubscriptLoad { obj, index, .. }) = kind
            && resolver::subscript_read(self.shape, *obj, *index, span) == SubscriptRead::Iterated
            && !self.cx.may_iterate_by_subscript(self.val(*obj))
        {
            return Vec::new();
        }
        let args = special_method_args(kind);
        let value = kind.and_then(InstKind::dst);
        let mut calls = Vec::new();
        for method in methods {
            match method {
                ImplicitMethod::Getter {
                    callee,
                    receiver,
                    gives,
                    is_awaited,
                    callback,
                    key,
                } => {
                    let (recv, recv_var) = self.getter_receiver(bb, receiver);
                    calls.push(ImplicitCall {
                        getter: Some(CallbackBinding::Getter {
                            on_argument: recv_var.is_some(),
                        }),
                        gives,
                        value,
                        at: self.pos,
                        callee,
                        is_awaited,
                        callback,
                        recv,
                        recv_var,
                        args: Some(Vec::new()),
                        key,
                        span,
                    });
                }
                ImplicitMethod::Special(s) => {
                    let Some(val) = self.val(s.value) else {
                        continue;
                    };
                    // `obj[k]` is what `obj.__getitem__(k)` returns, and so is the next item
                    // iterating `obj` by subscripts takes.
                    let gives = matches!(kind, Some(InstKind::SubscriptLoad { obj, .. }) if *obj == s.value)
                        || matches!(kind, Some(InstKind::IterNext { .. }));
                    let gives = gives.then_some(ReturnStep::ITSELF);
                    let callees = self.cx.special_method_targets(val, s.methods);
                    if callees.is_empty() {
                        self.declared_call(s.value, s.methods, span, Declared::Special);
                    }
                    for callee in callees {
                        calls.push(ImplicitCall {
                            getter: None,
                            gives,
                            value,
                            at: self.pos,
                            callee,
                            is_awaited: false,
                            callback: None,
                            recv: self.receiver(s.value, bb),
                            recv_var: Some(s.value),
                            args: args.clone(),
                            key: None,
                            span,
                        });
                    }
                }
            }
        }
        calls
    }

    /// Makes the calls [`Self::implicit_calls_at`] chose, each binding its receiver and
    /// passing its arguments, or arguments of unknown value.
    fn make_implicit_calls(&mut self, calls: Vec<ImplicitCall>) {
        for c in calls {
            self.pos = c.at;
            // Resolving a getter or its caller does not establish which implementation
            // of the item's method runs. A project subclass can override a library's.
            if let Callee::External(symbol) = c.callee {
                let first = self.sites.len();
                let runner = c
                    .callback
                    .as_deref()
                    .map_or(Runner::Caller, GetterRun::runner);
                self.external_call(
                    (c.at.0, c.span),
                    symbol,
                    Passed::NOTHING,
                    c.is_awaited,
                    false,
                    runner,
                );
                if let Some(callback) = c.callback {
                    Self::getter_run(&mut self.sites[first..], *callback, c.recv_var);
                }
                continue;
            }
            let key = c.key.map(PassedItems::key);
            let call = Call {
                dst: None,
                value: None,
                recv: Some(c.recv.0),
                recv_var: c.recv_var,
                args: c.args.as_deref().unwrap_or(&[]),
                kwargs: &[],
                star_from: c.args.is_none().then_some(0),
                args_at: None,
                is_awaited: c.is_awaited,
                recv_is_self: c.recv.1,
                constructs: None,
                per_item: key.as_ref(),
                held: HeldKeywords::NONE,
                span: c.span,
                member: None,
                method: None,
            };
            let made = self.call(c.at.0, &c.callee, &call);
            // No site when every callee runs on a worker (an offloading decorator on the
            // method) or none resolves: there is no result to give.
            if let Some((site, _)) = made {
                if let Some(callback) = c.callback {
                    Self::getter_run(&mut self.sites[site..], *callback, c.recv_var);
                } else {
                    if let Some(binding) = c.getter {
                        self.sites[site].handed_callable = Some(HandedCallable {
                            position: None,
                            binding,
                        });
                    }
                    self.give_result(site, c.gives, c.value);
                }
            }
        }
    }

    /// Records on the implicit site `at` that the instruction's value `value` is what the
    /// method gives of its result (`gives`), so the function returns the method's result where
    /// it returns that value, as it returns a call's result ([`CallSite::returned`]).
    fn give_result(&mut self, at: usize, gives: Option<ReturnStep>, value: Option<VarId>) {
        let returned = gives
            .zip(value)
            .and_then(|(gives, v)| Some(self.returned.get(&v)?.after(gives)));
        let flows = value
            .filter(|_| gives == Some(ReturnStep::ITSELF))
            .and_then(|v| self.returned_result_flows(v));
        let site = &mut self.sites[at];
        site.gives = gives;
        site.returned = returned;
        site.returned_flows = flows.map(Box::new);
    }

    fn getter_run(sites: &mut [CallSite], callback: GetterRun, receiver: Option<VarId>) {
        let Some(current) = sites.first_mut() else {
            return;
        };
        current.handed_callable = callback.position.map(|position| HandedCallable {
            position: Some(position),
            binding: CallbackBinding::Getter {
                on_argument: receiver.is_some() || callback.per_item.is_some(),
            },
        });
        current.per_item = callback.per_item.map(Box::new);
        if let Some(target) = callback.worker {
            run_on_worker(sites, target, false);
        } else {
            current.runner = Runner::PerItem;
        }
    }

    /// The catalog's `__getitem__` entry of the object `obj` names or is an instance of, when it
    /// carries effects: subscripting is the call (`numpy.r_[acc, x]` concatenates what the
    /// subscript lists), with the index as its one argument. An entry that only types the
    /// looked-up value is no call.
    fn subscript_symbol(&self, obj: Option<&Val>) -> Option<String> {
        let (Val::Ref(named) | Val::Inst(named, _)) = obj? else {
            return None;
        };
        if named.starts_with("builtins.") || self.cx.project.is_project_class(named) {
            return None;
        }
        let symbol = format!("{named}.__getitem__");
        self.cx
            .catalog(&symbol)
            .is_some_and(|entry| !entry.effects.is_empty())
            .then_some(symbol)
    }

    /// The origin of a receiver bound to a method's first parameter, and whether it is the
    /// calling method's own `self`: `super()` binds the calling method's `self` (parameter 0).
    /// The receiver binds the parameter exactly (`ArgOrigin::binding`) at a call in `bb`.
    fn receiver(&self, recv: VarId, bb: BlockId) -> (ArgOrigin, bool) {
        self.bind_receiver(recv, bb, self.origin(recv))
    }

    fn bind_receiver(&self, recv: VarId, bb: BlockId, mut origin: ArgOrigin) -> (ArgOrigin, bool) {
        let mut binding = self.arg_binding(recv, self.loops_around(bb));
        let is_super = matches!(self.val(recv), Some(Val::Super(_)));
        // `super()` is the method's own `self`, found along the MRO past its class.
        if is_super {
            origin.param = Some((0, None));
            origin.may_params = 1;
            origin.change_rare(|rare| {
                rare.reach = rare.reach.join(Reach {
                    params: 1,
                    globals: false,
                });
            });
            binding.input = Some(GuardSubject {
                param: 0,
                attr: None,
            });
            binding.derived_params = 1;
        }
        origin.binding = Some(binding);
        (origin, is_super || self.self_vars.contains(&recv))
    }

    /// Reading `obj.attr` runs the property getters it resolves to: a project call binding the
    /// receiver, at the read, awaited when the read value is awaited directly (an `async`
    /// getter returns a coroutine). The read's own facts (`reads_self_attrs`, typed read
    /// sites) stay as they are.
    /// A read of `obj.attr` at `(bb, index)` that runs property getters: a call of them, whose
    /// result (`dst`) is a project call's result like any other (a generator a getter returns
    /// runs where the caller iterates it). Without `dst`, the read is the one a call of the
    /// property's value makes (`obj.prop(...)`), and the instruction's result is that call's.
    fn property_read(
        &mut self,
        bb: BlockId,
        index: usize,
        dst: Option<VarId>,
        obj: VarId,
        attr: &str,
        span: Span,
    ) {
        let callee = self.cx.resolve_attr_load(self.val(obj), attr);
        if matches!(callee, None | Some(Callee::TooMany(_))) {
            self.declared_call(obj, &[attr], span, Declared::Getter);
        }
        let Some(callee) = callee else {
            return;
        };
        let (recv, recv_is_self) = self.receiver(obj, bb);
        let is_awaited = dst.is_some_and(|dst| {
            self.uses.get(&dst).is_some_and(|uses| {
                uses.iter()
                    .any(|u| matches!(u, InstKind::Await { value, .. } if *value == dst))
            })
        });
        let call = Call {
            dst,
            value: None,
            recv: Some(recv),
            recv_var: Some(obj),
            args: &[],
            kwargs: &[],
            star_from: None,
            args_at: Some(0),
            is_awaited,
            recv_is_self,
            constructs: None,
            per_item: None,
            held: HeldKeywords::NONE,
            span,
            member: None,
            method: None,
        };
        match dst {
            Some(_) => self.call_inst((bb, index), attr, callee, &call),
            None => {
                self.call(bb, &callee, &call);
            }
        }
    }

    /// The receiver and method name of the bound method behind `var` ([`TypeCtx::held_method`]).
    ///
    /// [`TypeCtx::held_method`]: crate::TypeCtx::held_method
    fn bound_method(&self, var: VarId) -> Option<(VarId, String)> {
        self.held_callable(var).map(|m| (m.recv, m.name))
    }

    /// [`crate::TypeCtx::held_method`] in the function.
    fn held_callable(&self, var: VarId) -> Option<resolver::HeldMethod> {
        (self.cx).held_method(var, self.shape, &self.types, &|v| self.val(v))
    }

    /// What calling `var` calls, and the receiver a bound method binds (`obj.method`, a
    /// method alias, `getattr(obj, "method")`).
    fn callable_callee(&self, var: VarId) -> (Callee, Option<VarId>) {
        match self.bound_method(var) {
            Some((recv, method)) => (self.method_callee(recv, &method), Some(recv)),
            None => (self.cx.resolve_call(self.val(var)), None),
        }
    }

    /// What calling the member `name` of `var` calls when `var` holds a project module and
    /// every target is a function the module names there (directly, or held by a
    /// `functools.partial` global): not a class, whose initializer the call would run to
    /// construct an object, nor an object whose class's method would run.
    fn module_function(&self, var: VarId, name: &str) -> Option<Callee> {
        let Some(Val::Ref(module)) = self.val(var) else {
            return None;
        };
        self.cx.project.module(module)?;
        let callee = self.method_callee(var, name);
        let Callee::Project(keys, false) = &callee else {
            return None;
        };
        let function =
            |key: &FuncKey| (self.cx.project.function_decl(key)).is_some_and(|d| !d.is_method);
        keys.iter().all(function).then_some(callee)
    }

    /// Whether `callee`, what [`Self::callable_callee`] resolves calling `var` to, is every
    /// implementation that call can run ([`crate::TypeCtx::held_targets_complete`] for a bound
    /// method, [`crate::TypeCtx::call_site_targets_complete`] otherwise).
    fn callable_targets_complete(&self, var: VarId, callee: &Callee) -> bool {
        match self.held_callable(var) {
            Some(method) => (self.cx).held_targets_complete(&method, self.val(method.recv), callee),
            None => {
                let value = self.val(var);
                self.cx.call_site_targets_complete(value, callee)
                    && !self.cx.of_unknown_construction(value)
            }
        }
    }

    fn child_callee(&self, id: FunctionId) -> Callee {
        let child = self.cx.ir().function(id);
        Callee::Project(
            vec![FuncKey {
                module: self.key.module.clone(),
                qualname: func_qualname(child).to_owned(),
            }],
            false,
        )
    }

    /// The container of a literal lookup and the key to track, if any.
    /// An override may read any key or none, so it establishes neither a keyed read
    /// nor a read of the container as a whole.
    fn literal_lookup(
        &self,
        kind: &'a InstKind,
        filter_only: bool,
    ) -> Option<(VarId, Option<&'a str>)> {
        let (obj, key, method) = match kind {
            InstKind::SubscriptLoad {
                obj,
                key_const: Some(k),
                ..
            } => return Some((*obj, Some(k))),
            InstKind::Compare {
                op: CompareOpKind::In | CompareOpKind::NotIn,
                lhs,
                rhs,
                ..
            } => (*rhs, self.shape.str_const(*lhs)?, "__contains__"),
            InstKind::MethodCall {
                recv,
                method,
                args,
                star_from: None,
                ..
            } if method == "get" => (*recv, self.shape.str_const(*args.first()?)?, "get"),
            _ => return None,
        };
        let builtin = |c: &str| {
            // defaultdict inherits both get and membership from dict. Preserve
            // the key for filtering without upgrading a library read to exact.
            let usage = if filter_only && c == "collections.defaultdict" {
                BuiltinUse::KnownContainer {
                    by_name: method == "get",
                }
            } else {
                BuiltinUse::DictLookup
            };
            self.builtin_method_runs(c.to_owned(), method, usage)
        };
        // A value of unknown class may be a mapping whose lookup reads another key
        // (a case-insensitive one) or none.
        let keyed = self.types.get(&obj).is_some_and(|value| {
            let classes = value.instance_classes();
            !classes.is_empty() && classes.iter().all(|c| builtin(c))
        });
        Some((obj, keyed.then_some(key)))
    }

    fn record_self_read(&mut self, dst: VarId, attr: &str) {
        let uses = self.uses.get(&dst).map(Vec::as_slice).unwrap_or(&[]);
        let keys: Vec<Option<String>> = uses
            .iter()
            .map(|u| {
                self.literal_lookup(u, true)
                    .filter(|(obj, _)| *obj == dst)
                    .and_then(|(_, k)| k.map(str::to_owned))
            })
            .collect();
        if !keys.is_empty() && keys.iter().all(Option::is_some) {
            for k in keys {
                self.summary.reads_self_attrs.insert(AttrKeyPath {
                    attr: attr.to_owned(),
                    const_key: k,
                });
            }
        } else {
            self.summary.reads_self_attrs.insert(AttrKeyPath {
                attr: attr.to_owned(),
                const_key: None,
            });
        }
    }

    fn note_escape(&mut self, value: VarId) {
        if let Some((i, None)) = self.param_alias.get(&value) {
            self.summary.escapes_params |= 1u64 << i;
        }
    }

    /// A returned result of the quadratic reallocation `symbol` taking a parameter, as itself or
    /// in a display (`np.append(acc, x)`, `pd.concat([df, part])`): `reallocates_params`.
    fn note_returned_realloc(&mut self, symbol: &str, dst: Option<VarId>, args: &[VarId]) {
        let reallocates = self
            .cx
            .kb
            .lookup(symbol)
            .is_some_and(|e| e.effects.contains(&ExecEffectKind::QuadraticRealloc));
        if !reallocates || !dst.is_some_and(|d| self.returned.contains_key(&d)) {
            return;
        }
        for &arg in args {
            let held: Vec<VarId> = match self.defs.get(&arg).map(|i| &i.kind) {
                Some(InstKind::AllocBuiltin { elems, .. }) => elems.clone(),
                _ => vec![arg],
            };
            for v in held {
                if let Some((i, None)) = self.param_alias.get(&v) {
                    self.summary.reallocates_params |= 1u64 << i;
                }
            }
        }
    }

    /// A change below the attribute `attr` of parameter `i` (of the object `p.attr` holds).
    fn change_below_param_attr(&mut self, i: u8, attr: String, span: Span) {
        let bit = 1u64.checked_shl(u32::from(i)).unwrap_or(0);
        self.effect_point(raises::Targets {
            params: bit,
            params_below: bit,
            ..raises::Targets::default()
        });
        self.summary
            .changed_param_attrs
            .entry(i)
            .or_default()
            .insert(attr.clone());
        self.mutate_param(i, attr, span);
    }

    /// A change of the object `var` holds, when it may be one a parameter holds as an item or
    /// an element, or one below it ([`Self::element_paths`]); `of_entry`: a change of an entry
    /// as part of the container too, when it is one ([`Self::entry_params`]).
    fn change_param_element(&mut self, var: Option<VarId>, of_entry: bool, span: Span) {
        let Some(var) = var else { return };
        let paths = self.element_paths(var, ItemStep::Below, None);
        if of_entry {
            self.summary.entry_change_params |= self.entry_params(var, ItemStep::Below, &paths);
        }
        self.summary.indexed_element_params |= self.indexed_params(var, ItemStep::Below);
        for (i, path) in paths {
            self.change_below_param_attr(i, path, span);
        }
    }

    /// An outliving effect at the instruction in view ([`raises::MayRaise::around`]).
    fn effect_point(&mut self, targets: raises::Targets) {
        if self.opt_in.raises && self.opt_in.raise_effects {
            self.effect_points.push((self.pos, targets));
        }
    }

    /// [`Self::effect_point`] of a change of an attribute of `self`.
    fn self_attr_effect(&mut self, attr: &str) {
        let mut targets = raises::Targets {
            params: 1,
            ..raises::Targets::default()
        };
        targets.add_self_attr(attr);
        self.effect_point(targets);
    }

    /// The function's own change, at `span`, of parameter `i` at `path`.
    fn mutate_param(&mut self, i: u8, path: String, span: Span) {
        self.mutate_param_keyed(i, path, None, span);
    }

    /// [`Self::mutate_param`]; `key`: the constant key of the item a change of the parameter
    /// itself stores or removes ([`EffectSummary::param_store_keys`]).
    fn mutate_param_keyed(&mut self, i: u8, path: String, key: Option<&str>, span: Span) {
        let memo = self.memo_fills.contains(&self.pos);
        self.effect_point(raises::Targets {
            params: 1u64.checked_shl(u32::from(i)).unwrap_or(0),
            ..raises::Targets::default()
        });
        let keys =
            (self.ownership && path.is_empty()).then(|| BTreeSet::from([key.map(str::to_owned)]));
        (self.summary).note_keyed_param_change(i, path, memo, keys.as_ref());
        self.summary
            .param_change_sites
            .entry(i)
            .or_default()
            .insert(span);
    }

    /// Record a typed write of `attr` on the object `obj`; its construction is answered once the
    /// function is visited.
    fn typed_site(
        &mut self,
        class: String,
        attr: &str,
        key: (Option<String>, EntryKey),
        kind: WriteKind,
        span: Span,
        obj: Written,
    ) {
        let (key, key_from) = key;
        // `MUT208`: a write to a contract target of an object that existed before the call,
        // unless it is the class's own initialization of `self`.
        let reach = obj.reach;
        if let (Some(c), Some(events)) = (self.contracts, self.events.as_mut())
            && reach.any()
        {
            let initializer = invalidation::is_initializer(self.key);
            let own_init = invalidation::builds_written_object(initializer, reach, obj.params);
            // The class and its project bases: a target class covers its subclasses.
            let mask = c.target_of(&ContractClass::lineage(self.cx.project, &class), attr);
            let mut exempt = 0;
            if mask != 0 {
                let key = self.key;
                let overriding =
                    (self.summary.override_roles.as_deref()).map_or(0, |roles| roles.exempt_writer);
                exempt = mask
                    & *self.exempt.get_or_insert_with(|| {
                        c.exempt_writer(&key.fqn(), &key.qualname) | overriding
                    });
            }
            if mask != 0 && !own_init {
                events.writes.push((
                    self.pos.0,
                    self.pos.1,
                    FlowWrite {
                        contracts: mask & !exempt,
                        exempt,
                        class_qualname: class.clone(),
                        attr: attr.to_owned(),
                        kind,
                        span,
                        reach,
                        obj_params: obj.params,
                        flow: SiteFlow::default(),
                    },
                ));
            }
        }
        let through_protocol = self.contracts.is_some_and(|c| c.write_protocols())
            && obj.holder.and_then(|v| self.val(v)).is_some_and(
                |v| matches!(v, Val::Inst(p, _) if self.cx.project.protocol_declares(p, attr)),
            );
        if self.opt_in.guarded {
            self.typed_write_at.push((span, self.pos));
        }
        let site = TypedFieldWriteSite {
            class_qualname: class,
            attr: attr.to_owned(),
            kind,
            place: Place::new(self.path, span),
            via_chain: Vec::new(),
            obj_params: obj.params,
            fresh: obj.fresh,
            key,
            construction: Construction::No,
            contexts: 0,
            through_protocol,
            key_from,
            passed: false,
        };
        // A site waiting for its answer joins the summary once the function is visited.
        let changing = (!kind.rebinds()).then_some(attr);
        if let Some(query) = obj.holder.and_then(|h| self.ask(h, changing)) {
            self.pending_sites.push(PendingSite {
                site,
                query,
                rebinds: kind.rebinds(),
            });
            return;
        }
        self.summary.typed_field_write_sites.insert(site);
    }

    /// Read of attribute `attr` on the object `owner`, when it has a project class or is the
    /// class object of one (`Model.KIND`, `cls.KIND`, `kind.KIND` of a `kind: type[Model]`).
    fn typed_read(&mut self, owner: Owner, attr: &str, kind: ReadKind, span: Span) {
        let project = self.cx.project;
        // A read through classes heki guessed is one of those that may have the name; when none
        // can, heki cannot tell the object's class. A declared class keeps the read: the
        // declaration states what the object is.
        let guessed = owner.guessed && !owner.typed_classes.is_empty();
        let typed_classes: Vec<String> = (owner.typed_classes.into_iter())
            .filter(|c| !guessed || project.may_have_attr(c, attr))
            .collect();
        let no_candidate = guessed && typed_classes.is_empty();
        if no_candidate
            || owner
                .var
                .map_or(owner.unknown_class, |v| self.unknown_class(v))
        {
            self.unresolved_access_site(attr, Access::Read(kind), owner.var, span);
        }
        if let Some(var) = owner.var
            && let Some((module, true)) = self.named_holder(var)
        {
            let module = module.to_owned();
            self.namespace_access(&module, attr, AccessKind::NamespaceRead(Some(kind)), span);
        }
        // A read through a protocol declaring the attribute is one of every class implementing
        // it; the read contracts judge it by the protocol, the type the code reads it through.
        let protocol = match owner.value.as_deref() {
            Some(Val::Inst(c, _)) => project.is_protocol(c).then(|| c.clone()),
            _ => owner.var.and_then(|v| self.typed_protocol(v)),
        }
        .filter(|p| project.protocol_declares(p, attr));
        let held = (owner.var.and_then(|v| self.val(v))).or(owner.value.as_deref());
        let candidate = matches!(held, Some(Val::Open(_)));
        let class_object = held
            .and_then(|v| v.closed().class_object(project))
            .map(str::to_owned);
        // A class object typed `type[P]` reads the attribute of the class implementing `P` it
        // is, judged by `P` as a read through an instance of `P` is (an instance's classes
        // hold `P` already).
        let implemented = (protocol.clone()).filter(|_| class_object.is_some());
        let classes = typed_classes.into_iter().map(|c| (c, false));
        let class_objects = class_object.into_iter().chain(implemented.clone());
        for (class, class_object) in classes.chain(class_objects.map(|c| (c, true))) {
            let through_protocol = protocol.as_ref().is_some_and(|p| *p != class);
            let implementer_class = implemented.as_ref() == Some(&class);
            self.summary
                .typed_field_read_sites
                .insert(TypedFieldReadSite {
                    class_qualname: class,
                    attr: attr.to_owned(),
                    kind,
                    obj_params: owner.may_params,
                    span,
                    through_protocol,
                    class_object,
                    implementer_class,
                    candidate,
                });
        }
    }

    /// Record a read under a name heki cannot read on `owner`'s object ([`ComputedRead`]), when
    /// an effect boundary judges such reads: one per project class it may be an instance or the
    /// class object of, and one for an object of unknown class. An object of another known class
    /// has none of theirs.
    fn computed_read(&mut self, owner: &Owner, kind: ReadKind, span: Span) {
        if !self.contracts.is_some_and(|c| c.computed_reads()) {
            return;
        }
        let class_object = (owner.var.and_then(|v| self.val(v)))
            .or(owner.value.as_deref())
            .and_then(|v| v.closed().class_object(self.cx.project))
            .map(str::to_owned);
        let classes = (owner.typed_classes.iter().cloned())
            .chain(class_object)
            .map(Some)
            .chain(owner.unknown_class.then_some(None));
        let reads: Vec<ComputedRead> = classes
            .map(|class| ComputedRead {
                class,
                kind,
                span,
                obj_params: owner.may_params,
            })
            .collect();
        if !reads.is_empty() {
            (self.summary.computed_reads.get_or_insert_with(Box::default)).extend(reads);
        }
    }

    /// A read of every attribute through the namespace of an object (`obj.__dict__`,
    /// `vars(obj)`) that `kind` uses whole: anything but a read or write of one key (judged
    /// where it is made), an alias, an `in` test, or iterating its keys (in a loop or as the
    /// outermost iterable of a comprehension).
    fn namespace_read(&mut self, kind: &InstKind, span: Span) {
        if self.dict_of.is_empty() {
            return;
        }
        let keyed = match kind {
            InstKind::Copy { .. }
            | InstKind::MakeIter { .. }
            | InstKind::Compare {
                op: CompareOpKind::In | CompareOpKind::NotIn,
                ..
            } => return,
            InstKind::SubscriptLoad { obj, .. }
            | InstKind::SubscriptStore { obj, .. }
            | InstKind::SubscriptDelete { obj, .. } => Some(*obj),
            // Whether stored in a variable or a member, the getter records its
            // own reads, just as for a literal subscript.
            InstKind::Call { dst, .. } | InstKind::MethodCall { dst, .. }
                if self.getter_items.contains_key(dst) =>
            {
                self.getter_items.get(dst).copied()
            }
            InstKind::MethodCall { recv, method, .. }
                if matches!(
                    method.as_str(),
                    "get"
                        | "keys"
                        | "__contains__"
                        | "__len__"
                        | "__iter__"
                        | "pop"
                        | "setdefault"
                        | "update"
                        | "clear"
                        | "popitem"
                        | "__getitem__"
                        | "__setitem__"
                        | "__delitem__"
                ) =>
            {
                Some(*recv)
            }
            _ => None,
        };
        for v in kind.operands() {
            if Some(v) != keyed
                && !kind.only_iterates(v)
                && let Some(owner) = self.dict_of.get(&v).cloned()
            {
                self.computed_read(&owner, ReadKind::DictDirect, span);
            }
        }
    }

    /// Write of attribute `attr` on the object `owner` (AttrStore / AttrDelete / setattr / __dict__).
    fn write_owner_attr(&mut self, owner: Owner, attr: &str, kind: WriteKind, span: Span) {
        if let Some(var) = owner.var {
            self.change_object(var, span);
            self.named_write(var, attr, kind, span);
        }
        self.loads_dynamically |=
            self.opt_in.imports && !owner.is_self && imports::module_store_reaches_imports(attr);
        let written = owner.written();
        if owner.is_self {
            self.self_attr_effect(attr);
            self.summary.mutates_self_attrs.insert(AttrKeyPath {
                attr: attr.to_owned(),
                const_key: None,
            });
        }
        match owner.param {
            Some((i, None)) => self.mutate_param(i, attr.to_owned(), span),
            Some((i, Some(path))) => self.change_below_param_attr(i, path, span),
            // An attribute of an entry of a project class is that class's write
            // (`typed_site`), not one of the container holding the entry.
            None => {
                let untied = owner.typed_classes.is_empty();
                self.change_param_element(owner.var, untied, span);
            }
        }
        for class in owner.typed_classes {
            self.typed_site(class, attr, (None, EntryKey::Written), kind, span, written);
        }
        if owner.unknown_class {
            self.unresolved(Unresolved::Receiver(attr.to_owned()), owner.var, kind, span);
        }
        if owner.any_module {
            let what = Unresolved::AnyModule(Some(attr.to_owned()));
            self.unresolved(what, owner.var, kind, span);
        }
    }

    /// Whether `class` is a project protocol whose implementations heki cannot list for the
    /// code of the function ([`resolver::ImplementedBy::listed`]).
    fn unlisted_protocol(&self, class: &str) -> bool {
        (self.cx.project.protocol(class)).is_some_and(|i| i.listed(self.cx.asker()).is_none())
    }

    /// Whether heki knows nothing of the class of `var`'s object here: no inferred value, an
    /// annotation that says nothing (`Any`, `object`) that no `isinstance` test narrows, or a
    /// project protocol whose implementations heki cannot list.
    fn unknown_class(&self, var: VarId) -> bool {
        self.unknown_class_of(self.val(var))
    }

    /// [`Self::unknown_class`] of a value of `val`.
    fn unknown_class_of(&self, val: Option<&Val>) -> bool {
        match val {
            None => true,
            Some(Val::Inst(c, _)) => resolver::of_any_class(c) || self.unlisted_protocol(c),
            Some(_) => false,
        }
    }

    /// Record a read or a call of `name` heki cannot tie to a class (`MUT206`, `MUT207`) on the
    /// object `obj` holds, when a strict contract names it: the object counts as a parameter
    /// only when it is one on every path.
    fn unresolved_access(&mut self, name: &str, access: Access, obj: VarId, span: Span) {
        if self.unknown_class(obj) {
            self.unresolved_access_site(name, access, Some(obj), span);
        }
    }

    /// [`Self::unresolved_access`] on an object heki cannot tie to a class.
    fn unresolved_access_site(
        &mut self,
        name: &str,
        access: Access,
        obj: Option<VarId>,
        span: Span,
    ) {
        let Some(c) = self.contracts else {
            return;
        };
        let named = match access {
            Access::Read(_) => c.unresolved_read(name),
            Access::Call => c.unresolved_call(name),
        };
        if !named {
            return;
        }
        let obj_params = obj.map_or(0, |o| self.exact_param(o));
        let protocol = obj.and_then(|o| self.unknown_protocol(o));
        self.summary
            .unresolved_access_sites
            .insert(UnresolvedAccessSite {
                name: name.to_owned(),
                access,
                span,
                obj_params,
                protocol,
            });
    }

    /// The project protocol `var`'s object is typed with although heki cannot tie it to a class
    /// ([`UnresolvedAccessSite::protocol`]): an instance of a protocol whose implementations
    /// heki cannot list, or a class object typed `type[P]`: `type(v)` of an instance of `P`
    /// ([`Self::protocol_type_of`]), or a place annotated so ([`ProjectDecls::protocol_class`]).
    fn unknown_protocol(&self, var: VarId) -> Option<String> {
        match self.val(var) {
            Some(Val::Inst(c, _)) if self.unlisted_protocol(c) => Some(c.clone()),
            Some(_) => None,
            None => (self.protocol_type_of(var))
                .or_else(|| self.cx.project.protocol_class(&self.declared_type(var)?)),
        }
    }

    /// The project protocol `var`'s object is typed with: an instance of the protocol, or a
    /// class object of classes implementing it ([`Self::protocol_type_of`]). `allowed-protocols`
    /// judges an access through the object by it.
    fn typed_protocol(&self, var: VarId) -> Option<String> {
        match self.val(var) {
            Some(Val::Inst(c, _)) => self.cx.project.is_protocol(c).then(|| c.clone()),
            Some(Val::Class(_) | Val::OneOf(_)) => self.protocol_type_of(var),
            _ => None,
        }
    }

    /// The project protocol `P` when the value `var` copies is `type(v)` of an instance of `P`: a
    /// class object typed `type[P]`, whatever classes implementing `P` heki ties it to.
    fn protocol_type_of(&self, var: VarId) -> Option<String> {
        let InstKind::Call {
            callee_var: Some(f),
            args,
            kwargs,
            star_from: None,
            ..
        } = &self.shape.inst(self.shape.copy_root(var))?.kind
        else {
            return None;
        };
        let [arg] = args[..] else {
            return None;
        };
        let calls_type = matches!(self.val(*f), Some(Val::Ref(s)) if s == "builtins.type");
        if !calls_type || !kwargs.is_empty() {
            return None;
        }
        match self.val(arg) {
            Some(Val::Inst(c, _)) if self.cx.project.is_protocol(c) => Some(c.clone()),
            _ => None,
        }
    }

    /// What the annotation of the place `var`'s value comes from declares, as its module
    /// resolves it: the parameter it is on every path, the local it is bound to, or the
    /// attribute it is read from (along the MRO of the object's class).
    fn declared_type(&self, var: VarId) -> Option<crate::types::Ty> {
        if let Some((i, None)) = self.param_alias.get(&var) {
            return self.cx.module.resolve_signature_ty(
                self.f,
                self.f.params.get(usize::from(*i))?.annotation.as_deref()?,
            );
        }
        // The annotated local is any name along the copies the value went through.
        let mut cur = var;
        loop {
            let name = self
                .f
                .var_names
                .get(cur.0 as usize)
                .and_then(Option::as_deref);
            let annotated =
                name.and_then(|name| self.f.local_annotations.iter().find(|a| a.target == name));
            if let Some(local) = annotated {
                let locals = self.local_names.get_or_init(|| self.cx.local_names(self.f));
                return self
                    .cx
                    .module
                    .resolve_annotation_ty_in(&local.annotation, locals);
            }
            match self.shape.inst(cur).map(|i| &i.kind) {
                Some(InstKind::Copy { src, .. }) => cur = *src,
                Some(InstKind::AttrLoad { obj, attr, .. }) => {
                    let class = self.instance_of(*obj)?;
                    return self
                        .cx
                        .project
                        .member_type(&class, attr, false, self.cx.asker());
                }
                _ => return None,
            }
        }
    }

    /// Record a write heki cannot tie to a class (`MUT205`) of the object `obj` holds (`None`:
    /// an object of an enclosing function, reached from a closure cell): the object counts as a
    /// parameter only when it is one on every path.
    fn unresolved(&mut self, what: Unresolved, obj: Option<VarId>, kind: WriteKind, span: Span) {
        let name = ComputedName::default();
        self.unresolved_named(what, obj, (kind, span), name, None, None);
    }

    /// [`Self::unresolved`] of the computed name `name`.
    fn unresolved_named(
        &mut self,
        what: Unresolved,
        obj: Option<VarId>,
        (kind, span): (WriteKind, Span),
        name: ComputedName,
        entry: Option<(Option<String>, EntryKey)>,
        class_object: Option<ClassObjectOf>,
    ) {
        if !self.ownership {
            return;
        }
        let obj_params = obj.map_or(0, |o| self.exact_param(o));
        let protocol = match (&what, obj) {
            (Unresolved::Receiver(_), Some(obj)) => self.unknown_protocol(obj),
            _ => None,
        };
        let site = UnresolvedWriteSite {
            what,
            kind,
            span,
            obj_params,
            construction: Construction::No,
            protocol,
            name_param: name.param,
            entry: entry.map(Box::new),
            class_object,
            name_ends: name.ends,
            names_function: name.function,
        };
        if let Some(query) = obj.and_then(|o| self.ask(o, None)) {
            self.pending_unresolved.push((site, query));
            return;
        }
        self.summary.unresolved_write_sites.insert(site);
    }

    /// A computed attribute name written on `owner`'s object (`setattr(obj, name, v)`,
    /// `obj.__dict__[name] = v`): unresolved when the object has a project class, or when heki
    /// knows nothing of its class. `adds` tells which of the classes it may add an attribute
    /// to, and `name` what heki knows of the name.
    fn computed_name(
        &mut self,
        owner: &Owner,
        (adds, name): (Adds<'_>, ComputedName),
        kind: WriteKind,
        span: Span,
    ) {
        // A computed name may be one [`imports::module_store_reaches_imports`] names, or
        // `modules` of `sys`.
        self.loads_dynamically |= self.opt_in.imports && !owner.is_self;
        if let Some(var) = owner.var {
            self.change_object(var, span);
        }
        // Any name of a project module: one of its namespace targets, which no constant names
        // here.
        let module = (owner.var.and_then(|v| self.named_holder(v)))
            .and_then(|(module, project)| project.then(|| module.to_owned()));
        let of_module = || ComputedName {
            ends: name.ends.clone(),
            ..ComputedName::default()
        };
        if let Some(module) = module {
            let what = Unresolved::Module(module);
            self.unresolved_named(what, None, (kind, span), of_module(), None, None);
        }
        // Any name of a module heki does not name.
        if owner.any_module {
            let what = Unresolved::AnyModule(None);
            self.unresolved_named(what, owner.var, (kind, span), of_module(), None, None);
        }
        // A name heki cannot read may be any attribute of the object.
        match owner.param.clone() {
            Some((i, None)) => self.mutate_param(i, crate::COMPUTED_ATTR_PATH.to_owned(), span),
            Some((i, Some(path))) => self.change_below_param_attr(i, path, span),
            None => self.change_param_element(owner.var, owner.typed_classes.is_empty(), span),
        }
        for class in &owner.typed_classes {
            let what = if adds.to(self.cx.project, class) && !self.restores_state(owner, class) {
                Unresolved::Name(class.clone())
            } else {
                Unresolved::Existing(class.clone())
            };
            self.unresolved_named(what, owner.var, (kind, span), name.clone(), None, None);
        }
        // On an object of unknown class, any attribute of any object, also when the function's
        // own parameter is declared a class object (`cls: type[T]`).
        if owner.typed_classes.is_empty() && owner.unknown_class {
            let class_object = self
                .class_object_param(owner)
                .then_some(ClassObjectOf::Unnamed);
            let what = Unresolved::Anything;
            self.unresolved_named(what, owner.var, (kind, span), name, None, class_object);
        }
    }

    /// Whether `owner`'s object is the function's own parameter, as itself, whose annotation
    /// declares a class object ([`resolver::ModuleDecls::declares_class_object`]: `type[T]`,
    /// `type[Any]`, `type`) of a class heki cannot name.
    fn class_object_param(&self, owner: &Owner) -> bool {
        let Some((i, None)) = owner.param else {
            return false;
        };
        let annotation = (self.f.params.get(usize::from(i))).and_then(|p| p.annotation.as_deref());
        owner.unknown_class
            && annotation.is_some_and(|text| self.cx.module.declares_class_object(self.f, text))
    }

    /// Whether the function is the `__setstate__` of `class` storing into its own instance, and
    /// every store under a name heki cannot read that the class's module makes is that method's
    /// restore of what an instance held ([`resolver::ProjectDecls::restores_held_state`]): it puts back the
    /// attributes an instance had when pickle or copy took the state, so it adds none.
    fn restores_state(&self, owner: &Owner, class: &str) -> bool {
        owner.is_self
            && self
                .key
                .qualname
                .strip_suffix(".__setstate__")
                .is_some_and(|q| {
                    class
                        .strip_prefix(self.key.module.as_str())
                        .and_then(|c| c.strip_prefix('.'))
                        == Some(q)
                })
            && self.cx.project.restores_held_state(class)
    }

    /// The attribute whose container (or an entry of it) `var` holds, of an object of unknown
    /// class, of a value that may be any module, of a project class or module by name, and the
    /// object (`None`: a module's global, or one of an enclosing function, reached from a closure
    /// cell): `obj.attr`, `obj.attr["k"]`, `Client.attr`, `NAME`, through copies and closure
    /// cells.
    fn held_container(&self, var: VarId) -> Option<(HeldContainer, Option<VarId>)> {
        let mut cur = var;
        // The key of the entry nearest the container, the last one walking out to it.
        let mut entry = None;
        for _ in 0..16 {
            match &self.defs.get(&cur)?.kind {
                InstKind::Copy { src, .. } => cur = *src,
                InstKind::LoadDeref { name, .. } => {
                    let cell = self.cx.bound_cell(self.f, name)?;
                    let held = self.cell_aliases.get(cell)?.held.clone()?;
                    let entry = held.entry.clone().or(entry);
                    return Some((HeldContainer { entry, ..held }, None));
                }
                InstKind::SubscriptLoad {
                    obj,
                    index,
                    key_const,
                    is_slice: false,
                    ..
                } => {
                    entry = Some(self.entry_key(key_const.as_deref(), *index));
                    cur = *obj;
                }
                InstKind::AttrLoad { obj, attr, .. } if attr != "__dict__" => {
                    let holder = self.attr_holder(*obj)?;
                    let attr = attr.clone();
                    return Some((
                        HeldContainer {
                            holder,
                            attr,
                            entry,
                        },
                        Some(*obj),
                    ));
                }
                // A global of the module, or a name an import binds, in a function: the module
                // body binding its own names defines them.
                InstKind::LoadGlobal { name, .. } if !self.f.is_module_body => {
                    let (module, attr) = self.global_definition(name)?;
                    let holder = AttrHolder::Module(module);
                    return Some((
                        HeldContainer {
                            holder,
                            attr,
                            entry,
                        },
                        None,
                    ));
                }
                _ => return None,
            }
        }
        None
    }

    /// What `obj` is as the holder of an attribute whose container changes in place, when heki
    /// ties it to no instance of a project class: an object of unknown class, a value that may
    /// be any module, a project class by name, or a project module by name.
    fn attr_holder(&self, obj: VarId) -> Option<AttrHolder> {
        if self.unknown_class(obj) {
            Some(AttrHolder::Untyped)
        } else if self.any_module(obj) {
            Some(AttrHolder::AnyModule)
        } else if let Some(class) = self.named_class(obj) {
            Some(AttrHolder::Class(class))
        } else {
            let (module, project) = self.named_holder(obj)?;
            project.then(|| AttrHolder::Module(module.to_owned()))
        }
    }

    fn write_attr(&mut self, obj: VarId, attr: &str, kind: WriteKind, span: Span) {
        if self.refuses_store(obj, attr) {
            return;
        }
        let owner = self.owner_of(obj);
        self.write_owner_attr(owner, attr, kind, span);
    }

    /// Whether storing or deleting `attr` on `var`'s object raises on every class it may be
    /// (`None`, [`ProjectDecls::store_raises`]): the store writes nothing.
    fn refuses_store(&self, var: VarId, attr: &str) -> bool {
        let classes: &[String] = match self.val(var) {
            Some(Val::Inst(c, _)) => std::slice::from_ref(c),
            Some(Val::Union(cs)) => cs,
            _ => return false,
        };
        let project = self.cx.project;
        classes
            .iter()
            .all(|c| c == "builtins.NoneType" || project.store_raises(c, attr, self.cx.asker()))
    }

    /// Whether the augmented assignment `lhs op= ...` (defining `dst`) changes the container
    /// `lhs` holds in place: a built-in container whose class does so for `op`, bound to a name
    /// (a store of the result to an attribute or item is a write of its own), or stored to an
    /// attribute the class refuses, whose store raises after the change ([`Self::refuses_store`]).
    fn changes_in_place(&self, dst: VarId, lhs: VarId, op: BinOpKind) -> bool {
        let stored = self.uses.get(&dst).into_iter().flatten().any(|u| {
            matches!(u, InstKind::SubscriptStore { value, .. } if *value == dst)
                || matches!(u, InstKind::AttrStore { obj, attr, value } if *value == dst && !self.refuses_store(*obj, attr))
        });
        !stored && self.has_in_place_operator(lhs, op)
    }

    /// Whether `value` is what `lhs op= ...` gives where `lhs` may hold a container the operator
    /// changes in place, but not every class it may be does (`list[str] | tuple[str, ...]`): no
    /// change in place is recorded, so the store of the result is the write, also where the
    /// class refuses it, since the list changed before the store raised.
    fn may_change_before_store(&self, value: VarId) -> bool {
        let Some(InstKind::BinOp {
            op,
            lhs,
            in_place: true,
            ..
        }) = self.defs.get(&value).map(|inst| &inst.kind)
        else {
            return false;
        };
        let changes = |c: &String| self.cx.project.operator_changes_in_place(c, *op);
        matches!(self.val(*lhs), Some(Val::Union(cs)) if cs.iter().any(changes))
            && !self.has_in_place_operator(*lhs, *op)
    }

    /// Whether `lhs op= ...` changes the built-in container `lhs` holds in place, whatever the
    /// result is stored to: each class `lhs` may be does (`list[int] | deque[int]`), but `None`,
    /// on which the operator raises.
    fn has_in_place_operator(&self, lhs: VarId, op: BinOpKind) -> bool {
        let changes = |c: &String| self.cx.project.operator_changes_in_place(c, op);
        match self.val(lhs).map(Val::closed) {
            Some(Val::Inst(class, _)) => changes(class),
            Some(Val::Union(cs)) => (cs.iter().filter(|c| *c != "builtins.NoneType")).all(changes),
            _ => false,
        }
    }

    /// Whether the checked container of `self` that `obj` holds has the key `key` at instruction
    /// `index` of `bb` (`MUT113`): the instruction is on the side of a test where the container
    /// holds the key (inside `if key in <container>:`, past `if key not in <container>: return`
    /// or `if <container>.get(key) is None: raise KeyError(key)`), or past a read of
    /// `<container>[key]` in its block (not for a `Counter`). The container is `obj`, a copy of
    /// it, or another read of the same `self.<attr>`.
    fn key_present(&self, bb: BlockId, index: usize, obj: VarId, key: VarId) -> bool {
        let Some(attr) = self.checked_self_container(obj) else {
            return false;
        };
        let key = self.key_identity(key);
        let facts = self.key_facts();
        // A read of a missing key raises, or inserts it into a `defaultdict`; a `Counter` returns
        // 0 without inserting it.
        let counter = |c: &String| matches!(c.as_str(), "collections.Counter" | "typing.Counter");
        let may_be_counter = matches!(self.val(obj), Some(Val::Inst(c, _)) if counter(c))
            || matches!(self.val(obj), Some(Val::Union(cs)) if cs.iter().any(counter));
        let read_before = !may_be_counter
            && facts
                .reads
                .get(attr.as_str())
                .and_then(|reads| reads.get(&(bb, key)))
                .is_some_and(|&first| first < index);
        read_before
            || facts
                .sides
                .get(attr.as_str())
                .and_then(|sides| sides.get(&key))
                .is_some_and(|dominated| self.shape.dominators().contains(dominated, bb))
    }

    /// [`KeyFacts`] of the function, from one walk on first use.
    fn key_facts(&self) -> &KeyFacts<'a> {
        self.key_facts.get_or_init(|| {
            let mut reads: FxHashMap<String, FxHashMap<(BlockId, KeyOf<'a>), usize>> =
                FxHashMap::default();
            let mut sides: FxHashMap<String, FxHashMap<KeyOf<'a>, Vec<BlockId>>> =
                FxHashMap::default();
            for b in &self.f.blocks {
                for (i, inst) in b.insts.iter().enumerate() {
                    if let InstKind::SubscriptLoad {
                        obj,
                        index,
                        is_slice: false,
                        ..
                    } = &inst.kind
                        && let Some(attr) = self.self_attr_alias.get(obj)
                    {
                        let key = self.key_identity(*index);
                        let first = reads.entry(attr.clone()).or_default();
                        first.entry((b.id, key)).or_insert(i);
                    }
                }
                if let Terminator::Branch {
                    cond,
                    then_bb,
                    else_bb,
                } = b.terminator
                    && let Some((attr, key, on_then)) = self.key_test(cond)
                {
                    let side = if on_then { then_bb } else { else_bb };
                    if self.shape.preds(side).len() == 1 {
                        let by_key = sides.entry(attr.clone()).or_default();
                        by_key.entry(key).or_default().push(side);
                    }
                }
            }
            let sides = sides
                .into_iter()
                .map(|(attr, by_key)| {
                    let by_key = by_key
                        .into_iter()
                        .map(|(key, blocks)| (key, self.shape.dominators().dominated_by(blocks)))
                        .collect();
                    (attr, by_key)
                })
                .collect();
            KeyFacts { sides, reads }
        })
    }

    /// The attribute of `self` whose container a branch on `cond` tests, the key, and the side
    /// on which the container holds the key (`true`: the `then` side): `key in c`,
    /// `key not in c`, `c.get(key)`, `c.get(key) is None`, `c.get(key) is not None`, through
    /// `not`.
    fn key_test(&self, cond: VarId) -> Option<(&String, KeyOf<'a>, bool)> {
        let none = |v: VarId| self.constant(v) == Some(&ConstLiteral::None);
        // `c.get(key)` (without a default other than `None`): `None` only for a missing key or a
        // stored `None`.
        let lookup = |v: VarId| match self.defs.get(&self.shape.copy_root(v)).map(|i| &i.kind) {
            Some(InstKind::MethodCall {
                recv,
                method,
                args,
                kwargs,
                ..
            }) if method == "get"
                && kwargs.is_empty()
                && (args.len() == 1 || args.len() == 2 && none(args[1])) =>
            {
                Some((*recv, args[0]))
            }
            _ => None,
        };
        // `not` and copies (acyclic: neither reads a phi).
        let (mut cur, mut negated) = (self.shape.copy_root(cond), false);
        while let Some(InstKind::UnaryOp {
            op: UnaryOpKind::Not,
            operand,
            ..
        }) = self.defs.get(&cur).map(|i| &i.kind)
        {
            negated = !negated;
            cur = self.shape.copy_root(*operand);
        }
        let (container, key, on_then) = match self.defs.get(&cur).map(|i| &i.kind) {
            Some(InstKind::Compare {
                op: op @ (CompareOpKind::In | CompareOpKind::NotIn),
                lhs,
                rhs,
                ..
            }) => (*rhs, *lhs, (*op == CompareOpKind::In) != negated),
            Some(InstKind::Compare {
                op: op @ (CompareOpKind::Is | CompareOpKind::IsNot),
                lhs,
                rhs,
                ..
            }) => {
                let tested = if none(*rhs) { *lhs } else { *rhs };
                let (container, key) = lookup(tested).filter(|_| none(*lhs) || none(*rhs))?;
                (container, key, (*op == CompareOpKind::Is) == negated)
            }
            _ => {
                let (container, key) = lookup(cur)?;
                (container, key, !negated)
            }
        };
        let attr = self.self_attr_alias.get(&container)?;
        Some((attr, self.key_identity(key), on_then))
    }

    /// The key `var` is, as the stores and the tests of keys compare them.
    fn key_identity(&self, var: VarId) -> KeyOf<'a> {
        match self.constant(var) {
            Some(literal) => KeyOf::Const(literal),
            None => KeyOf::Var(self.shape.copy_root(var)),
        }
    }

    /// The literal the constant `var` holds (through copies).
    fn constant(&self, var: VarId) -> Option<&'a ConstLiteral> {
        match self.defs.get(&self.shape.copy_root(var)).map(|i| &i.kind) {
            Some(InstKind::Const { literal, .. }) => Some(literal),
            _ => None,
        }
    }

    /// The attribute of `self` whose checked container (`MUT113`) `var` holds.
    fn checked_self_container(&self, var: VarId) -> Option<&String> {
        let checked = self.val(var).and_then(IteratedContainer::of_val).is_some();
        self.self_attr_alias.get(&var).filter(|_| checked)
    }

    /// Whether the container `var` holds is a new object the function bound to `self.<attr>`
    /// itself: `var` is a read of `self.<attr>` (through copies) that a store of a new object to
    /// `self.<attr>` comes before on every path (`self.xref = {}`, then `self.xref[k] = v`), and
    /// every store of the function to `self.<attr>` is of a new object. Its changes are that
    /// object's, not those of a container an iteration started before the call steps.
    fn rebound_before(&self, var: VarId, attr: &str, rebindings: &Rebindings<'_>) -> bool {
        let read = rebindings
            .reads
            .get(&self.shape.copy_root(var))
            .filter(|(read, _)| *read == attr);
        let (Some(&(_, (read_bb, read_index))), Some(stores)) = (read, rebindings.stores.get(attr))
        else {
            return false;
        };
        let tree = self.shape.dominators();
        stores.all_new
            && (stores
                .first_in_block
                .get(&read_bb)
                .is_some_and(|&first| first < read_index)
                || tree
                    .strict_dominator(read_bb)
                    .is_some_and(|d| tree.contains(&stores.dominated, d)))
    }

    /// [`Rebindings`] of the attributes `changes` change, from one walk of the function once
    /// the callees of all its calls are known.
    fn rebindings(&self, changes: &[SelfChange]) -> Rebindings<'a> {
        let changed: FxHashSet<&str> = changes.iter().map(|c| c.attr.as_str()).collect();
        let mut reads = FxHashMap::default();
        let mut stores: FxHashMap<&'a str, Vec<(Position, VarId)>> = FxHashMap::default();
        for b in &self.f.blocks {
            for (i, inst) in b.insts.iter().enumerate() {
                match &inst.kind {
                    InstKind::AttrLoad { dst, obj, attr } if self.self_vars.contains(obj) => {
                        reads.insert(*dst, (attr.as_str(), (b.id, i)));
                    }
                    InstKind::AttrStore { obj, attr, value }
                        if self.self_vars.contains(obj) && changed.contains(attr.as_str()) =>
                    {
                        stores
                            .entry(attr.as_str())
                            .or_default()
                            .push(((b.id, i), *value));
                    }
                    _ => {}
                }
            }
        }
        let callees = self.callees_by_result();
        let new_object = |v: VarId| self.made_here(v, &callees);
        let stores = stores
            .into_iter()
            .map(|(attr, at)| {
                let mut first_in_block = FxHashMap::default();
                for &((b, i), _) in &at {
                    first_in_block.entry(b).or_insert(i);
                }
                let rebinding = Rebinding {
                    all_new: at.iter().all(|&(_, value)| new_object(value)),
                    first_in_block,
                    dominated: self
                        .shape
                        .dominators()
                        .dominated_by(at.iter().map(|&((b, _), _)| b)),
                };
                (attr, rebinding)
            })
            .collect();
        Rebindings { stores, reads }
    }

    /// The project callees of the function's calls, by the variables their results go to.
    fn callees_by_result(&self) -> FxHashMap<VarId, &Callee> {
        let mut out: FxHashMap<VarId, &Callee> = FxHashMap::default();
        for bb in &self.f.blocks {
            for (i, inst) in bb.insts.iter().enumerate() {
                if let (Some(dst), Some(c)) = (inst.kind.dst(), self.callees.get(&(bb.id, i))) {
                    out.insert(dst, c);
                }
            }
        }
        out
    }

    /// An in-place change of the container `var` holds (`MUT113`): of a parameter itself, and of
    /// `self.<attr>` of a class whose iterators check for changes ([`Self::self_changes`]).
    fn container_change(&mut self, var: VarId, change: ContainerChange, span: Span) {
        if !self.opt_in.iterations {
            return;
        }
        if let Some((i, None)) = self.param_alias.get(&var).cloned() {
            let facts = self.summary.iteration_facts_mut();
            iterations::merge_changes(&mut facts.changes_param_containers, [(i, change)]);
        }
        if let Some(attr) = self.checked_self_container(var).cloned() {
            self.self_changes.push(SelfChange {
                var,
                attr,
                change,
                span,
            });
        }
    }

    /// Record the changes of checked containers of `self` the visit found, but those of a new
    /// object the function bound to the attribute before ([`Self::rebound_before`]): once the
    /// callees of all the calls are known, which tell the stores of new objects.
    fn self_container_changes(&mut self) {
        let changes = std::mem::take(&mut self.self_changes);
        if changes.is_empty() {
            return;
        }
        let rebindings = self.rebindings(&changes);
        let kept: Vec<SelfChange> = changes
            .into_iter()
            .filter(|c| !self.rebound_before(c.var, &c.attr, &rebindings))
            .collect();
        for SelfChange {
            attr, change, span, ..
        } in kept
        {
            let facts = self.summary.iteration_facts_mut();
            iterations::merge_changes(&mut facts.changes_self_containers, [(attr.clone(), change)]);
            facts
                .self_container_change_sites
                .entry(attr)
                .or_default()
                .insert(span);
        }
    }

    /// The object a method call on `recv` with the positional arguments `args` (unpacked from
    /// `star_from` on) works on, and the arguments it is handed: the receiver, or, for a method
    /// looked up on a builtin container class (`list.append(obj, v)`, `dict.update(obj, other)`),
    /// the first argument, which the unbound method takes as its `self`; `None` when that
    /// argument is not one heki sees (`list.append(*pair)`, `list.clear()`).
    fn unbound_receiver<'v>(
        &self,
        recv: VarId,
        args: &'v [VarId],
        star_from: Option<u8>,
    ) -> Option<(VarId, &'v [VarId])> {
        let on_class = matches!(
            self.val(recv),
            Some(Val::Ref(class) | Val::Class(class)) if BUILTIN_CONTAINERS.contains(&class.as_str())
        );
        if !on_class {
            return Some((recv, args));
        }
        let (first, rest) = args.split_first()?;
        (star_from != Some(0)).then_some((*first, rest))
    }

    /// Decide once per function, class, method and use. Even with the MRO cached,
    /// checking for a dictionary base scans the chain of bases.
    fn builtin_method_runs(&self, class: String, method: &str, usage: BuiltinUse) -> bool {
        let key = (class, method.to_owned(), usage);
        if let Some(&known) = self.builtin_methods.borrow().get(&key) {
            return known;
        }
        let (project, kb) = (self.cx.project, self.cx.kb);
        let runs = match usage {
            // Only a named lookup of get runs the receiver's __getattribute__ hook.
            BuiltinUse::DictLookup => {
                project.is_typed_dict(&key.0)
                    || project.derives_from(&key.0, "builtins.dict")
                        && project.method_not_overridden(&key.0, method, method == "get", kb)
            }
            BuiltinUse::KnownContainer { by_name } => {
                project.method_not_overridden(&key.0, method, by_name, kb)
            }
        };
        self.builtin_methods.borrow_mut().insert(key, runs);
        runs
    }

    /// Whether `method` changes in place the value `var` holds in the block being read: a builtin
    /// container's own method or item store does, and so does one of every class a type test of
    /// several leaves (`isinstance(items, (list, deque))`). Another class's may not (a `Sequence`
    /// whose `append` returns a new one, or, under R2, a project subclass of the builtin whose
    /// `reverse` does nothing).
    fn builtin_change(&mut self, var: VarId, method: &str, by_name: bool) -> bool {
        let classes: Vec<String> = match self.val(var) {
            Some(Val::Inst(class, _)) => vec![class.clone()],
            Some(Val::Union(members)) => members.to_vec(),
            _ => return false,
        };
        classes.into_iter().all(|class| {
            BUILTIN_CONTAINERS.contains(&class.as_str())
                && self.builtin_method_runs(class, method, BuiltinUse::KnownContainer { by_name })
        })
    }

    /// In-place mutation of the container held in `var` (mutator method or subscript write) by
    /// `method` (`append`, `__setitem__`, `__iadd__`, ...), looked up `by_name` (a method call)
    /// or called implicitly (an item store, an augmented assignment): `const_key` is a literal
    /// key (`self.<attr>` keys), `item_key` the key of the changed entry ([`Self::entry_key`]).
    fn container_mut(
        &mut self,
        var: VarId,
        method: &str,
        by_name: bool,
        const_key: Option<&str>,
        item_key: (Option<String>, EntryKey),
        span: Span,
    ) {
        self.change_object(var, span);
        // `os.environ.update(d)`, `sys.modules[name] = m`: the entries of a container outside
        // the project, of the changed entry's key when the change names one.
        if let Some(holder) = self.outside_holder(var) {
            let holder = holder.to_owned();
            self.external_write(holder, item_key.0.clone(), WriteKind::ContainerMut, span);
        }
        if let Some(attr) = self.self_attr_alias.get(&var).cloned() {
            self.self_attr_effect(&attr);
            self.summary.mutates_self_attrs.insert(AttrKeyPath {
                attr,
                const_key: const_key.map(str::to_owned),
            });
        }
        match self.param_alias.get(&var).cloned() {
            Some((i, None)) => {
                if self.builtin_change(var, method, by_name) {
                    self.summary
                        .param_inplace_sites
                        .entry(i)
                        .or_default()
                        .insert(span);
                    // A type checker sees no read-only type at the change when a call handed the
                    // value back retyped, or when a type test narrowed the name the change goes
                    // through: the type checker narrows that name as well, to the mutable class
                    // tested, but not a copy bound before the test.
                    let unchecked = if !self.readonly_param(i) {
                        None
                    } else if self.retyped.contains(&var) {
                        Some(&mut self.summary.retyped_param_changes)
                    } else if self.narrowed.narrows_name(self.shape, self.pos.0, var) {
                        Some(&mut self.summary.narrowed_param_changes)
                    } else {
                        None
                    };
                    if let Some(changes) = unchecked {
                        let changes = changes.get_or_insert_default();
                        changes.entry(i).or_default().insert(span);
                    }
                }
                self.mutate_param_keyed(i, String::new(), item_key.0.as_deref(), span);
            }
            Some((i, Some(path))) => self.change_below_param_attr(i, path, span),
            None => {
                // A store under a constant string key sets a field of a record (`row["done"] =
                // True`), as an attribute store does.
                if const_key.is_none() {
                    self.summary.indexed_element_params |= self.iterated_containers(var);
                }
                self.change_param_element(Some(var), true, span);
            }
        }
        if let Some((i, slot)) = self.param_slot_alias.get(&var).cloned() {
            self.summary
                .inplace_param_slots
                .entry(i)
                .or_default()
                .insert(slot);
        }
        if let Some(a) = self.obj_attr_alias.get(&var).cloned() {
            let kind = if a.direct {
                WriteKind::ContainerMut
            } else {
                WriteKind::AliasContainerMut
            };
            let written = a.written();
            for class in a.classes {
                self.typed_site(class, &a.attr, item_key.clone(), kind, span, written);
            }
        } else if let Some(i) = self.item_alias.get(&var).cloned() {
            // `obj.attr["k"][name] = v`: an entry of an entry of the attribute's container, and
            // one of the items of an instance the attribute holds.
            let written = i.written();
            let key = i.key;
            for class in i.classes {
                self.typed_site(
                    class,
                    &i.attr,
                    key.clone(),
                    WriteKind::ItemMut,
                    span,
                    written,
                );
            }
            if let Some(a) = i.items {
                let written = a.written();
                for class in a.classes {
                    let attr = crate::ITEMS_ATTR;
                    self.typed_site(class, attr, key.clone(), WriteKind::ItemMut, span, written);
                }
            }
        } else if let Some((held, obj)) = self.held_container(var) {
            let (kind, key) = match held.entry {
                Some(first) => (WriteKind::ItemMut, first),
                None => (WriteKind::ContainerMut, item_key.clone()),
            };
            // A change of the container a class attribute or a module's name holds writes it,
            // as a store of it through the class or module object does.
            match held.holder {
                AttrHolder::Class(class) => {
                    let written = self.class_written(obj);
                    self.typed_site(class, &held.attr, key, kind, span, written);
                }
                AttrHolder::Untyped => {
                    let entry = (key.0.is_some() || key.1 != EntryKey::Written).then_some(key);
                    self.unresolved_named(
                        Unresolved::Receiver(held.attr),
                        obj,
                        (kind, span),
                        ComputedName::default(),
                        entry,
                        None,
                    );
                }
                AttrHolder::AnyModule => {
                    let what = Unresolved::AnyModule(Some(held.attr));
                    self.unresolved(what, obj, kind, span);
                }
                AttrHolder::Module(module) => {
                    let access = AccessKind::NamespaceWrite(Some(kind));
                    self.namespace_access(&module, &held.attr, access, span);
                }
            }
        }
        self.instance_items_change(var, method, by_name, item_key, span);
    }

    /// The change of the items of the instance `var` holds, also one an attribute holds, by
    /// `method` ([`Self::container_mut`]): unless a project method along the class's MRO
    /// replaces the implicit item store, deletion, or in-place operator, which is that method's
    /// write.
    fn instance_items_change(
        &mut self,
        var: VarId,
        method: &str,
        by_name: bool,
        item_key: (Option<String>, EntryKey),
        span: Span,
    ) {
        if let Some(a) = self.items_of(var) {
            let written = a.written();
            for class in a.classes {
                if by_name || self.cx.project.mro_method(&class, method).is_none() {
                    let (attr, kind) = (crate::ITEMS_ATTR, WriteKind::ContainerMut);
                    self.typed_site(class, attr, item_key.clone(), kind, span, written);
                }
            }
        }
    }

    /// Whether the key of the entry a change of the container `var` holds changes matters: for
    /// a typed attribute's container (also a class attribute's through the class object), the
    /// items of an instance, a parameter, which a caller may hand either, or a container outside
    /// the project (`sys.modules["pkg.api"] = m`).
    fn keys_entries(&self, var: VarId) -> bool {
        let held_attr = || {
            (self.held_container(var)).is_some_and(|(h, _)| {
                h.entry.is_none()
                    && (matches!(h.holder, AttrHolder::Class(_))
                        || self.ownership && matches!(h.holder, AttrHolder::Untyped))
            })
        };
        self.obj_attr_alias.contains_key(&var)
            || self.items_of(var).is_some()
            || self.ownership && matches!(self.param_alias.get(&var), Some((_, None)))
            || self.outside_holder(var).is_some()
            || held_attr()
    }

    fn subscript_write(
        &mut self,
        obj: VarId,
        key_const: Option<&str>,
        index: VarId,
        is_delete: bool,
        span: Span,
    ) {
        if let Some(owner) = self.dict_of.get(&obj).cloned() {
            // `x.__dict__["a"] = v` / `del self.__dict__["prop"]` / `x.__dict__[KEY] = v`.
            let name = match key_const {
                Some(k) => AttrName::Named(k.to_owned().into()),
                None => self.key_name(index),
            };
            let name = (&name, key_const.is_none().then_some(index));
            self.write_named(owner, name, is_delete, WriteKind::DictDirect, span);
            return;
        }
        let item_key = if self.keys_entries(obj) {
            self.entry_key(key_const, index)
        } else {
            (None, EntryKey::Written)
        };
        let method = if is_delete {
            "__delitem__"
        } else {
            "__setitem__"
        };
        if self.unknown_class(obj) {
            let key = self.key_of(key_const, index);
            self.unresolved(
                Unresolved::Items(key),
                Some(obj),
                WriteKind::ContainerMut,
                span,
            );
        }
        self.container_mut(obj, method, false, key_const, item_key, span);
    }

    /// A call of the container method `method` on `recv` with the positional and keyword
    /// arguments `args` (`listed`: and no `*` argument).
    fn container_method(
        &mut self,
        recv: VarId,
        method: &str,
        (args, kwargs): (&[VarId], &[(Option<String>, VarId)]),
        listed: bool,
        span: Span,
    ) {
        if let Some(owner) = self.dict_of.get(&recv).cloned() {
            let kind = WriteKind::DictDirect;
            match (method, args) {
                ("pop" | "__delitem__" | "setdefault" | "__setitem__", _) => {
                    let name = args
                        .first()
                        .map_or(AttrName::Unknown, |a| self.key_name(*a));
                    let removes = matches!(method, "pop" | "__delitem__");
                    self.write_named(owner, (&name, args.first().copied()), removes, kind, span);
                }
                // `update` stores the keys of its mapping and its keywords, a `**` unpacking the
                // keys of the mapping unpacked, and `|=` (`__ior__`) those of its operand.
                ("update" | "__ior__", [] | [_]) if listed => {
                    let unpacked = kwargs.iter().filter(|(k, _)| k.is_none());
                    for other in args.iter().chain(unpacked.map(|(_, v)| v)) {
                        let names = self.update_keys(*other);
                        self.write_named(owner.clone(), (&names, None), false, kind, span);
                    }
                    for name in kwargs.iter().filter_map(|(k, _)| k.as_deref()) {
                        self.write_owner_attr(owner.clone(), name, kind, span);
                    }
                }
                ("popitem" | "clear", _) => {
                    if method == "clear"
                        && self.is_own_instance(owner.is_self, owner.param.as_ref())
                    {
                        self.summary.invalidates_cached.insert("*".to_owned());
                    }
                    let name = ComputedName::default();
                    self.computed_name(&owner, (Adds::Nothing, name), kind, span);
                }
                // A `*` unpacking, or another method: attributes heki cannot name.
                _ => self.computed_name(&owner, (Adds::Any, ComputedName::default()), kind, span),
            }
            return;
        }
        // `obj.attr.pop("k")`, `obj.attr.setdefault(KEY, v)`: the entry the call changes, for a
        // typed attribute's container.
        let item_key = match args.first() {
            Some(a)
                if matches!(method, "pop" | "__delitem__" | "setdefault" | "__setitem__")
                    && self.keys_entries(recv) =>
            {
                self.entry_key(None, *a)
            }
            _ => (None, EntryKey::Written),
        };
        let const_key = cache_flow::setdefault_key(self.shape, method, args, listed);
        self.container_mut(recv, method, true, const_key, item_key, span);
    }

    /// Whether code in block `bb` at `span` is cleanup code: in an `except` handler (the block
    /// is reached only through an exception edge) or in a `finally` body.
    fn in_cleanup(&self, bb: BlockId, span: Span) -> bool {
        let normal = self.normal_blocks.get_or_init(|| {
            let mut seen = vec![false; self.f.blocks.len()];
            let budget = Budget::of_function("summary::cleanup_blocks", self.f);
            // One step per block: the function's budget holds them all.
            let _ = heki_ir::walk::reach(
                &budget,
                [BlockId(0)],
                |b, next| next.extend(self.f.block(b).terminator.successors()),
                |b| {
                    if let Some(slot) = seen.get_mut(b.0 as usize) {
                        *slot = true;
                    }
                    heki_ir::walk::Visit::<()>::Expand
                },
            );
            seen
        });
        !normal.get(bb.0 as usize).copied().unwrap_or(true) || self.in_finally_body(span)
    }

    /// Whether code at `span` is in a `finally` body, built once per way out of its `try`.
    fn in_finally_body(&self, span: Span) -> bool {
        (self.f.finally_bodies.iter()).any(|body| body.start <= span.start && span.end <= body.end)
    }

    /// The copies of a call in a `finally` body are one call, which runs on every way out of its
    /// `try`: a name rebound or narrowed on one way holds another object on another. A copy's
    /// site has as its targets every implementation the call can run (`CallSite::complete`) only
    /// when every copy on a way some path takes has complete targets, all of them among its own.
    fn join_finally_copies(&mut self) {
        let f = self.f;
        if f.finally_bodies.is_empty() {
            return;
        }
        let mut copies: FxHashMap<(Span, std::mem::Discriminant<InstKind>), Vec<Position>> =
            FxHashMap::default();
        for bb in (f.blocks.iter()).filter(|bb| !self.dead_blocks.contains(&bb.id)) {
            for (index, inst) in bb.insts.iter().enumerate() {
                if crate::anchors_call_site(&inst.kind) && self.in_finally_body(inst.span) {
                    let key = (inst.span, std::mem::discriminant(&inst.kind));
                    copies.entry(key).or_default().push((bb.id, index));
                }
            }
        }
        // By place, the project functions the copies there run, which a site's targets must
        // hold: `None` when a copy's targets are not complete or are no project functions.
        let mut joined: FxHashMap<Span, Option<FxHashSet<FuncKey>>> = FxHashMap::default();
        for ((span, _), at) in copies {
            let first = self.callees.get(&at[0]);
            let complete = at.iter().filter(|p| self.targets_complete_at(**p)).count();
            // No copy's site claims anything where none has complete targets (the iteration of a
            // call's result, at the call's place), and copies that agree claim what each does.
            let same = || at.iter().all(|p| self.callees.get(p) == first);
            if complete == 0 || (complete == at.len() && same()) {
                continue;
            }
            let union = (complete == at.len()).then(|| {
                (at.iter())
                    .map(|p| self.callees.get(p).cloned().and_then(Callee::into_project))
                    .try_fold(FxHashSet::default(), |mut all, keys| {
                        all.extend(keys?.0);
                        Some(all)
                    })
            });
            let slot = joined
                .entry(span)
                .or_insert_with(|| Some(FxHashSet::default()));
            *slot = slot
                .take()
                .zip(union.flatten())
                .map(|(all, more)| &all | &more);
        }
        for site in &mut self.sites {
            let at = |span: Span| joined.get(&span);
            let Some(claim) = at(site.span).or_else(|| site.made_by.and_then(at)) else {
                continue;
            };
            let covers = claim.as_ref().is_some_and(|all| {
                matches!(&site.target, CallTarget::Project(callees)
                    if all.iter().all(|k| callees.iter().any(|bc| &bc.callee == k)))
            });
            if !covers {
                site.complete = false;
                site.unlocked = false;
            }
        }
    }

    fn hop(&self, callee: String, span: Span) -> CallHop {
        CallHop {
            caller: self.key.clone(),
            callee,
            span,
            path: self.path.to_path_buf(),
        }
    }

    /// `drives_coroutine_manually`: the call result is `.send(...)`-driven or handed to a
    /// `run_sync`-style driver. Copies of an SSA variable form a tree (every variable has one
    /// definition), so the walk visits each copy once.
    fn drives_manually(&self, dst: VarId) -> bool {
        let mut vars = vec![dst];
        while let Some(v) = vars.pop() {
            for u in self.uses.get(&v).into_iter().flatten() {
                match u {
                    InstKind::Copy { dst, .. } => vars.push(*dst),
                    InstKind::MethodCall { recv, method, .. } if *recv == v && method == "send" => {
                        return true;
                    }
                    InstKind::Call { callee, args, .. } if args.contains(&v) => {
                        if callee
                            .rsplit('.')
                            .next()
                            .is_some_and(|n| n.ends_with("run_sync"))
                        {
                            return true;
                        }
                    }
                    InstKind::MethodCall { method, args, .. }
                        if args.contains(&v) && method.ends_with("run_sync") =>
                    {
                        return true;
                    }
                    _ => {}
                }
            }
        }
        false
    }

    /// The positional arguments of `call` with the parameter slot each one binds, counted from
    /// `offset` (a bound receiver): an argument unpacked with `*` binds the items of a display
    /// of known length one by one (`*(a, b)`, `*()`); past one of unknown length, no argument
    /// has a known slot.
    fn positional_slots(&self, call: &Call<'_>, offset: usize) -> Vec<(usize, VarId)> {
        let mut out = Vec::new();
        let mut slot = offset;
        for (j, a) in call.args.iter().enumerate() {
            if !call
                .args_at
                .is_some_and(|at| call.dst.is_some_and(|dst| self.f.is_starred(dst, at + j)))
            {
                out.push((slot, *a));
                slot += 1;
                continue;
            }
            let Some(InstKind::AllocBuiltin {
                kind: BuiltinKind::Tuple | BuiltinKind::List,
                elems,
                dst,
            }) = self.defs.get(a).map(|inst| &inst.kind)
            else {
                break;
            };
            if (0..elems.len()).any(|k| self.f.is_starred(*dst, k)) {
                break;
            }
            for e in elems {
                out.push((slot, *e));
                slot += 1;
            }
        }
        out
    }

    /// [`Self::call`] for a `Call` / `MethodCall` instruction at `(bb, index)`, or a property
    /// read, of the method or attribute `name` or the value whose source text `name` is: its
    /// callee, past the targets the call cannot take ([`Self::callable_targets`]), is kept for
    /// the iteration flow, and a project call is remembered for the sites of the object it
    /// returns.
    fn call_inst(
        &mut self,
        (bb, index): (BlockId, usize),
        name: &str,
        callee: Callee,
        call: &Call<'_>,
    ) {
        let callee = self.callable_targets(callee, call);
        let member = call.recv_var.filter(|recv| {
            self.opt_in.parameter_methods
                && matches!(callee, Callee::Unresolved)
                && call.value.is_none()
                && call.args.is_empty()
                && call.kwargs.is_empty()
                && call.star_from.is_none()
                && call.held == HeldKeywords::NONE
                && self.exact_param(*recv) != 0
        });
        if self.opt_in.blind_spots || member.is_some() {
            self.note_blind(bb, name, &callee, call, member);
        }
        if self.opt_in.imports && matches!(callee, Callee::Unresolved | Callee::TooMany(_)) {
            self.maybe_import_by_name(bb, name, call);
        }
        if self.one_of.is_none() && !matches!(callee, Callee::Project(..)) {
            self.called_by_declaration(name, call);
        }
        let sites_before = self.sites.len();
        let made = self.call(bb, &callee, call);
        if self.sites.len() > sites_before {
            let member = self.module_member(&self.sites[sites_before], call, name);
            for site in &mut self.sites[sites_before..] {
                site.module_member.clone_from(&member);
            }
        }
        if let Some((site, params)) = made
            && let Some(dst) = call.dst
        {
            let binds_recv = self.sites[site].binds_recv && call.constructs.is_none();
            self.project_calls.push(ProjectCall {
                site,
                at: (bb, index),
                dst,
                params,
                recv: call.recv_var.or(call.value).filter(|_| binds_recv),
            });
        }
        // `getter(x)`, `self.key(x)`: a call of a getter object reads what it names of `x`.
        if let Callee::External(symbol) = &callee
            && let (Some(class), [arg], [], None) = (
                Getter::class_called(symbol),
                call.args,
                call.kwargs,
                call.star_from,
            )
        {
            let getter = match call.value {
                Some(v) => self.getter_of(v),
                None => call
                    .recv_var
                    .and_then(|recv| self.getter_member_ty(recv, name))
                    .as_ref()
                    .and_then(held_getter),
            };
            if matches!(getter, Some(Getter::Items(_)))
                && !self.alternative_calls.contains(&(bb, index))
                && let Some(dst) = call.dst
            {
                self.getter_items.insert(dst, *arg);
            }
            self.getter_reads(
                class,
                getter.as_ref(),
                ReadOn::Var(*arg),
                call.span,
                None,
                Some(call),
            );
        }
        self.callees.insert((bb, index), callee);
    }

    /// [`CallSite::module_member`] of `site`, of a call of method `name` on `call`'s receiver.
    fn module_member(&self, site: &CallSite, call: &Call<'_>, name: &str) -> Option<Box<FuncKey>> {
        let target = site.constructs.clone().or_else(|| {
            let callees = site.project_callees();
            (callees.len() == 1).then(|| callees[0].callee.fqn())
        })?;
        self.member_of_module(call.recv_var?, name, &target)
    }

    /// The name `name` of the project module `obj` holds, when a call target has a module part
    /// and the module binds it to `target`, a definition of another module (a name it imports):
    /// a load of it from the module object reads it by that name ([`CallSite::module_member`]).
    fn member_of_module(&self, obj: VarId, name: &str, target: &str) -> Option<Box<FuncKey>> {
        if !self.contracts.is_some_and(|c| c.module_members()) {
            return None;
        }
        let Some(Val::Ref(module)) = self.val(obj).map(Val::closed) else {
            return None;
        };
        self.cx.project.module(module)?;
        let own = target
            .strip_prefix(module.as_str())
            .and_then(|rest| rest.strip_prefix('.'))
            == Some(name);
        (!own).then(|| {
            Box::new(FuncKey {
                module: module.clone(),
                qualname: name.to_owned(),
            })
        })
    }

    /// [`FileSummary::blind_calls`]: the call `call` (of `name`, as for [`Self::call_inst`]) in
    /// block `bb` when heki resolves it to no function, or to a library name the catalog has no
    /// entry for.
    fn note_blind(
        &mut self,
        bb: BlockId,
        name: &str,
        callee: &Callee,
        call: &Call<'_>,
        member: Option<VarId>,
    ) {
        let subject = (call.value, call.recv_var);
        let i = self.blind.len();
        self.note_blind_of(
            bb,
            name,
            callee,
            subject,
            (call.span, call.is_awaited),
            false,
        );
        if let Some(recv) = member
            && let Some(blind) = self.blind.get_mut(i)
            && blind.receiver_params.is_power_of_two()
        {
            blind.member_receiver = Some(Box::default());
            if let Some(query) = self.ask(recv, None) {
                self.pending_receivers.push((i, query));
            }
        }
    }

    /// [`Self::note_blind`] of a call of `subject` (the value called, or the receiver whose
    /// member `name` is called) at `(span, is_awaited)`, run on a worker with `on_worker`.
    fn note_blind_of(
        &mut self,
        bb: BlockId,
        name: &str,
        callee: &Callee,
        (value, recv_var): (Option<VarId>, Option<VarId>),
        (span, is_awaited): (Span, bool),
        on_worker: bool,
    ) {
        let member = name;
        // The method called, or the value called when it is a dotted name (`handler`), not an
        // expression computing it (`make()`, `xs[0]`).
        let name = || is_dotted_name(name).then(|| name.to_owned());
        let blind = match callee {
            Callee::Project(..) => return,
            Callee::External(symbol) => {
                let Some(registered) = blind_spots::uncatalogued(self.cx, symbol) else {
                    return;
                };
                Blind::Uncatalogued {
                    symbol: symbol.clone(),
                    registered,
                }
            }
            Callee::TooMany(_) | Callee::Unresolved => Blind::Unresolved {
                name: name(),
                reason: recv_var
                    .or(value)
                    .map_or(UnresolvedReason::UntypedValue, |subject| {
                        self.unresolved_reason(callee, subject)
                    }),
                values: match callee {
                    Callee::TooMany(listed) => listed.clone(),
                    _ => None,
                },
            },
        };
        let params = (value.filter(|_| recv_var.is_none()))
            .map_or(0, |v| self.one_of_params(v) | self.item_params(v));
        let receiver_params = (recv_var.filter(|_| value.is_none()))
            .map_or(0, |recv| self.member_params(recv, member));
        self.blind.push(BlindCall {
            span,
            loop_depth: self.shape.loop_depth(bb),
            is_awaited,
            on_worker,
            blind,
            params,
            receiver_params,
            member_receiver: None,
        });
    }

    /// [`FileSummary::blind_calls`]: the callable `var` an API runs for `call` (with `runner`)
    /// when heki resolves it to no function, named by the method of a bound method or by the
    /// variable holding it.
    fn note_blind_callable(
        &mut self,
        bb: BlockId,
        var: VarId,
        callee: &Callee,
        (call, runner): (&Call<'_>, Runner),
    ) {
        if !matches!(callee, Callee::TooMany(_) | Callee::Unresolved) {
            return;
        }
        let (name, subject) = match self.bound_method(var) {
            Some((recv, method)) => (Some(method), (None, Some(recv))),
            None => {
                let name = self.f.var_name(self.shape.copy_root(var));
                (name.map(str::to_owned), (Some(var), None))
            }
        };
        let at = (call.span, call.is_awaited);
        let on_worker = runner == Runner::Worker;
        self.note_blind_of(
            bb,
            name.as_deref().unwrap_or(""),
            callee,
            subject,
            at,
            on_worker,
        );
    }

    /// The parameter `var` is an item of through copies when the function's declaration lists
    /// calling that item of it ([`SparseDecls::called_items`]); `0` otherwise.
    fn item_params(&self, var: VarId) -> u64 {
        let root = self.shape.copy_root(var);
        let Some(InstKind::SubscriptLoad { obj, index, .. }) =
            self.defs.get(&root).map(|i| &i.kind)
        else {
            return 0;
        };
        let items = self.cx.project.function_calls_items(self.key);
        let at = |i: &crate::resolver::CalledItem| {
            self.f
                .params
                .get(usize::from(i.param))
                .is_some_and(|p| self.shape.copy_root(*obj) == p.var)
                && matches!(
                    self.defs.get(&self.shape.copy_root(*index)).map(|d| &d.kind),
                    Some(InstKind::Const { literal: ConstLiteral::Int(n), .. }) if *n == i64::from(i.item)
                )
        };
        items.iter().find(|i| at(i)).map_or(0, |i| 1u64 << i.param)
    }

    /// The element at position `item` of the tuple display `var` is through copies, when no
    /// starred element comes before it.
    fn tuple_element(&self, var: VarId, item: u8) -> Option<VarId> {
        let root = self.shape.copy_root(var);
        let Some(InstKind::AllocBuiltin {
            kind: BuiltinKind::Tuple,
            elems,
            ..
        }) = self.defs.get(&root).map(|i| &i.kind)
        else {
            return None;
        };
        let item = usize::from(item);
        if self
            .shape
            .first_starred(root)
            .is_some_and(|s| (s as usize) <= item)
        {
            return None;
        }
        elems.get(item).copied()
    }

    /// The parameters `recv` is one of on every path ([`Self::one_of_params`]) when the
    /// function's declaration lists calling its member `name` of each of them
    /// ([`FunctionDecl::calls_members`]); `0` otherwise.
    fn member_params(&self, recv: VarId, name: &str) -> u64 {
        let mask = self.one_of_params(recv);
        let decl = self.cx.project.function_decl(self.key);
        let members = decl
            .and_then(|d| d.calls_members.as_deref())
            .unwrap_or_default();
        // Each call looks up its own member. The declaration sorts by parameter, name,
        // then whether the call is awaited. Either use of the name counts here.
        let listed = |k: u8| {
            members
                .binary_search_by(|m| (m.param, m.name.as_ref()).cmp(&(k, name)))
                .is_ok()
        };
        let all_listed = (0..64u8).filter(|k| mask & (1u64 << k) != 0).all(listed);
        if all_listed { mask } else { 0 }
    }

    /// The parameters `var` is one of on every path ([`Self::exact_param`]), itself or as a
    /// choice of them (`fn = key if node_of is None else node_of`); `0` when it may be another
    /// value.
    fn one_of_params(&self, var: VarId) -> u64 {
        let exact = self.exact_param(var);
        if exact != 0 {
            return exact;
        }
        let root = self.shape.copy_root(var);
        let phi = (self.f.blocks.iter().flat_map(|b| &b.phis)).find(|p| p.dst == root);
        let each = |(_, v): &(BlockId, VarId)| Some(self.exact_param(*v)).filter(|m| *m != 0);
        let params = phi.and_then(|p| p.incoming.iter().map(each).try_fold(0, |m, b| Some(m | b?)));
        params.unwrap_or(0)
    }

    /// Why heki resolves a call on `subject` (its receiver, or the value it calls) to no
    /// function (`callee`).
    fn unresolved_reason(&self, callee: &Callee, subject: VarId) -> UnresolvedReason {
        if matches!(callee, Callee::TooMany(_)) {
            return UnresolvedReason::TooManyImplementations;
        }
        if let Some(reason) = self.opaque_target(subject) {
            return reason;
        }
        match self.val(subject) {
            Some(Val::Inst(c, _)) if self.unlisted_protocol(c) => {
                UnresolvedReason::UnlistedProtocol
            }
            Some(_) => UnresolvedReason::UnknownMember,
            None => self.untyped_origin(subject),
        }
    }

    /// Why a call on `var` reaches no function heki knows although `var` has a type: the type
    /// (of the instance or class object, or of a member of the union) says nothing of its
    /// methods (`Any`, `object`) or of the function it holds (`Callable`), or `var` is a name
    /// nothing heki sees binds, which heki looks up in `builtins`.
    fn opaque_target(&self, var: VarId) -> Option<UnresolvedReason> {
        let of_class = |class: &String| {
            if resolver::of_any_class(class) {
                let slot = self.any_slot(var).map(Box::new);
                Some(UnresolvedReason::AnyValue { slot })
            } else {
                resolver::is_any_callable(class).then_some(UnresolvedReason::CallableValue)
            }
        };
        match self.val(var)?.closed() {
            Val::Ref(name) => {
                resolver::is_unbound_name(name).then_some(UnresolvedReason::UnboundName)
            }
            // `super()` is that of a project class, which says what it has.
            Val::Inst(class, _) | Val::Class(class) | Val::Super(class) => of_class(class),
            // A union by its members; one of several named objects, or an open value, is an
            // instance of no class.
            value => value.instance_classes().iter().find_map(of_class),
        }
    }

    /// The attribute slot `var` is an item of ([`blind_spots::SlotRef`]): an item of iterating
    /// an attribute of an instance (itself, or a copy `list(...)`, `tuple(...)`,
    /// `sorted(...)` or `reversed(...)` makes) or of subscripting it, when the attribute holds
    /// a list, tuple, set or deque (its items) or a dict (subscripted: the value under a literal
    /// key, or any value).
    fn any_slot(&self, var: VarId) -> Option<blind_spots::SlotRef> {
        let def = |v: VarId| self.defs.get(&self.shape.copy_root(v)).map(|i| &i.kind);
        let (container, key) = match def(var)? {
            InstKind::IterNext { .. } => {
                let iterable = self.shape.iterated_by(self.shape.copy_root(var))?;
                (self.items_read(iterable), None)
            }
            InstKind::SubscriptLoad {
                obj,
                key_const,
                is_slice: false,
                ..
            } => (*obj, Some(key_const.as_deref())),
            _ => return None,
        };
        let InstKind::AttrLoad { obj, attr, .. } = def(container)? else {
            return None;
        };
        let Some(Val::Inst(holder, _)) = self.val(*obj) else {
            return None;
        };
        let part = SlotPart::of_read(self.val(container), key)?;
        Some(blind_spots::SlotRef {
            holder: holder.clone(),
            attr: attr.clone(),
            part,
        })
    }

    /// The container a loop over `iterable` reads the items of: the iterable, or the argument
    /// of a builtin that copies its items (`list(x)`, `tuple(x)`, `sorted(x)`, `reversed(x)`).
    fn items_read(&self, iterable: VarId) -> VarId {
        let def = |v: VarId| self.defs.get(&self.shape.copy_root(v)).map(|i| &i.kind);
        let copied = match def(iterable) {
            Some(InstKind::Call {
                callee_var: Some(f),
                args,
                kwargs,
                ..
            }) if args.len() == 1 && kwargs.is_empty() => matches!(
                self.val(*f),
                Some(Val::Ref(name)) if COPYING_BUILTINS.contains(&name.as_str())
            )
            .then(|| args[0]),
            _ => None,
        };
        copied.unwrap_or(iterable)
    }

    /// Where `var`, a value heki gives no class, comes from.
    fn untyped_origin(&self, var: VarId) -> UnresolvedReason {
        if let Some(&(param, None)) = self.param_alias.get(&var) {
            let p = &self.f.params[usize::from(param)];
            let name = p.name.clone();
            return match p.annotation {
                None if self.f.name == "<lambda>" => {
                    if self.cx.is_call_argument(self.f.id) {
                        UnresolvedReason::LambdaParameter { param, name }
                    } else {
                        UnresolvedReason::UnpassedLambdaParameter { param, name }
                    }
                }
                None => UnresolvedReason::UnannotatedParameter { param, name },
                Some(_) => UnresolvedReason::UnresolvedAnnotation { param, name },
            };
        }
        match self.defs.get(&self.shape.copy_root(var)).map(|i| &i.kind) {
            Some(InstKind::Call {
                callee_var: Some(f),
                ..
            }) if matches!(self.val(*f), Some(Val::Ref(s)) if s == "builtins.getattr") => {
                UnresolvedReason::ComputedName
            }
            Some(InstKind::Call { .. } | InstKind::MethodCall { .. }) => {
                UnresolvedReason::CallResult
            }
            Some(InstKind::AttrLoad { .. }) => UnresolvedReason::Attribute,
            _ => UnresolvedReason::UntypedValue,
        }
    }

    /// Record one call. A project callee decorated with an offloading decorator
    /// (`FunctionDecl::offloaded_by`) is called as `d(f)(...)`: a call of the catalog's `d` with
    /// the function as its offloaded argument, so its body does not run here. Returns the index
    /// of the project call site, with each kept callee and the parameter each argument
    /// variable binds.
    #[allow(clippy::type_complexity)]
    fn call(
        &mut self,
        bb: BlockId,
        callee: &Callee,
        call: &Call<'_>,
    ) -> Option<(usize, Vec<(FuncKey, Vec<(u8, VarId)>)>)> {
        let loop_depth = self.shape.loop_depth(bb);
        self.call_escapes(callee, call);
        match callee {
            Callee::External(symbol) => {
                if self.opt_in.imports {
                    self.import_by_name(bb, symbol, call);
                    self.loads_dynamically |= imports::loads_dynamically(symbol);
                }
                if self.opt_in.imported_modules {
                    self.imported_by_call(symbol, call);
                }
                if self.contracts.is_some_and(|c| c.external_call(symbol))
                    || self.keeps_environment(symbol, false)
                {
                    let imports = self.cx.catalog(symbol).and_then(|e| e.environment_access())
                        == Some(EnvironmentAccess::Import);
                    self.external.push(ExternalAccess {
                        imports_project_module: imports
                            && !environment::guarded_against_import_errors(self.shape, bb)
                            && self.imports_project_module(&call.passed()),
                        ..ExternalAccess::new(AccessKind::Call, symbol.clone(), call.span)
                    });
                }
                if let Some(c) = self.contracts {
                    if let Some(dst) = call.dst.filter(|d| self.may_return(*d))
                        && let Some(produced) = c.readonly_producer(symbol, symbol)
                    {
                        self.seed_protected(dst, symbol.clone(), produced, call.span);
                    }
                    let mask = c.invalidator_of(symbol, symbol);
                    if let Some(events) = self.events.as_mut()
                        && mask != 0
                    {
                        events.invalidators.push((self.pos.0, self.pos.1, mask));
                    }
                }
                self.external_call(
                    (bb, call.span),
                    symbol.clone(),
                    call.passed(),
                    call.is_awaited,
                    true,
                    Runner::Caller,
                );
                // `len(*xs)` tests an item of `xs`, not `xs`.
                let tested = match (symbol.as_str(), call.args, call.star_from) {
                    ("builtins.bool", [value], None) => {
                        Some(heki_ir::SpecialMethods::truth_test(*value))
                    }
                    ("builtins.len", [value], None) => Some(heki_ir::SpecialMethods::size(*value)),
                    _ => None,
                };
                self.pending_methods
                    .extend(tested.map(ImplicitMethod::Special));
                // `list(query)` iterates the query as a `for` loop does.
                for iterable in crate::consumption::iterated_args(symbol, call.args) {
                    self.protocol_call(
                        bb,
                        iterable,
                        iteration_protocol(false),
                        false,
                        call.span,
                        true,
                    );
                }
                self.note_returned_realloc(symbol, call.dst, call.args);
                // A project class without a project `__init__` (a dataclass, a pydantic model),
                // and a library API building an instance of its receiver's class
                // (`Model.model_construct(...)`): the construction is still a call site, with no
                // project callees.
                let built = (call.constructs.clone()).or_else(|| self.built_receiver(symbol, call));
                if let Some(class) = built {
                    self.sites.push(CallSite {
                        caller: self.key.clone(),
                        target: CallTarget::Project(Vec::new()),
                        is_awaited: call.is_awaited,
                        span: call.span,
                        loop_depth,
                        recv_is_self: call.recv_is_self,
                        recv_is_super: false,
                        drives_coroutine_manually: false,
                        enters_result: false,
                        constructs: Some(class),
                        role: SiteRole::Call,
                        returned: None,
                        returned_flows: None,
                        gives: None,
                        flow: None,
                        guards: Vec::new(),
                        once_per: None,
                        forced: crate::MayGiven::default(),
                        once_loops: 0,
                        drops_last: false,
                        kept: Vec::new(),
                        kept_drops: Vec::new(),
                        caught_in_loops: 0,
                        runner: Runner::Caller,
                        offloads_to: OffloadsTo::Thread,
                        worker_unstarted: false,
                        binds_recv: false,
                        handed_callable: None,
                        handed_by: None,
                        per_item: None,
                        dispatch: None,
                        result_discarded: false,
                        queues: None,
                        result_held: false,
                        after: None,
                        is_base: false,
                        is_read: false,
                        into_wrapper: false,
                        state_tests: None,
                        locks: crate::LockHeld::None,
                        held_locks: None,
                        shield: crate::ShieldAt::Unshielded,
                        complete: false,
                        unlocked: false,
                        under_patch: self.patched.covers(call.span),
                        on_every_return: crate::OnEveryReturn::default(),
                        made_by: None,
                        module_member: None,
                        one_of: None,
                        left_out: false,
                        cleanup: self.in_cleanup(bb, call.span),
                        off_windows: false,
                    });
                }
                if self.opt_in.unawaited_handoffs {
                    self.unawaited_handoff(bb, symbol, call);
                }
                self.handed_callable(bb, Handing::Api(symbol), call);
                None
            }
            Callee::Project(keys, binds_recv) => {
                // A constructor call returns the new instance, not what `__init__` returns.
                let constructor = call.constructs.is_some();
                // The contracts the call announces: those every callee whose body may run at
                // the call is an invalidator of (an abstract method never runs).
                let mut invalidates: Option<u64> = None;
                let mut callees = Vec::new();
                let mut bindings = Vec::new();
                // The queues the call binds exactly (`SiteQueues::handed`).
                let mut handed = Vec::new();
                let mut offloaders: Vec<String> = Vec::new();
                // The bodies an offloading decorator runs on a worker thread.
                let mut on_worker = Vec::new();
                let mut any_async = false;
                let unknown = FunctionDecl::default();
                let mut buffer = std::mem::take(&mut self.param_origins);
                let loops = self.loops_around(bb);
                // `(callee, its index, what it is handed)` for `Self::hand_over`.
                let mut handovers = Vec::new();
                // What each callee returns at the call, for `Self::project_alloc`.
                let mut returns = Vec::with_capacity(keys.len());
                let mut handed_state: Vec<HandedState> = Vec::new();
                // What the callees call of what the call hands them.
                let mut run_handed: Vec<HandedRun<'_>> = Vec::new();
                // A constructor call binds the object it creates, unless the class may return
                // an existing instance.
                let new_recv = call
                    .constructs
                    .as_ref()
                    .map(|c| !self.cx.project.may_reuse_instances(c, self.cx.asker()));
                let members = self.receiver_members(call);
                // What the call binds to each callee parameter, with `OptInFacts::waits`.
                let mut handed_waits: Vec<(Span, FuncKey, u8, VarId)> = Vec::new();
                let mut handed_defaults: Vec<waits::Handed> = Vec::new();
                for key in keys {
                    let cx = self.cx;
                    let decl = cx.project.function_decl(key).unwrap_or(&unknown);
                    let offloaded = decl.offloaded_by.is_some();
                    if let Some(symbol) = &decl.offloaded_by
                        && !offloaders.contains(symbol)
                    {
                        offloaders.push(symbol.clone());
                    }
                    any_async |= decl.is_async && !offloaded;
                    if let (Some(c), Some(_)) = (self.contracts, &self.events)
                        && !decl.is_abstract
                    {
                        // A generator's body runs only where it is iterated, an offloaded
                        // one on another thread.
                        let here = if decl.is_generator || offloaded {
                            0
                        } else {
                            c.invalidator_of(&key.fqn(), &key.qualname)
                                | c.overriding_invalidator(key, cx.project)
                        };
                        invalidates = Some(invalidates.map_or(here, |i| i & here));
                    }
                    let offset = usize::from(*binds_recv && !decl.is_staticmethod);
                    let mut params = std::mem::take(&mut buffer);
                    // The receiver the call hands over (a constructor's is its new object).
                    let mut handed_recv = None;
                    // The receiver is the first positional argument: it binds the first
                    // parameter where a position binds that one, else `*args` holds it.
                    let receiver_binds = offset == 1 && decl.positional_param(0).is_some();
                    // What is known of the receiver `*args` holds (`None` inside: nothing).
                    let mut collected_recv: Option<Option<ArgBinding>> = None;
                    if offset == 1 {
                        // A class method binds the class (no value of the caller), a
                        // constructor the object it creates; calling an instance (`p()`) binds
                        // it to the `self` of its `__call__`.
                        let receiver = if decl.is_classmethod {
                            ArgOrigin::default()
                        } else if let Some(new) = new_recv {
                            let made = call.dst.map_or((None, false), |made| self.class_line(made));
                            ArgOrigin {
                                new_object: if new {
                                    NewArg::New {
                                        kind: NewKind::Own,
                                        cond: NewCond::default(),
                                    }
                                } else {
                                    NewArg::Old
                                },
                                class: made.0,
                                exact: made.1,
                                ..ArgOrigin::default()
                            }
                        } else {
                            handed_recv = call.recv_var.or(call.value);
                            let mut recv = (call.recv.clone())
                                .or_else(|| call.value.map(|v| self.origin(v)))
                                .unwrap_or_default();
                            // The method one class of a union runs is handed an instance of
                            // that class, exactly it when the receiver holds one so. The
                            // caller's own parameter keeps no class: its callers decide.
                            if !members.is_empty()
                                && let Some(name) = call.method
                                && let RunsOn::Member(member) = self.runs_on(&members, key, name)
                                && !matches!(recv.param, Some((_, None)))
                            {
                                recv.class = Some(self.cx.project.lineage(&member.class));
                                recv.exact = member.exact;
                            }
                            recv
                        };
                        if receiver_binds {
                            params.push(receiver);
                        } else {
                            collected_recv = Some(receiver.binding);
                            params.push(ArgOrigin::default());
                        }
                    }
                    // A position binds its parameter, and a keyword too unless it lands in
                    // `**kwargs`. A decorator that may hand the definition other arguments than
                    // the call's (`fn(Session(), *args, **kwargs)`) binds none of them.
                    let as_written = cx.project.binds_call_arguments(decl);
                    let passing = if as_written {
                        self.bindings(call, decl, offset)
                    } else {
                        Bindings::unknown()
                    };
                    let mut bound: Vec<(u8, VarId)> = Vec::new();
                    // What the call hands the callee, by parameter: the arguments bound exactly
                    // and, at the position of `*args`, those the tuple holds; the callee keeps
                    // one of those only by keeping `*args`, and no parameter is it. A position
                    // from `*` unpacking on (slot `unpacked`) is not taken as handed exactly.
                    let mut handed_args: Vec<(u8, VarId)> = Vec::new();
                    let held_at = decl.varargs_param().and_then(|p| u8::try_from(p).ok());
                    let unpacked = call
                        .star_from
                        .map_or(usize::MAX, |s| offset + usize::from(s));
                    if let Some(recv) = handed_recv {
                        let at = if receiver_binds { Some(0) } else { held_at };
                        handed_args.extend(at.map(|p| (p, recv)));
                    }
                    for &(slot, a) in &passing.slots {
                        let exact = slot < unpacked;
                        let Some(slot) = decl.positional_param(slot) else {
                            handed_args.extend(held_at.filter(|_| exact).map(|p| (p, a)));
                            continue;
                        };
                        let mut o = self.origin(a);
                        o.binding = Some(self.arg_binding(a, loops));
                        handed.extend(self.handed_queue(key, slot, a));
                        if params.len() <= slot {
                            params.resize(slot + 1, ArgOrigin::default());
                        }
                        params[slot] = o;
                        if let Ok(slot) = u8::try_from(slot) {
                            bound.push((slot, a));
                            handed_args.extend(exact.then_some((slot, a)));
                        }
                    }
                    for &(_, v, pos) in &passing.keywords {
                        let Some(pos) = pos else { continue };
                        if params.len() <= pos {
                            params.resize(pos + 1, ArgOrigin::default());
                        }
                        // A value a partial object holds is no object of this function.
                        let v = match v {
                            KwArg::Var(v) => v,
                            KwArg::Held(fact) => {
                                params[pos] = ArgOrigin::default();
                                params[pos].binding = Some(ArgBinding {
                                    fact: fact.and_then(|f| self.kept_fact(f.clone())),
                                    ..ArgBinding::default()
                                });
                                continue;
                            }
                        };
                        params[pos] = self.origin(v);
                        params[pos].binding = Some(self.arg_binding(v, loops));
                        handed.extend(self.handed_queue(key, pos, v));
                        if let Ok(pos) = u8::try_from(pos) {
                            bound.push((pos, v));
                            handed_args.push((pos, v));
                        }
                    }
                    let around = loops.iter().fold(0, |m, lp| m | guards::loop_bit(lp));
                    if self.opt_in.waits {
                        handed_waits
                            .extend(bound.iter().map(|&(p, v)| (call.span, key.clone(), p, v)));
                    }
                    for (pos, c) in passing.defaults(call, decl, offset) {
                        if params.len() <= pos {
                            params.resize(pos + 1, ArgOrigin::default());
                        }
                        if self.opt_in.waits
                            && let Ok(param) = u8::try_from(pos)
                            && let Some(from) = timeout_of_fact(c)
                        {
                            let value = waits::Timeout {
                                from,
                                text: fact_text(c),
                                span: None,
                                default: true,
                            };
                            handed_defaults.push(waits::Handed {
                                span: call.span,
                                callee: key.clone(),
                                param,
                                value,
                            });
                        }
                        // A default is evaluated once, with the function: the same object at
                        // every call.
                        params[pos].binding = Some(ArgBinding {
                            fact: Some(Box::new(c.clone())),
                            stays_in_loops: around,
                            ..ArgBinding::default()
                        });
                    }
                    // Only the loops around the call read them (`ArgBinding::stays_in_loops`):
                    // outside any, a new tuple or dict binds as no argument does.
                    let collected = if loops.is_empty() {
                        Vec::new()
                    } else {
                        passing.collected(decl)
                    };
                    for (pos, collected) in collected {
                        // The receiver is the first item of the `*args` that holds it: a
                        // receiver heki knows nothing of is a new object in every loop.
                        let recv = (collected_recv.clone())
                            .filter(|_| decl.varargs_param() == Some(pos))
                            .map(|b| b.unwrap_or_default());
                        let items = recv
                            .into_iter()
                            .chain((collected.iter()).map(|v| self.arg_binding(*v, loops)));
                        let joined = items.fold(
                            ArgBinding {
                                derived_fresh: true,
                                stays_in_loops: around,
                                ..ArgBinding::default()
                            },
                            |mut b, one| {
                                b.derived_params |= one.derived_params;
                                b.stays_in_loops &= one.stays_in_loops;
                                b.holds_dropped |= one.holds_dropped;
                                b
                            },
                        );
                        if params.len() <= pos {
                            params.resize(pos + 1, ArgOrigin::default());
                        }
                        params[pos].binding = Some(joined);
                    }
                    if let Some(items) = call.per_item.filter(|_| as_written) {
                        items.bind(
                            &mut params,
                            offset + call.args.len(),
                            usize::from(decl.positional_params),
                        );
                    }
                    while params.last().is_some_and(ArgOrigin::is_empty) {
                        params.pop();
                    }
                    // The callables the callee calls of what it is handed, the functions of the
                    // members it calls of a module it is handed, and the elements it calls of a
                    // tuple it is handed, run at the call, when its body does
                    // (`Self::handed_callable`).
                    let calls_handed = decl.calls_params | decl.awaits_params;
                    let members = decl.calls_members.as_deref().unwrap_or_default();
                    let items = cx.project.function_calls_items(key);
                    if (calls_handed != 0 || !members.is_empty() || !items.is_empty())
                        && decl.runs_body_at_call(call.is_awaited)
                    {
                        let mask = |slot: u8| 1u64.checked_shl(u32::from(slot)).unwrap_or(0);
                        for &(slot, value) in &bound {
                            let called = (calls_handed & mask(slot) != 0)
                                .then(|| decl.awaits_params & mask(slot) != 0);
                            let members: Vec<(&str, bool)> = (members.iter())
                                .filter(|m| m.param == slot)
                                .map(|m| (&*m.name, m.awaited))
                                .collect();
                            let items: Vec<(Option<VarId>, bool)> = (items.iter())
                                .filter(|i| i.param == slot)
                                .map(|i| (self.tuple_element(value, i.item), i.awaited))
                                .collect();
                            if called.is_some() || !members.is_empty() || !items.is_empty() {
                                run_handed.push(HandedRun {
                                    callee: callees.len(),
                                    slot,
                                    value,
                                    called,
                                    members,
                                    items,
                                });
                            }
                        }
                    }
                    self.bind_captured(key, decl, &mut params);
                    if self.ownership && !offloaded {
                        handovers.push((decl, callees.len(), handed_args));
                    }
                    if !offloaded && self.opt_in.shared_state {
                        handed_state.extend(self.handed(
                            call.span,
                            callees.len(),
                            handed_recv.filter(|_| receiver_binds),
                            &bound,
                        ));
                        let globals = cx.project.default_globals(key);
                        if !globals.is_empty() {
                            handed_state.extend(self.handed_defaults(
                                call,
                                (key, decl, offset),
                                callees.len(),
                                &passing,
                                globals,
                            ));
                        }
                    }
                    if self.ownership {
                        let known = self.guards.facts_at(&self.guard_inputs(), bb);
                        returns.push(NewFrom {
                            callee: key.clone(),
                            empty_params: params_without_elements(&params),
                            at: CallTests::of_call(&params, &known),
                        });
                    }
                    // A copy of the exact length; the buffer keeps its room for the next call.
                    let mut exact = Vec::with_capacity(params.len());
                    exact.append(&mut params);
                    let bc = BoundCallee {
                        callee: key.clone(),
                        params: exact,
                    };
                    buffer = params;
                    if offloaded {
                        on_worker.push(bc);
                    } else {
                        callees.push(bc);
                        bindings.push((key.clone(), bound));
                    }
                }
                self.param_origins = buffer;
                self.pending_handed.extend(handed_waits);
                if !handed_defaults.is_empty() {
                    let facts = self.summary.waits.get_or_insert_with(Box::default);
                    facts.handed.extend(handed_defaults);
                }
                let inits: Vec<usize> = handovers.iter().map(|(_, i, _)| *i).collect();
                self.project_alloc(call, returns, &inits);
                if !handed_state.is_empty() {
                    self.summary.shared_state_mut().handed.extend(handed_state);
                }
                for (decl, i, handed_args) in handovers {
                    self.hand_over(call, decl, i, &handed_args);
                }
                // `@d def f` is `f = d(f)`: the call runs `d(f)`, which runs `f` on a worker.
                for symbol in offloaders {
                    let offloaded: Vec<VarId> = call.value.into_iter().collect();
                    let passed = Passed::written(&offloaded, &[], None);
                    self.external_call(
                        (bb, call.span),
                        symbol,
                        passed,
                        call.is_awaited,
                        true,
                        Runner::Caller,
                    );
                }
                // The site the hand-overs above name comes first; the worker's follows it.
                if callees.is_empty() {
                    self.worker_site(bb, on_worker, call);
                    return None;
                }
                let drives = any_async
                    && !call.is_awaited
                    && call.dst.is_some_and(|d| self.drives_manually(d));
                if let Some(events) = self.events.as_mut() {
                    events
                        .calls
                        .push((self.pos.0, self.pos.1, self.sites.len()));
                    // An `async` invalidator only runs when it is awaited or driven, and a
                    // generator's body only where it is iterated.
                    let invalidates = invalidates.unwrap_or(0);
                    if invalidates != 0 && (!any_async || call.is_awaited || drives) {
                        events
                            .invalidators
                            .push((self.pos.0, self.pos.1, invalidates));
                    }
                }
                let site = self.site(bb, CallTarget::Project(callees), call.is_awaited, call.span);
                if call.recv_is_self && self.f.block(bb).exc_target.is_some() {
                    self.summary
                        .caught_self_calls
                        .get_or_insert_default()
                        .extend(site.project_callees().iter().map(|bc| bc.callee.clone()));
                }
                let mut dispatch = self.dispatch(call, site.project_callees());
                if let Some(recv) = call.recv.as_ref().filter(|r| r.may_params != 0)
                    && self.contracts.is_some_and(|c| c.own_receiver_calls())
                    && site.project_callees().iter().any(|bc| {
                        self.cx
                            .project
                            .function_decl(&bc.callee)
                            .is_some_and(|d| d.is_classmethod || d.is_staticmethod)
                    })
                {
                    dispatch.get_or_insert_with(Box::default).recv_params = recv.may_params;
                }
                self.sites.push(CallSite {
                    recv_is_self: call.recv_is_self,
                    recv_is_super: call
                        .recv_var
                        .is_some_and(|v| matches!(self.val(v), Some(Val::Super(_)))),
                    // A builtin calling the callees per item uses what they return.
                    result_discarded: call.recv_is_self
                        && call.per_item.is_none()
                        && call.dst.is_some_and(|d| self.discards(d)),
                    drives_coroutine_manually: drives,
                    binds_recv: *binds_recv,
                    dispatch,
                    queues: (!handed.is_empty()).then(|| {
                        Box::new(SiteQueues {
                            while_full: None,
                            handed,
                        })
                    }),
                    constructs: call.constructs.clone(),
                    returned: if constructor || call.per_item.is_some() {
                        None
                    } else {
                        call.dst.and_then(|d| self.returned.get(&d).copied())
                    },
                    returned_flows: if constructor || call.per_item.is_some() {
                        None
                    } else {
                        (call.dst.and_then(|d| self.returned_result_flows(d))).map(Box::new)
                    },
                    // The instruction's completeness is its own call's (`Self::targets_complete`):
                    // the getters a call of a property's value runs, as a read of the property,
                    // never are complete.
                    complete: site.complete && call.dst.is_some(),
                    unlocked: site.unlocked && call.dst.is_some(),
                    ..site
                });
                let at = self.sites.len() - 1;
                self.worker_site(bb, on_worker, call);
                for run in run_handed {
                    let value = run.value;
                    let ran = |s: &mut Self, handing| {
                        (s.handed_callable(bb, handing, call)).is_some_and(|(_, complete)| complete)
                    };
                    let called = (run.called).map(|awaited| {
                        let handing = Handing::Param { value, awaited };
                        (self.handed_callable(bb, handing, call))
                            .is_some_and(|handed| self.name_helper(at, &run, handed))
                    });
                    // Every member gets its site, complete or not.
                    let mut members = (!run.members.is_empty()).then_some(true);
                    for &(name, awaited) in &run.members {
                        let complete = ran(
                            self,
                            Handing::Member {
                                value,
                                name,
                                awaited,
                            },
                        );
                        members = members.map(|all| all && complete);
                    }
                    // Every element gets its site; one that is not there is not known.
                    let mut items = (!run.items.is_empty()).then_some(true);
                    for &(element, awaited) in &run.items {
                        let complete = element
                            .is_some_and(|value| ran(self, Handing::Param { value, awaited }));
                        items = items.map(|all| all && complete);
                    }
                    let called = (called.zip(items))
                        .map(|(a, b)| a && b)
                        .or(called)
                        .or(items);
                    let arg = (self.sites[at].project_callees_mut()).and_then(|callees| {
                        callees
                            .get_mut(run.callee)?
                            .params
                            .get_mut(usize::from(run.slot))
                    });
                    if let Some(arg) = arg {
                        arg.handed |= called == Some(true);
                        arg.members_handed |= members == Some(true);
                    }
                }
                Some((at, bindings))
            }
            Callee::TooMany(_) | Callee::Unresolved => {
                self.summary.unknown_calls = true;
                self.effect_point(raises::Targets {
                    open: true,
                    ..raises::Targets::default()
                });
                None
            }
        }
    }

    /// The class line of the method's own class: what its `self` is an instance of.
    fn own_line(&self) -> Option<SharedLine> {
        self.own_line
            .get_or_init(|| {
                let owner = self.cx.owner_fqn(self.f)?;
                self.cx
                    .project
                    .is_project_class(&owner)
                    .then(|| self.cx.project.lineage(&owner))
            })
            .clone()
    }

    /// [`Dispatch::protocol`]: the project protocol the receiver `recv` is typed with, with the
    /// name of the member the call runs, when the protocol declares it: the method the site
    /// names (`attr` of `recv.attr`), which an implementation may hold under another name
    /// (`refresh = read`), else the member the first of `callees` is (a property's or an
    /// attribute's value is called by its `__call__`). The receiver tells it whatever the
    /// callees bind: a static method binds no receiver, and a class method binds the class.
    fn receiver_protocol<'b>(
        &self,
        recv: Option<VarId>,
        attr: Option<&'b str>,
        callees: &'b [BoundCallee],
    ) -> Option<(String, Cow<'b, str>)> {
        let project = self.cx.project;
        let first = &callees.first()?.callee;
        let protocol = self.typed_protocol(recv?)?;
        let method = attr.filter(|&a| {
            let key = project.mro_method(&protocol, a);
            (key.and_then(|k| project.function_decl(&k))).is_some_and(|d| !d.reads_as_property())
        });
        let name = method.map_or_else(
            || heki_semantic::mangling::member_name(&first.qualname),
            Cow::Borrowed,
        );
        project
            .protocol_declares(&protocol, &name)
            .then_some((protocol, name))
    }

    /// What the receiver of `call` tells about the implementations `callees` run
    /// ([`Dispatch`]): the receiver's class (the method's own `self`, a receiver of one project
    /// class, or the class a constructor call makes) when a callee is inherited from a proper
    /// base of it, and, on a parameter of the caller as itself (`self` too), the callees that
    /// are overrides of subclasses; for a receiver typed with a project protocol declaring the
    /// method, the protocol and, unless the callees are the protocol's own methods, the method's
    /// definition in it.
    fn dispatch(&self, call: &Call<'_>, callees: &[BoundCallee]) -> Option<Box<Dispatch>> {
        let project = self.cx.project;
        let through = self.receiver_protocol(call.recv_var, call.method, callees);
        let protocol = through.as_ref().map(|(p, _)| p.clone());
        // A receiver of no project class (`class` unknown, or the `self` of a method of a class
        // heki keeps no line of) is typed with no project protocol either.
        let members = self.receiver_members(call);
        let own;
        let class: &str = if call.recv_is_self {
            own = self.cx.owner_fqn(self.f)?;
            &own
        } else if let [member] = &members[..] {
            &member.class
        } else if !members.is_empty() {
            return self.union_dispatch(call, callees, &members);
        } else {
            // A class object typed `type[P]` is of no one class: the call is judged by `P`, as
            // one through an instance of it is.
            (call.constructs.as_deref())
                .or_else(|| call.recv.as_ref()?.typed_instance.as_deref())
                .or(protocol.as_deref())?
        };
        // The class of a method among the callees, as `(module, class qualname)`.
        fn class_of<'b>(project: &ProjectDecls, bc: &'b BoundCallee) -> Option<(&'b str, &'b str)> {
            let (owner, _) = bc.callee.qualname.rsplit_once('.')?;
            project
                .function_decl(&bc.callee)
                .is_some_and(|d| d.is_method)
                .then_some((bc.callee.module.as_str(), owner))
        }
        let class_of = |bc| class_of(project, bc);
        let is = |(module, owner): (&str, &str), fqn: &str| {
            fqn.strip_prefix(module)
                .and_then(|r| r.strip_prefix('.'))
                .is_some_and(|r| r == owner)
        };
        if members.is_empty() && callees.iter().filter_map(class_of).all(|c| is(c, class)) {
            // The protocol's own methods: no definition other than them to judge the call by.
            return protocol.map(|protocol| {
                Box::new(Dispatch {
                    protocol: Some(protocol),
                    ..Dispatch::default()
                })
            });
        }
        let line = if call.recv_is_self {
            self.own_line()?
        } else {
            project.lineage(class)
        };
        let in_line = |c: (&str, &str)| line.mro.iter().any(|m| is(c, m));
        let receiver = callees
            .iter()
            .filter_map(class_of)
            .any(|c| !is(c, class) && in_line(c))
            .then(|| Arc::clone(&line));
        let mut providers: Vec<(u16, SharedLine)> = Vec::new();
        let (receiver_param, receiver_field) =
            match call.recv.as_ref().and_then(|r| r.param.as_ref()) {
                _ if call.recv_is_self => (Some(0), None),
                Some((param, field)) => (Some(*param), field.as_deref().map(Box::from)),
                None => (None, None),
            };
        if receiver_param.is_some() {
            for (i, bc) in callees.iter().enumerate() {
                // A subclass's override runs only on an instance of the subclass, and the method
                // one class of a union runs only on an instance of that class. A method of a
                // class neither on the receiver's MRO nor deriving from its class (the
                // `__call__` of what an attribute of the receiver holds, a function a class body
                // binds from another class) runs on another object, or on any receiver, unless
                // the receiver's class is a protocol, whose implementations derive from nothing.
                let provider = match (class_of(bc), &members[..]) {
                    (_, [_, ..]) => self.member_provider(&members, bc, call),
                    (Some(c), []) if !in_line(c) => {
                        let provider = project.lineage(&format!("{}.{}", c.0, c.1));
                        (provider.derives_from(&line) || project.is_protocol(class))
                            .then_some(provider)
                    }
                    _ => None,
                };
                if let Some(provider) = provider
                    && let Ok(i) = u16::try_from(i)
                {
                    providers.push((i, provider));
                }
            }
        }
        let item_loops = call.recv_var.map_or(0, |recv| self.item_loops(recv));
        let item_overrides: Vec<u16> = (callees.iter().enumerate())
            .filter(|(_, bc)| item_loops != 0 && class_of(bc).is_some_and(|c| !in_line(c)))
            .filter_map(|(i, _)| u16::try_from(i).ok())
            .collect();
        let item_loops = if item_overrides.is_empty() {
            0
        } else {
            item_loops
        };
        let declared = through.and_then(|(p, name)| project.mro_method(&p, &name));
        let declared = declared.into_iter().collect();
        (receiver.is_some() || !providers.is_empty() || protocol.is_some() || item_loops != 0).then(
            || {
                Box::new(Dispatch {
                    receiver,
                    receiver_param: receiver_param
                        .filter(|_| !providers.is_empty())
                        .unwrap_or(0),
                    receiver_field: receiver_field.filter(|_| !providers.is_empty()),
                    of_union: !members.is_empty(),
                    providers,
                    item_loops,
                    item_overrides,
                    declared,
                    declared_call: false,
                    protocol,
                    recv_params: 0,
                })
            },
        )
    }

    /// The methods the project protocols `recv` is typed with declare, one per protocol of a
    /// union: the first of `names` it declares, which Python runs (`bool(x)` runs `__bool__`, or
    /// `__len__` of a protocol without one). A class beside them is passed over, as it is where implementations
    /// run (`c: Closer | IO[str]`): one with a method heki models makes a call site. Off a class
    /// object (`type(c)`) a property is the property itself, and an operator the metaclass's.
    fn declarations(&self, recv: VarId, names: &[&str], how: Declared) -> Vec<FuncKey> {
        let project = self.cx.project;
        let protocols: Vec<String> = match self.val(recv).map(Val::closed) {
            Some(Val::Inst(class, _)) => vec![class.clone()],
            Some(Val::Union(classes)) => classes.iter().cloned().collect(),
            _ if matches!(how, Declared::Getter | Declared::Special) => Vec::new(),
            _ => self.protocol_type_of(recv).into_iter().collect(),
        };
        (protocols.iter())
            .filter_map(|p| {
                let name = names.iter().find(|n| project.protocol_declares(p, n))?;
                project.mro_method(p, name)
            })
            .collect()
    }

    /// The site, with no callees, of a use at `span` of a member of `recv` (the first of `names`
    /// its protocol declares) that heki knows only by the declarations of protocols ([`Self::declarations`]), when a contract
    /// judges calls and they declare what `how` uses.
    fn declared_site(
        &self,
        recv: VarId,
        names: &[&str],
        span: Span,
        how: Declared,
    ) -> Option<CallSite> {
        if !self.contracts.is_some_and(|c| c.declared_calls()) {
            return None;
        }
        let declared = self.declarations(recv, names, how);
        let fits = |k: &FuncKey| {
            let decl = self.cx.project.function_decl(k);
            decl.is_some_and(|d| d.reads_as_property()) == (how == Declared::Getter)
        };
        if declared.is_empty() || !declared.iter().all(fits) {
            return None;
        }
        let protocol = (self.typed_protocol(recv)).or_else(|| self.protocol_type_of(recv));
        let dispatch = Dispatch {
            declared,
            declared_call: how != Declared::HandedOn,
            protocol,
            recv_params: self.origin(recv).may_params,
            ..Dispatch::default()
        };
        Some(CallSite {
            dispatch: Some(Box::new(dispatch)),
            ..self.handed_site(span, self.shape.loop_depth(self.pos.0), Vec::new(), None)
        })
    }

    /// Keep a call heki knows only by a declaration ([`Self::declared_site`]). Returns whether it
    /// is one.
    fn declared_call(&mut self, recv: VarId, names: &[&str], span: Span, how: Declared) -> bool {
        let site = self.declared_site(recv, names, span, how);
        let is_one = site.is_some();
        self.declared_calls.extend(site);
        is_one
    }

    /// Keep the call `call` of `name` ([`Self::call_inst`]), which runs no implementation heki
    /// lists, by the declaration of the protocol its receiver is typed with.
    fn called_by_declaration(&mut self, name: &str, call: &Call<'_>) {
        if !self.contracts.is_some_and(|c| c.declared_calls()) {
            return;
        }
        let method = match call.value {
            Some(value) => self.bound_method(value),
            None => call.recv_var.map(|recv| (recv, name.to_owned())),
        };
        if let Some((recv, name)) = method {
            self.declared_call(recv, &[&name], call.span, Declared::Called);
        }
    }

    /// The classes `call`'s receiver holds an instance of one of: the class of a union the call
    /// one of them runs is made on (`Call::member`), or each class of a union the receiver holds
    /// besides `None`, with whether it holds an instance of exactly that class. Empty for a
    /// receiver of one class, or of a union with a protocol, which [`Self::dispatch`] reads by
    /// its implementations.
    fn receiver_members(&self, call: &Call<'_>) -> Vec<UnionMember> {
        if let Some(member) = call.member {
            return vec![member.clone()];
        }
        let Some(Val::Union(members)) = call.recv_var.and_then(|v| self.val(v)) else {
            return Vec::new();
        };
        let classes: Vec<&String> = (members.iter())
            .filter(|c| *c != "builtins.NoneType")
            .collect();
        if classes.len() < 2 || classes.iter().any(|c| self.cx.project.is_protocol(c)) {
            return Vec::new();
        }
        (classes.into_iter())
            .map(|c| UnionMember {
                class: c.clone(),
                exact: members.is_exact(c),
            })
            .collect()
    }

    /// What a call of `name` on a receiver holding an instance of one of `members`
    /// ([`Self::receiver_members`]) runs the function `key` on: an instance of the one member
    /// whose own MRO finds it for the name (also through a class-body assignment, `flush =
    /// close`), or of a subclass of the one member whose subclasses hold it: of the class
    /// defining it when no instance of the member outside that class runs it (`flush =
    /// Local.flush` in another subclass). A function several members may run runs on any of
    /// them, as does every target of a call on a member an instance of which may run a target
    /// heki does not list (a method bound after the body or on the instance, a base heki knows
    /// nothing of, more subclasses than the dispatch limit where the member's targets leave out
    /// what one runs), as [`TypeCtx::member_targets`] reads each member. A member no instance of
    /// which has an attribute of the name runs none.
    fn runs_on<'m>(&self, members: &'m [UnionMember], key: &FuncKey, name: &str) -> RunsOn<'m> {
        let (cx, project) = (self.cx, self.cx.project);
        let mut holding: Vec<(&UnionMember, bool)> = Vec::new();
        for m in members {
            let Some(own) = cx
                .member_targets(&m.class, name, MemberReach::Exact)
                .runs(key)
            else {
                return RunsOn::Several;
            };
            let any = match m.exact {
                true => Some(own),
                false => cx
                    .member_targets(&m.class, name, MemberReach::Any)
                    .runs(key),
            };
            let Some(any) = any else {
                return RunsOn::Several;
            };
            holding.extend(any.then_some((m, own)));
        }
        match holding[..] {
            [(member, true)] => RunsOn::Member(member),
            [(member, false)] => {
                // An override of a subclass of the member: on an instance of that subclass when
                // the function is a method of it no instance of the member outside it runs.
                let owner = (key.qualname.rsplit_once('.'))
                    .map(|(owner, _)| format!("{}.{owner}", key.module))
                    .filter(|o| project.lineage(o).mro.contains(&member.class))
                    .filter(|o| {
                        let outside = MemberReach::Outside(o.clone());
                        cx.member_targets(&member.class, name, outside).runs(key) == Some(false)
                    });
                RunsOn::Override(owner.unwrap_or_else(|| member.class.clone()))
            }
            _ => RunsOn::Several,
        }
    }

    /// The provider of `bc` on a receiver holding an instance of one of `members`: the class it
    /// runs on ([`Self::runs_on`]), none for a call naming no method.
    fn member_provider(
        &self,
        members: &[UnionMember],
        bc: &BoundCallee,
        call: &Call<'_>,
    ) -> Option<SharedLine> {
        let project = self.cx.project;
        match self.runs_on(members, &bc.callee, call.method?) {
            RunsOn::Member(member) => Some(project.lineage(&member.class)),
            RunsOn::Override(class) => Some(project.lineage(&class)),
            RunsOn::Several => None,
        }
    }

    /// [`Self::dispatch`] of a call on a receiver holding an instance of one of several classes
    /// `members` no single class covers: on a parameter of the caller as itself, each callee
    /// runs only on an instance of the class it runs on ([`Self::runs_on`]).
    fn union_dispatch(
        &self,
        call: &Call<'_>,
        callees: &[BoundCallee],
        members: &[UnionMember],
    ) -> Option<Box<Dispatch>> {
        let (param, field) = call.recv.as_ref()?.param.as_ref()?;
        let providers: Vec<(u16, SharedLine)> = (0u16..)
            .zip(callees)
            .filter_map(|(i, bc)| Some((i, self.member_provider(members, bc, call)?)))
            .collect();

        (!providers.is_empty()).then(|| {
            Box::new(Dispatch {
                providers,
                receiver_param: *param,
                receiver_field: field.as_deref().map(Box::from),
                of_union: true,
                ..Dispatch::default()
            })
        })
    }

    /// [`Dispatch::item_loops`] of a call on `recv` at the current instruction: the loop around
    /// it whose item `recv` is, the loop's target or a part of it the target unpacks (`for name,
    /// plugin in plugins.items():`).
    fn item_loops(&self, recv: VarId) -> u64 {
        let shape = self.shape;
        let mut item = shape.copy_root(recv);
        if let Some(Inst {
            kind:
                InstKind::SubscriptLoad {
                    obj,
                    index,
                    is_slice: false,
                    ..
                },
            span,
        }) = shape.inst(item)
            && crate::consumption::is_unpacking(shape, *index, *span)
        {
            item = shape.copy_root(*obj);
        }
        let header = match shape.defining(item) {
            Some((
                header,
                Inst {
                    kind: InstKind::IterNext { .. },
                    ..
                },
            )) => header,
            _ => return 0,
        };
        (self.loops_around(self.pos.0).iter())
            .filter(|lp| lp.header == header)
            .fold(0, |mask, lp| mask | guards::loop_bit(lp))
    }

    /// The site of `callees` an offloading API runs on a worker thread for `call`
    /// (`Runner::Worker`). The offloading decorators wrap the function in an `async` callable
    /// (`sync_to_async`, `asyncify`): calling it returns a coroutine, which starts the worker
    /// once it runs.
    fn worker_site(&mut self, bb: BlockId, callees: Vec<BoundCallee>, call: &Call<'_>) {
        if callees.is_empty() {
            return;
        }
        if let Some(events) = self.events.as_mut() {
            events
                .calls
                .push((self.pos.0, self.pos.1, self.sites.len()));
        }
        let site = self.site(bb, CallTarget::Project(callees), false, call.span);
        self.sites.push(CallSite {
            recv_is_self: call.recv_is_self,
            runner: Runner::Worker,
            worker_unstarted: self.never_runs(call),
            ..site
        });
    }

    /// Whether the caller never runs the coroutine `call` returns: the call is not awaited, and
    /// nothing reads its value but copies of it and the caller's `return`. Any other use (an
    /// `await` later, `asyncio.gather`, a task, a list of coroutines, a callee it is passed to)
    /// may run it.
    fn never_runs(&self, call: &Call<'_>) -> bool {
        if call.is_awaited {
            return false;
        }
        let uses = |v: VarId| self.uses.get(&v).into_iter().flatten();
        let copy_of = |u: &&InstKind| match u {
            InstKind::Copy { dst, .. } => Some(*dst),
            _ => None,
        };
        let read = heki_ir::walk::reach(
            &self.walk_budget,
            call.dst,
            |v, next| next.extend(uses(v).filter_map(copy_of)),
            |v| {
                let used = uses(v).any(|u| copy_of(u).is_none());
                if used || self.flow_uses().contains(&v) && !self.only_returned(v) {
                    heki_ir::walk::Visit::Stop(())
                } else {
                    heki_ir::walk::Visit::Expand
                }
            },
        );
        read == Answer::Known(None)
    }

    /// Whether no phi and no terminator but a `return` reads `v`.
    fn only_returned(&self, v: VarId) -> bool {
        self.f.blocks.iter().all(|b| {
            let merged = (b.phis.iter()).any(|p| p.incoming.iter().any(|(_, x)| *x == v));
            let tested = matches!(
                b.terminator,
                Terminator::Branch { cond, .. } | Terminator::Raise(Some(cond)) if cond == v
            );
            !merged && !tested
        })
    }

    /// A callable the callees of `call` run at the call ([`Handing`]), when it is a project
    /// function, a bound method, a nested function or lambda of a name of its own, or (but for an
    /// offloading API that passes it the call's own arguments) a `functools.partial` of one, which
    /// passes the arguments it holds first: an offloading API's (`asyncio.to_thread(f, *args)`,
    /// `loop.run_in_executor(None, f, *args)`, `ex.submit(f, *args)`) on a worker, with the
    /// positional arguments after it (keyword arguments are left unbound: some APIs forward them,
    /// others take their own), or once per item of them (`ex.map(f, xs)`); a sync-facade API's
    /// (`AsyncSession.run_sync(f, *args)`) on the caller's thread, with the facade first and the
    /// arguments left unbound; the one a builtin calls once per item (`map(f, xs)`, `sorted(xs,
    /// key=f)`) on the caller's thread; and the one a project callee calls through the parameter
    /// it binds (`Runner::Helper`), with its arguments unknown, awaited when the callee awaits it,
    /// when calling it runs its bodies (no generator function, no `async def` the callee does not
    /// await; a function an offloading decorator runs on a worker gets the worker's site). A
    /// callable run per item takes the items as its arguments (`Self::passed_items`). A class run
    /// per item or handed to a project function constructs objects there, which is not modeled.
    /// Returns the site and whether it names every function the value can be.
    fn handed_callable(
        &mut self,
        bb: BlockId,
        handing: Handing<'_>,
        call: &Call<'_>,
    ) -> Option<(usize, bool)> {
        let member = match handing {
            Handing::Member { name, .. } => Some(name),
            _ => None,
        };
        let (callable, passed, runner, per_item, api, awaited) = match handing {
            Handing::Param { value, awaited } | Handing::Member { value, awaited, .. } => {
                (value, &[][..], Runner::Helper, None, "", awaited)
            }
            Handing::Api(symbol) => {
                let facade = || {
                    let k = usize::from(self.cx.catalog(symbol)?.sync_facade_arg?);
                    if call.star_from.is_some_and(|s| usize::from(s) <= k) {
                        return None;
                    }
                    Some(*call.args.get(k)?)
                };
                let per_item_call = || {
                    let (args, kwargs) = (call.args, call.kwargs);
                    crate::consumption::per_item_callable(symbol, args, kwargs, call.star_from)
                };
                let (callable, passed, runner, per_item) =
                    match offloaded_callable(self.cx.kb, symbol, call.args, call.star_from) {
                        Some(Offloaded::Call(callable, first)) => {
                            (callable, &call.args[first..], Runner::Worker, None)
                        }
                        Some(Offloaded::PerItem(p)) => {
                            (p.callable, &[][..], Runner::Worker, Some(p))
                        }
                        None => match facade() {
                            Some(callable) => (callable, &[][..], Runner::SyncFacade, None),
                            None => {
                                let p = per_item_call()?;
                                (p.callable, &[][..], Runner::PerItem, Some(p))
                            }
                        },
                    };
                (callable, passed, runner, per_item, symbol, false)
            }
        };
        // An API returning a coroutine starts the worker once the coroutine runs
        // (`asyncio.to_thread(f)`); a pool's `submit` and `map` start it at the call.
        let worker_entry = (runner == Runner::Worker)
            .then(|| self.cx.kb.lookup(api))
            .flatten();
        let worker_unstarted =
            worker_entry.is_some_and(EcosystemEntry::returns_coroutine) && self.never_runs(call);
        // An API's callable is one of the call's arguments.
        let position = (runner != Runner::Helper)
            .then(|| call.args.iter().position(|a| *a == callable))
            .flatten()
            .and_then(|i| u8::try_from(i).ok());
        // The site of a worker that takes the call's own arguments after the callable is matched
        // again to them (`MUT202`, `heki_rules::mut_rules::site_call`), which the arguments a
        // partial object holds would shift: a partial is followed for the other APIs only.
        let takes_call_args = runner == Runner::Worker && per_item.is_none();
        let partial = (!takes_call_args && member.is_none())
            .then(|| self.partial(callable))
            .flatten();
        let target = partial.as_ref().map_or(callable, |p| p.callable);
        // A class run per item, or handed to a project function, constructs objects there: what
        // the call returns is not the new object, and that construction is not modeled. The
        // facts of a lambda that shares its name are those of every lambda of the name.
        if (per_item.is_some() || runner == Runner::Helper)
            && (self.class_called(target).is_some() || self.shares_its_name(target))
        {
            return None;
        }
        let (callee, recv_var) = match member {
            Some(name) => (self.module_function(callable, name)?, Some(callable)),
            None => self.callable_callee(target),
        };
        let worker = worker_entry.map(|entry| self.offload_target(entry, call));
        // A getter takes one argument. A multi-input map passes all its items together,
        // and an accumulator or an unpacked item is not the item itself.
        if let (Some(per_item), Callee::External(symbol)) = (&per_item, &callee)
            && let Some(class) = Getter::class_called(symbol)
            && !worker_unstarted
            && per_item.passed == ItemArgs::OnePerIterable
        {
            let callback = GetterRun {
                per_item: Some(PerItem {
                    api: api.to_owned(),
                    items: per_item.items.clone(),
                }),
                worker,
                position,
            };
            let getter = self.getter_of(target);
            if matches!(api, "builtins.min" | "builtins.max")
                && call.args.len() > 1
                && call.star_from.is_none()
            {
                // With several arguments the builtin compares the arguments themselves.
                for &arg in call.args {
                    self.getter_reads(
                        class,
                        getter.as_ref(),
                        ReadOn::Var(arg),
                        call.span,
                        Some(&callback),
                        None,
                    );
                }
            } else if let [iterable] = self.per_item_iterables(call, per_item).as_slice() {
                let item = match self.cx.items(self.inferred.ty(*iterable)) {
                    Elem::Of(t) => Some(t),
                    Elem::Empty | Elem::Unknown => None,
                };
                self.getter_reads(
                    class,
                    getter.as_ref(),
                    ReadOn::Item(*iterable, item),
                    call.span,
                    Some(&callback),
                    None,
                );
            }
        } else if takes_call_args
            && !worker_unstarted
            && let Callee::External(symbol) = &callee
            && let Some(class) = Getter::class_called(symbol)
            && let ([arg], None) = (passed, call.star_from)
            // A unary getter accepts no keywords. Some APIs take their own
            // options, like the limiter of anyio.to_thread.run_sync.
            && (call.kwargs.is_empty()
                || worker_entry.and_then(|e| e.result_of).is_some_and(|of| !of.keywords))
        {
            let callback = GetterRun {
                per_item: None,
                worker,
                position,
            };
            self.getter_reads(
                class,
                self.getter_of(target).as_ref(),
                ReadOn::Var(*arg),
                call.span,
                Some(&callback),
                None,
            );
        }
        // A generator function's body runs where what it returns is iterated, and an `async
        // def`'s where its coroutine is awaited: a callee calling it without awaiting runs neither.
        // A function an offloading decorator runs on a worker gets the worker's site below.
        let cx = self.cx;
        let body_runs = |key: &FuncKey| {
            (cx.project.function_decl(key))
                .is_some_and(|d| !d.is_generator && (!d.is_async || awaited))
        };
        let Callee::Project(targets, _) = &callee else {
            if member.is_none()
                && runner != Runner::Helper
                && !worker_unstarted
                && self.opt_in.blind_spots
            {
                self.note_blind_callable(bb, target, &callee, (call, runner));
            }
            // The API calls the bound method: no reference hands it on.
            if self.contracts.is_some_and(|c| c.declared_calls())
                && let Some((recv, name)) = self.bound_method(target)
                && member.is_none()
                && (runner != Runner::Helper
                    || (self.declarations(recv, &[&name], Declared::Called).iter()).all(body_runs))
                && self.declared_call(recv, &[&name], call.span, Declared::Called)
            {
                self.handed.extend(call.dst.map(|dst| (dst, callable)));
                self.handed
                    .extend(partial.iter().flat_map(|p| p.calls.iter().copied()));
            }
            return None;
        };
        if runner == Runner::Helper && !targets.iter().all(body_runs) {
            return None;
        }
        let complete = match member {
            Some(name) => {
                let value = self.val(callable);
                (self.cx).method_targets_complete(value, name, &callee)
                    && !self.cx.stored_callable_on(value, name)
                    && !self.cx.of_unknown_construction(value)
            }
            None => self.callable_targets_complete(target, &callee),
        };
        let (recv, recv_is_self) = match recv_var {
            Some(r) => {
                let (origin, is_self) = self.receiver(r, bb);
                (Some(origin), is_self)
            }
            None => (None, false),
        };
        if self.references && member.is_none() {
            // The API calls the callable, and a partial object the one it holds: their sites
            // are calls, not references (`Self::reference_sites`).
            self.handed.extend(call.dst.map(|dst| (dst, callable)));
            self.handed
                .extend(partial.iter().flat_map(|p| p.calls.iter().copied()));
        }
        let (held, kwargs, open) = partial.map_or((Vec::new(), Vec::new(), false), |p| {
            (p.args, p.kwargs, p.open)
        });
        let after = call.args.len() - passed.len();
        let items = per_item
            .as_ref()
            .map(|p| self.passed_items(bb, call, p, open));
        // Where the positions the call binds end: at the first argument `*` unpacks (in the
        // partial object or among the worker's arguments), or after the held arguments where
        // the API passes the facade or items of a size not known.
        let star_from = match runner {
            _ if open => Some(held.len()),
            _ if takes_call_args => call
                .star_from
                .filter(|_| !passed.is_empty())
                .map(|s| usize::from(s) - after + held.len()),
            Runner::SyncFacade if held.is_empty() => None,
            _ if items.as_ref().is_some_and(|i| i.positions.is_some()) => None,
            _ => Some(held.len()),
        }
        .map(|s| u8::try_from(s).unwrap_or(u8::MAX));
        let args: Vec<VarId> = if open {
            held
        } else {
            held.into_iter().chain(passed.iter().copied()).collect()
        };
        let held = match member {
            Some(name) => (self.cx).method_keywords(self.val(callable), name),
            None => self.held_keywords(target),
        };
        let handed = Call {
            dst: call.dst,
            value: member.is_none().then_some(target),
            recv,
            recv_var,
            args: &args,
            kwargs: &kwargs,
            star_from,
            // A worker's arguments are the call's own after the callable; the others are the
            // arguments a partial holds.
            args_at: takes_call_args.then_some(after),
            is_awaited: awaited,
            recv_is_self,
            constructs: None,
            per_item: items.as_ref(),
            held: &held,
            span: call.span,
            member: None,
            method: None,
        };
        let per_item = per_item.map(|p| {
            Box::new(PerItem {
                api: api.to_owned(),
                items: p.items,
            })
        });
        let (site, _) = self.call(bb, &callee, &handed)?;
        let handed_site = &mut self.sites[site];
        handed_site.runner = runner;
        handed_site.handed_callable = position.map(|position| HandedCallable {
            position: Some(position),
            binding: CallbackBinding::Direct,
        });
        handed_site.per_item = per_item;
        if let Some(target) = worker {
            run_on_worker(&mut self.sites[site..], target, worker_unstarted);
        }
        Some((site, complete))
    }

    /// [`EffectSummary::param_calls`]: of each parameter the declaration counts the function's
    /// calls of in `FunctionDecl::calls_params`, the guards every one of its own calls needs,
    /// whether one that can be no other value returned whenever the function returns normally,
    /// and the calls handing it on as itself ([`HandedOn`]), whose callees' facts the final
    /// summary joins. None where a nested function may read the parameters through its cells, or
    /// for a parameter a call hands on as one of other values.
    fn param_call_facts(&mut self) {
        let Some(decl) = self.cx.project.function_decl(self.key) else {
            return;
        };
        let handed = decl.hands_on_params();
        let counted = if handed == u64::MAX {
            0
        } else {
            decl.calls_params
        };
        if counted == 0 {
            return;
        }
        let mut calls: BTreeMap<u8, ParamCall> = BTreeMap::new();
        let mut handed_on: BTreeMap<u8, Vec<(Span, bool)>> = BTreeMap::new();
        let mut mixed = 0u64;
        let cx = self.guard_inputs();
        for bb in &self.f.blocks {
            for (index, inst) in bb.insts.iter().enumerate() {
                let returned =
                    || (self.must_run.get(&(bb.id, index))).is_some_and(|run| run.returned);
                let (callee, args, kwargs, star_from) = match &inst.kind {
                    InstKind::Call {
                        callee_var,
                        args,
                        kwargs,
                        star_from,
                        ..
                    } => (*callee_var, args, kwargs, *star_from),
                    InstKind::MethodCall {
                        args,
                        kwargs,
                        star_from,
                        ..
                    } => (None, args, kwargs, *star_from),
                    _ => continue,
                };
                let before_star = star_from.map_or(args.len(), |s| args.len().min(usize::from(s)));
                let passed = args[..before_star]
                    .iter()
                    .chain(kwargs.iter().map(|(_, v)| v));
                for arg in passed {
                    let may =
                        crate::resolver::own_params(self.shape, self.f, *arg) & counted & handed;
                    match crate::resolver::sole_param(self.shape, self.f, *arg) {
                        Some(p) if may == 1u64 << p => {
                            handed_on
                                .entry(p)
                                .or_default()
                                .push((inst.span, returned()));
                        }
                        _ => mixed |= may,
                    }
                }
                let Some(callee) = callee else {
                    continue;
                };
                let params = crate::resolver::own_params(self.shape, self.f, callee) & counted;
                if params == 0 {
                    continue;
                }
                let guards = self.guards.occurrence(&cx, bb.id);
                // A callee that may also be another value (`if not enabled: fn = noop`) does not
                // prove the parameter is called.
                let returned =
                    crate::resolver::sole_param(self.shape, self.f, callee).is_some() && returned();
                for k in (0..64u8).filter(|k| params & (1u64 << k) != 0) {
                    match calls.entry(k) {
                        std::collections::btree_map::Entry::Vacant(slot) => {
                            slot.insert(ParamCall {
                                guards: guards.clone(),
                                on_every_return: returned,
                                handed_on: None,
                            });
                        }
                        std::collections::btree_map::Entry::Occupied(slot) => {
                            let call = slot.into_mut();
                            call.guards.join(&guards);
                            call.on_every_return |= returned;
                        }
                    }
                }
            }
        }
        for p in (0..64u8).filter(|p| counted & handed & (1u64 << p) != 0) {
            let on = handed_on.remove(&p).unwrap_or_default();
            if mixed & (1u64 << p) != 0 || on.is_empty() {
                calls.remove(&p);
                continue;
            }
            let own = calls.contains_key(&p);
            calls.entry(p).or_default().handed_on = Some(Box::new(HandedOn { own, calls: on }));
        }
        self.summary.param_calls = (!calls.is_empty()).then(|| Box::new(calls));
    }

    /// Name the project callee `run` binds at the call of site `at` on the site `handed` made of
    /// what the callee runs through the parameter (`CallSite::handed_by`). Returns whether that
    /// site names every function the value can be.
    fn name_helper(
        &mut self,
        at: usize,
        run: &HandedRun<'_>,
        (site, complete): (usize, bool),
    ) -> bool {
        let callees = self.sites[at].project_callees();
        let sole = callees.len() == 1;
        let named = callees.get(run.callee).cloned();
        self.sites[site].handed_by = named.map(|helper| {
            Box::new(HandedBy {
                helper,
                param: run.slot,
                complete: complete && sole,
            })
        });
        complete
    }

    /// A project function handed to the library call `call` of `symbol` that calls it without
    /// awaiting what it returns (`OptInTables::unawaited_handoffs`): the callable the catalog
    /// names (`heki_kb::EffectiveEcosystemKb::unawaited_callable`), through a
    /// `functools.partial` object and a bound method. A class constructs an object instead.
    fn unawaited_handoff(&mut self, bb: BlockId, symbol: &str, call: &Call<'_>) {
        let catalog = self.cx.catalog(symbol);
        let Some(slot) = catalog.and_then(|entry| self.cx.kb.unawaited_callable(entry)) else {
            return;
        };
        let Some(callable) = call.passed().var((slot.arg, slot.param.as_deref())) else {
            return;
        };
        let target = self.partial(callable).map_or(callable, |p| p.callable);
        if self.class_called(target).is_some() {
            return;
        }
        let (callee, bound) = self.callable_callee(target);
        let complete = self.callable_targets_complete(target, &callee);
        let Callee::Project(callees, _) = callee else {
            return;
        };
        let one_thread = (slot.one_thread && self.opt_in.guarded).then(|| {
            let steps = (self.one_thread_steps)
                .get_or_init(|| Budget::of_function("heki_effect::summary::one_thread", self.f));
            let self_calls = |recv: VarId, method: &str| match self.method_callee(recv, method) {
                Callee::Project(keys, _) => Some(keys).filter(|keys| !keys.is_empty()),
                _ => None,
            };
            Box::new(guarded::one_thread(
                self.cx,
                self.shape,
                &self.types,
                bb,
                call.dst,
                bound,
                &self_calls,
                steps,
            ))
        });
        if one_thread.is_some() {
            self.thread_objects.extend(call.dst);
        }
        self.unawaited.push(UnawaitedHandoff {
            span: call.span,
            api: symbol.to_owned(),
            callees,
            tests_result: slot.tests_result,
            hands_back: slot.hands_back,
            runs_on: match catalog.map(|entry| self.offload_target(entry, call)) {
                Some(OffloadsTo::Process) => Some(heki_kb::RunsOn::Process),
                _ => slot.runs_on,
            },
            complete,
            one_thread,
        });
    }

    /// Where the worker of the offloading API `entry` runs the callable it is handed at `call`:
    /// where the entry says, or, for an API naming its executor, where that executor runs it
    /// ([`Self::executor_target`]).
    fn offload_target(&self, entry: &EcosystemEntry, call: &Call<'_>) -> OffloadsTo {
        let Some(arg) = entry.offloads_executor_arg else {
            return entry.offloads_to;
        };
        let executor = call.passed().var((Some(arg), None));
        executor.map_or(OffloadsTo::ThreadOrProcess, |e| self.executor_target(e))
    }

    /// Where the executor `executor` runs what it is handed: `None` is the loop's default
    /// executor, a thread pool; an executor of a class runs it as [`Self::pool_target`] says, an
    /// executor that may be of several classes as each of them does, and one of a class heki does
    /// not know on a thread or in a process.
    fn executor_target(&self, executor: VarId) -> OffloadsTo {
        if self.constant(executor) == Some(&ConstLiteral::None) {
            return OffloadsTo::Thread;
        }
        let classes: &[String] = match self.val(executor) {
            Some(Val::Inst(class, _)) => std::slice::from_ref(class),
            Some(Val::Union(classes)) => classes,
            _ => &[],
        };
        (classes.iter())
            .map(|class| self.pool_target(class))
            .reduce(OffloadsTo::join)
            .unwrap_or(OffloadsTo::ThreadOrProcess)
    }

    /// Where an executor of `class` runs what it is handed: `run_in_executor` calls the
    /// executor's `submit`, so where the `submit` entry of the first class along its MRO with one
    /// says; on a thread or in a process when no class has one.
    fn pool_target(&self, class: &str) -> OffloadsTo {
        let submit = |c: &str| {
            let entry = self.cx.catalog(&format!("{c}.submit"))?;
            entry.offloads_blocking_arg.map(|_| entry.offloads_to)
        };
        submit(class)
            .or_else(|| (self.cx.project.mro_of(class).iter()).find_map(|c| submit(c)))
            .unwrap_or(OffloadsTo::ThreadOrProcess)
    }

    /// What a builtin or a pool passes the callable it calls once per item (`CallSite::per_item`):
    /// items of the iterables, which it does not construct. After a partial object's `*` unpacking,
    /// where they land is not known.
    fn passed_items(
        &self,
        bb: BlockId,
        call: &Call<'_>,
        per_item: &PerItemCall,
        open: bool,
    ) -> PassedItems {
        let loops = self.loops_around(bb);
        let iterables = self.per_item_iterables(call, per_item);
        PassedItems {
            bit: per_item_bit(self.shape.loop_depth(bb)),
            passed: per_item.passed,
            positions: match (per_item.passed, &per_item.items) {
                (ItemArgs::Elements, _) | (_, Items::Unpacked) => None,
                (ItemArgs::AfterAccumulator, _) => Some(2),
                // `max(a, b, key=f)` passes one value at a time.
                (ItemArgs::OnePerIterable, _) => Some(iterables.len().max(1)),
            },
            // An item is not its iterable: neither a constant, an input of the caller, nor an
            // instance of the iterable's class.
            items: iterables
                .iter()
                .filter(|_| !open)
                .map(|it| self.derived_binding(*it, loops))
                .collect(),
        }
    }

    fn derived_binding(&self, root: VarId, loops: &[&NaturalLoop]) -> ArgBinding {
        ArgBinding {
            fact: None,
            input: None,
            param_class: None,
            ..self.arg_binding(root, loops)
        }
    }

    /// A variable can itself be a long path below a parameter. Charge the
    /// names before copying them into the origin and its argument binding.
    fn getter_variable(&self, v: VarId, bb: BlockId, budget: &Budget) -> (ArgOrigin, bool) {
        let paths = [
            self.param_alias.get(&v).and_then(|(_, path)| path.as_ref()),
            self.param_copy_alias
                .get(&v)
                .and_then(|(_, path)| path.as_ref()),
            self.param_slot_alias
                .get(&v)
                .map(|(_, Slot::Attr(a) | Slot::Key(a))| a),
            self.self_attr_alias.get(&v),
            self.obj_attr_alias.get(&v).map(|field| &field.attr),
        ];
        if paths
            .into_iter()
            .flatten()
            .all(|name| budget.take(1 + name.len()))
        {
            self.bind_receiver(v, bb, self.origin_with_paths(v, Some(budget)))
        } else {
            let origin = ArgOrigin {
                binding: Some(self.derived_binding(v, self.loops_around(bb))),
                ..ArgOrigin::default()
            };
            (origin, false)
        }
    }

    /// Like a callback parameter in `PassedItems::bind`, an item and the objects it
    /// holds already exist when the getter's per-item loop runs. A property on
    /// an item's field can change the parameter without changing an entry itself.
    fn getter_receiver(
        &self,
        bb: BlockId,
        receiver: Option<GetterReceiver>,
    ) -> ((ArgOrigin, bool), Option<VarId>) {
        let budget = || {
            self.receiver_paths
                .get_or_init(|| Budget::of_function("summary::receiver_paths", self.f))
        };
        let entry = matches!(receiver, Some(GetterReceiver::Item(_)));
        let (root, step, param) = match receiver {
            Some(GetterReceiver::Var(v)) => {
                return (self.getter_variable(v, bb, budget()), Some(v));
            }
            Some(GetterReceiver::Item(it) | GetterReceiver::ItemField(it)) => {
                (it, ItemStep::Items(None), None)
            }
            Some(GetterReceiver::Field(v, name)) => {
                let param = self
                    .param_alias
                    .get(&v)
                    .or_else(|| self.param_copy_alias.get(&v))
                    .filter(|(_, path)| {
                        path.as_ref()
                            .is_none_or(|attr| budget().take(1 + attr.len()))
                    })
                    .map(|(i, path)| (*i, Some(path.clone().unwrap_or(name))));
                (v, ItemStep::Below, param)
            }
            None => return ((ArgOrigin::default(), false), None),
        };
        let mut binding = self.derived_binding(root, self.loops_around(bb));
        if matches!(step, ItemStep::Items(_)) {
            binding.stays_in_loops |= per_item_bit(self.shape.loop_depth(bb));
        }
        // The receiver's items are below the object it is, which the walk reaches from it.
        let indexed_params = self.indexed_params(root, step);
        let mut origin = ArgOrigin {
            param,
            binding: Some(binding),
            indexed_params,
            indexed_item_params: indexed_params,
            ..ArgOrigin::default()
        };
        let param_elements = self.element_paths(root, step, Some(budget()));
        let param_entries = if entry {
            self.entry_params(root, step, &param_elements)
        } else {
            0
        };
        origin.set_rare(RareOrigin {
            reach: self.reach_of(root),
            param_elements,
            param_entries,
            ..RareOrigin::default()
        });
        ((origin, false), None)
    }

    /// The iterables whose items a builtin or a pool hands the callable it calls once per item.
    fn per_item_iterables(&self, call: &Call<'_>, per_item: &PerItemCall) -> Vec<VarId> {
        match &per_item.items {
            Items::Args(positions) => positions
                .iter()
                .filter_map(|i| call.args.get(usize::from(*i)).copied())
                .collect(),
            Items::Receiver => call.recv_var.into_iter().collect(),
            Items::Unpacked => Vec::new(),
        }
    }

    /// The getter object `var` holds ([`Ty::Getter`]): one the function makes, or reads from a
    /// global of its module or of another module.
    fn getter_of(&self, var: VarId) -> Option<Getter> {
        self.inferred.ty(var).and_then(held_getter)
    }

    /// A single key returns the subscript itself, even when its value is unknown.
    /// A getter constructed with several keys returns a tuple of the results.
    fn single_itemgetter(&self, getter: Option<&Getter>, value: Option<VarId>) -> bool {
        if let Some(Getter::Items(keys)) = getter {
            return keys.len() == 1;
        }
        value
            .and_then(|v| self.shape.inst(self.shape.copy_root(v)))
            .and_then(|i| resolver::plain_call(&i.kind, &[Getter::ITEMS], |v| self.types.get(&v)))
            .is_some_and(|(_, _, args)| args.len() == 1)
    }

    /// The getter object the member `name` of `recv` holds: a global of the module `recv` is, or
    /// an attribute of an instance.
    fn getter_member_ty(&self, recv: VarId, name: &str) -> Option<Ty> {
        if let Some(Val::Ref(module)) = self.val(recv)
            && self.cx.project.module(module).is_some()
        {
            return self
                .cx
                .global_getter(&format!("{module}.{name}"))
                .map(Ty::Getter);
        }
        self.cx.attribute_ty(self.inferred.ty(recv)?, name)
    }

    /// Instance member types already join every store, including the one in
    /// `__init__`. A module's definition also needs to survive later bindings.
    fn established_member_getter(&self, recv: VarId, name: &str) -> Option<Ty> {
        let project = self.cx.project;
        let receiver = self.types.get(&recv)?;
        let plain = matches!(receiver, Val::Inst(class, _) if project.plain_attr(class, name))
            || matches!(receiver, Val::Ref(module)
                if project.holds_definition(&format!("{module}.{name}"), self.cx.asker()));
        plain.then(|| self.getter_member_ty(recv, name)).flatten()
    }

    /// A getter supplies each key to a separate subscript. A key whose value is unknown
    /// still occupies its position, so the method cannot take its default for that argument.
    fn getter_subscripts(
        &mut self,
        getter: Option<&Getter>,
        on: ReadOn,
        span: Span,
        callback: Option<&GetterRun>,
        is_awaited: bool,
        gives: Option<ReturnStep>,
    ) {
        let receiver = on.receiver(None);
        let (var, val) = match on {
            ReadOn::Var(v) => (Some(v), self.val(v).cloned()),
            ReadOn::Item(_, ty) | ReadOn::Typed(ty) => (None, ty.as_ref().and_then(Ty::val)),
        };
        let keys = match getter {
            Some(Getter::Items(keys)) => Some(keys.as_slice()),
            _ => None,
        };
        if let Some(owner) = var.and_then(|v| self.dict_of.get(&v)).cloned() {
            if let Some(keys) = keys {
                for key in keys {
                    if let heki_kb::LiteralValue::Str(name) = key {
                        self.typed_read(owner.clone(), name, ReadKind::DictDirect, span);
                    }
                }
            } else {
                self.computed_read(&owner, ReadKind::DictDirect, span);
            }
        }
        let Some(val) = val else { return };
        for callee in self
            .cx
            .special_method_targets(&val, heki_ir::SpecialMethods::SUBSCRIPT)
        {
            let mut run = |fact: heki_kb::ArgFact| {
                self.pending_methods.push(ImplicitMethod::Getter {
                    callee: callee.clone(),
                    receiver: receiver.clone(),
                    gives,
                    is_awaited,
                    callback: callback.map(|c| Box::new(c.clone())),
                    key: Some(Box::new(fact)),
                });
            };
            if let Some(keys) = keys {
                for key in keys {
                    use heki_kb::LiteralValue;
                    let literal = match key {
                        LiteralValue::Bool(b) => ConstLiteral::Bool(*b),
                        LiteralValue::Int(i) => ConstLiteral::Int(*i),
                        LiteralValue::Float(f) => ConstLiteral::Float(f.to_string()),
                        LiteralValue::Str(s) => ConstLiteral::Str(s.clone()),
                    };
                    run(guards::literal_fact(&literal).unwrap_or_default());
                }
            } else {
                run(heki_kb::ArgFact::default());
            }
        }
        if let Some(symbol) = self.subscript_symbol(Some(&val)) {
            self.pending_methods.push(ImplicitMethod::Getter {
                callee: Callee::External(symbol),
                receiver,
                gives,
                is_awaited,
                callback: callback.map(|c| Box::new(c.clone())),
                key: None,
            });
        }
    }

    /// Each part of a dotted name reads an attribute on the value the preceding part gave.
    /// Keep the property calls with the other methods the instruction runs implicitly.
    fn getter_reads(
        &mut self,
        class: &str,
        getter: Option<&Getter>,
        first: ReadOn,
        span: Span,
        callback: Option<&GetterRun>,
        direct: Option<&Call<'_>>,
    ) {
        let is_awaited = direct.is_some_and(|call| call.is_awaited);
        // Expanding a key can spend the budget without changing the result's arity.
        let single_item = class == Getter::ITEMS
            && self.single_itemgetter(getter, direct.and_then(|call| call.value));
        // A getter held by a global can be called many times. Past the shared limit the
        // read has an unknown name or key, just as for a getter made with a computed one.
        let getter = getter.filter(|g| {
            self.getter_budget
                .get_or_init(|| Budget::of_function("summary::getter_reads", self.f))
                .take(g.steps())
        });
        if class == Getter::ITEMS {
            self.getter_subscripts(
                getter,
                first,
                span,
                callback,
                is_awaited && single_item,
                single_item.then_some(ReturnStep::ITSELF),
            );
            return;
        }
        let Some(Getter::Attrs(paths)) = getter else {
            let owner = self.read_owner(&first);
            self.computed_read(&owner, ReadKind::GetAttr, span);
            return;
        };
        // One name gives what its last lookup returns, and what is below the result of an
        // earlier one, as `obj.a.b` takes it from what `obj.a` returns. Several names build a new
        // tuple.
        let single = paths.len() == 1;
        for path in paths {
            let mut on = first.clone();
            let mut stored = true;
            for (index, name) in path.iter().enumerate() {
                let owner = self.read_owner(&on);
                self.typed_read(owner, name, ReadKind::GetAttr, span);
                let (callee, ty) = match &on {
                    ReadOn::Var(v) => (
                        self.cx.resolve_attr_load(self.val(*v), name),
                        self.inferred.ty_in(self.pos.0, *v),
                    ),
                    ReadOn::Item(_, ty) | ReadOn::Typed(ty) => {
                        let val = ty.as_ref().and_then(Ty::val);
                        (self.cx.resolve_attr_load(val.as_ref(), name), ty.as_ref())
                    }
                };
                if let Some(callee) = callee {
                    let receiver = if stored && index > 0 {
                        first.receiver(Some(&path[0]))
                    } else {
                        on.receiver(None)
                    };
                    let terminal = index + 1 == path.len();
                    let step = if terminal {
                        ReturnStep::ITSELF
                    } else {
                        ReturnStep::ELEMENT
                    };
                    self.pending_methods.push(ImplicitMethod::Getter {
                        callee,
                        receiver,
                        gives: single.then_some(step),
                        is_awaited: is_awaited && single && terminal,
                        callback: callback.map(|c| Box::new(c.clone())),
                        key: None,
                    });
                    stored = false;
                } else if stored && index + 1 < path.len() {
                    stored = ty.is_some_and(|ty| self.stored_field(ty, name));
                }
                on = ReadOn::Typed(ty.and_then(|t| self.cx.attribute_ty(t, name)));
            }
        }
    }

    fn stored_field(&self, ty: &Ty, name: &str) -> bool {
        !ty.is_open()
            && !ty.members().is_empty()
            && self.rebound.get().is_some_and(|r| r.keeps_attr(name))
            && ty
                .members()
                .iter()
                .all(|o| self.cx.project.plain_attr(&o.class, name))
    }

    /// The owner of the object a getter reads ([`ReadOn`]).
    fn read_owner(&self, on: &ReadOn) -> Owner {
        match on {
            ReadOn::Var(v) => self.owner_of(*v),
            ReadOn::Item(_, ty) | ReadOn::Typed(ty) => {
                let val = ty.as_ref().and_then(Ty::val);
                Owner {
                    is_self: false,
                    param: None,
                    typed_classes: self.classes_of(val.as_ref()),
                    may_params: 0,
                    fresh: false,
                    reach: Reach::default(),
                    var: None,
                    unknown_class: self.unknown_class_of(val.as_ref()),
                    value: val.map(Box::new),
                    any_module: false,
                    guessed: false,
                }
            }
        }
    }

    /// `var` is a lambda this function makes next to another one: every lambda of a function
    /// is `<function>.<locals>.<lambda>`, one key whose summary holds the facts of all of
    /// them.
    fn shares_its_name(&self, var: VarId) -> bool {
        let ir = self.cx.ir();
        let lambda = |kind: &InstKind| {
            matches!(kind, InstKind::MakeClosure { func_id: Some(id), .. }
                if ir.function(*id).name == "<lambda>")
        };
        let made = || {
            *self.lambdas.get_or_init(|| {
                self.f
                    .blocks
                    .iter()
                    .flat_map(|b| &b.insts)
                    .filter(|i| lambda(&i.kind))
                    .count()
            })
        };
        self.defs
            .get(&self.copied(var))
            .is_some_and(|i| lambda(&i.kind) && made() > 1)
    }

    /// The value `var` holds a copy of, through at most 16 copies: the walk runs at every call
    /// handing a callable, so a longer chain is not followed.
    fn copied(&self, var: VarId) -> VarId {
        let mut cur = var;
        for _ in 0..16 {
            match self.defs.get(&cur).map(|i| &i.kind) {
                Some(InstKind::Copy { src, .. }) => cur = *src,
                _ => break,
            }
        }
        cur
    }

    /// What calling `var` calls when it holds a `functools.partial` object ([`Partial::of`]).
    fn partial(&self, var: VarId) -> Option<Partial> {
        Partial::of(
            var,
            |v| self.copied(v),
            |object| {
                self.defs
                    .get(&object)
                    .and_then(|i| self.partial_call(&i.kind))
            },
        )
    }

    /// The parts of a `functools.partial(f, ...)` call ([`TypeCtx::partial_parts`]).
    #[allow(clippy::type_complexity)]
    fn partial_call(
        &self,
        kind: &'a InstKind,
    ) -> Option<(VarId, &'a [VarId], &'a [(Option<String>, VarId)], bool)> {
        self.cx
            .partial_parts(kind, &|v| self.val(v).map(Cow::Borrowed))
    }

    /// A call site in block `bb` with the caller's guards there.
    /// Nothing reads `v`: no instruction, phi, or terminator (a call made as a statement).
    fn discards(&self, v: VarId) -> bool {
        !self.uses.contains_key(&v) && !self.flow_uses().contains(&v)
    }

    /// The variables a phi or a block's terminator reads.
    fn flow_uses(&self) -> &FxHashSet<VarId> {
        self.flow_uses.get_or_init(|| {
            let mut out = FxHashSet::default();
            for bb in &self.f.blocks {
                out.extend(
                    bb.phis
                        .iter()
                        .flat_map(|phi| phi.incoming.iter().map(|(_, v)| *v)),
                );
                match bb.terminator {
                    Terminator::Branch { cond: v, .. }
                    | Terminator::Return(Some(v))
                    | Terminator::Raise(Some(v)) => {
                        out.insert(v);
                    }
                    _ => {}
                }
            }
            out
        })
    }

    /// [`EffectSummary::item_read_self_attrs`] from the function's own body: the `self`
    /// attributes it reads, every load of which is read only by item loads of it (not through a
    /// copy, a phi, or a terminator), outside every `try` and `with` block, whose handler may
    /// catch the `KeyError` of a missing key. One pass over the function.
    fn item_read_self_attrs(&self) -> BTreeSet<String> {
        let mut items: BTreeSet<&str> = BTreeSet::new();
        let mut otherwise: FxHashSet<&str> = FxHashSet::default();
        let loads = self
            .f
            .blocks
            .iter()
            .flat_map(|b| b.insts.iter().map(move |i| (b, i)));
        for (bb, inst) in loads {
            let InstKind::AttrLoad { dst, obj, attr } = &inst.kind else {
                continue;
            };
            if attr == "__dict__" || !self.self_vars.contains(obj) {
                continue;
            }
            let uses = self.uses.get(dst).map(Vec::as_slice).unwrap_or(&[]);
            let by_item = !uses.is_empty()
                && bb.exc_target.is_none()
                && !self.flow_uses().contains(dst)
                && uses.iter().all(|u| {
                    matches!(u, InstKind::SubscriptLoad { obj, is_slice: false, .. } if obj == dst)
                        || matches!(u, InstKind::Call { dst: result, .. } | InstKind::MethodCall { dst: result, .. }
                            if self.getter_items.get(result) == Some(dst))
                });
            if by_item {
                items.insert(attr);
            } else {
                otherwise.insert(attr);
            }
        }
        // `getattr(self, "fields")`, `attrgetter("fields")(self)` and namespace
        // reads can observe the same mapping without an AttrLoad instruction.
        for read in &self.summary.typed_field_read_sites {
            if read.obj_params & 1 != 0 && read.kind != ReadKind::DirectAttr {
                items.remove(read.attr.as_str());
            }
        }
        items
            .into_iter()
            .filter(|a| !otherwise.contains(a))
            .map(str::to_owned)
            .collect()
    }

    /// The points that read each `self` attribute, for [`KeptFacts::must_read_self_attrs`]:
    /// per attribute, the loads whose value is read as a whole, and per constant key the
    /// lookups of a value used only for such lookups (as [`Self::record_self_read`]).
    fn self_read_points(&self) -> BTreeMap<&'a str, SelfReadPoints<'a>> {
        let f = self.f;
        let mut items: FxHashMap<VarId, Vec<(&'a str, Position)>> = FxHashMap::default();
        for bb in &f.blocks {
            for (i, inst) in bb.insts.iter().enumerate() {
                if let Some((obj, Some(k))) = self.literal_lookup(&inst.kind, false) {
                    items.entry(obj).or_default().push((k, (bb.id, i)));
                }
            }
        }
        let mut out: BTreeMap<&'a str, SelfReadPoints<'a>> = BTreeMap::new();
        for bb in &f.blocks {
            for (i, inst) in bb.insts.iter().enumerate() {
                let InstKind::AttrLoad { dst, obj, attr } = &inst.kind else {
                    continue;
                };
                if attr == "__dict__" || !self.self_vars.contains(obj) {
                    continue;
                }
                let uses = self.uses.get(dst).map(Vec::as_slice).unwrap_or(&[]);
                let lookups_only = !uses.is_empty()
                    && !self.flow_uses().contains(dst)
                    && uses.iter().all(|u| {
                        self.literal_lookup(u, false)
                            .is_some_and(|(obj, _)| obj == *dst)
                    });
                let points = out.entry(attr.as_str()).or_default();
                if lookups_only {
                    for (k, at) in items.get(dst).into_iter().flatten() {
                        points.keyed.entry(k).or_default().push(*at);
                    }
                } else {
                    points.whole.push((bb.id, i));
                }
            }
        }
        out
    }

    fn site(&self, bb: BlockId, target: CallTarget, is_awaited: bool, span: Span) -> CallSite {
        let cx = self.guard_inputs();
        let lazy = self.guards.once_per_at(&cx, bb);
        let (complete, unlocked, on_every_return) = if self.opt_in.site_paths() {
            // A site made at an instruction that is no call (a `with` entering a catalogued
            // manager, the creation of a generator expression) has only its reachability.
            let placed = OnEveryReturn {
                unreached: self.dead_blocks.contains(&self.pos.0),
                ..OnEveryReturn::default()
            };
            let targets = self.targets_at(self.pos);
            (
                targets == Targets::Complete,
                targets == Targets::Unlocked,
                self.must_run.get(&self.pos).copied().unwrap_or(placed),
            )
        } else {
            (false, false, OnEveryReturn::default())
        };
        let drops_last =
            matches!(target, CallTarget::Project(_)) && self.guards.drops_last(&cx, self.pos);
        CallSite {
            caller: self.key.clone(),
            target,
            is_awaited,
            span,
            loop_depth: self.shape.loop_depth(bb),
            recv_is_self: false,
            recv_is_super: false,
            drives_coroutine_manually: false,
            enters_result: false,
            constructs: None,
            role: SiteRole::Call,
            returned: None,
            returned_flows: None,
            gives: None,
            flow: None,
            guards: self.guards.facts_at(&cx, bb),
            once_per: lazy.as_ref().map(|(m, _)| *m),
            forced: lazy.map(|(_, forced)| forced).unwrap_or_default(),
            once_loops: self.guards.once_loops_at(&cx, bb, self.loops_around(bb)),
            drops_last,
            kept: self.guards.kept_at(&cx, bb),
            kept_drops: self.guards.kept_drops(&cx, bb, self.loops_around(bb)),
            caught_in_loops: self.guards.caught_in_loops(&cx, bb, self.loops_around(bb)),
            runner: Runner::Caller,
            offloads_to: OffloadsTo::Thread,
            worker_unstarted: false,
            binds_recv: false,
            handed_callable: None,
            handed_by: None,
            per_item: None,
            dispatch: None,
            result_discarded: false,
            queues: None,
            result_held: false,
            after: None,
            is_base: false,
            is_read: false,
            into_wrapper: false,
            state_tests: if self.opt_in.locks {
                self.state_tests().of_site(bb)
            } else {
                None
            },
            locks: crate::LockHeld::of(
                self.opt_in.exclusive && self.lock_held_at(self.pos),
                self.opt_in.guarded
                    && !self
                        .thread_lock_points()
                        .held_at(self.pos.0, self.pos.1)
                        .is_empty(),
            ),
            held_locks: if self.opt_in.guarded {
                let named = self.thread_lock_points().named_at(self.pos.0, self.pos.1);
                (!named.is_empty()).then(|| named.into_boxed_slice())
            } else {
                None
            },
            shield: self.shield_here(),
            complete,
            unlocked,
            under_patch: self.patched.covers(span),
            on_every_return,
            made_by: None,
            module_member: None,
            one_of: None,
            left_out: false,
            cleanup: self.in_cleanup(bb, span),
            off_windows: self.opt_in.path_changes && !self.windows_reached().contains(&bb),
        }
    }

    /// Whether the instruction at [`Self::pos`] runs shielded from cancellation (`EFF118`;
    /// unshielded while the rule does not run).
    fn shield_here(&self) -> crate::ShieldAt {
        if !self.opt_in.checkpoints {
            return crate::ShieldAt::Unshielded;
        }
        self.shields
            .get_or_init(|| {
                cancellation::ShieldPoints::of(self.cx, self.shape, &self.types, &self.live)
            })
            .at(self.pos.0, self.pos.1)
    }

    /// Whether an awaited catalog checkpoint `symbol` at [`Self::pos`] lets a cancellation in
    /// here: only while `EFF118` runs, outside a shield, and, for one doing no work of its own,
    /// where something runs after it ([`cancellation::REDELIVERIES`]).
    fn checkpoint_counts(&self, symbol: &str, is_awaited: bool) -> bool {
        is_awaited
            && self.opt_in.checkpoints
            && self.shield_here().is_unshielded()
            && !(cancellation::REDELIVERIES.contains(&symbol)
                && cancellation::runs_nothing_after(
                    self.shape,
                    self.redelivery_budget
                        .get_or_init(|| Budget::of_function("cancellation::redelivery", self.f)),
                    self.pos.0,
                    self.pos.1,
                ))
    }

    /// Whether the call at [`Self::pos`] has as its targets every implementation it can run
    /// (`CallSite::complete`).
    fn targets_complete(&self) -> bool {
        self.targets_complete_at(self.pos)
    }

    /// [`Self::targets_complete`] of the call at `(bb, index)`.
    fn targets_complete_at(&self, at: Position) -> bool {
        self.targets_at(at) == Targets::Complete
    }

    /// The targets of the call at `(bb, index)`, with the types its block narrows (those its
    /// callee was resolved with); for a call of a held callable, those of the call it was
    /// resolved to ([`Self::held_calls_complete`]).
    fn targets_at(&self, (bb, index): Position) -> Targets {
        if self.alternative_calls.contains(&(bb, index)) {
            return Targets::Incomplete;
        }
        let inst = self.f.block(bb).insts.get(index);
        // A receiver or callable of an open type may be another value than its call declares
        // ([`Ty::is_open`]): the call may run another implementation, as a call of a rebound
        // method does. A held callable too (`m = obj.method; m()` goes through `obj`). So may
        // one an attribute read gives where the instance may hold no value of its own
        // ([`Self::may_hold_unstored`]).
        let through_var = inst.and_then(|i| self.resolved_through_var(&i.kind));
        let through = through_var.and_then(|v| self.inferred.ty(v));
        if through.is_some_and(Ty::is_open)
            || through_var.is_some_and(|v| self.may_hold_unstored(v))
        {
            return Targets::Incomplete;
        }
        if let Some(&complete) = self.held_calls_complete.get(&(bb, index)) {
            return Targets::of(complete, false);
        }
        // A read that runs property getters ([`Self::property_read`]) runs the getter each class
        // the object may be finds for the name (more than CHA follows are none).
        let complete = inst.is_some_and(|i| {
            (self.cx)
                .inst_targets_complete(&i.kind, (self.shape, &self.types), |v| self.val_in(bb, v))
        });
        Targets::of(complete, complete && through.is_some_and(Ty::is_unlocked))
    }

    /// The receiver or the callable the call `kind` was resolved through. An
    /// [`Obj::unlocked`] type of it was typed by a declaration the Python environment holds.
    ///
    /// [`Obj::unlocked`]: crate::types::Obj::unlocked
    fn resolved_through_var(&self, kind: &InstKind) -> Option<VarId> {
        match kind {
            InstKind::MethodCall { recv, .. } => Some(*recv),
            // A bound method (`m = obj.method; m()`) calls through its receiver, as
            // `obj.method()` does.
            InstKind::Call {
                callee_var: Some(callee),
                ..
            } => Some(self.bound_method(*callee).map_or(*callee, |(recv, _)| recv)),
            InstKind::AttrLoad { obj, .. } | InstKind::SubscriptLoad { obj, .. } => Some(*obj),
            _ => None,
        }
    }

    /// [`crate::TypeCtx::reads_unstored`] in the function, each value walked through once.
    fn may_hold_unstored(&self, var: VarId) -> bool {
        let shape = (self.shape, &self.types);
        (self.cx).reads_unstored(var, shape, &|v| self.val(v), &self.unstored)
    }

    /// Whether `v` is a phi, with its inputs pushed on `next`.
    fn phi_inputs(&self, v: VarId, next: &mut Vec<VarId>) -> bool {
        match self.guard_inputs().phi(v) {
            Some((_, phi)) => {
                next.extend(phi.incoming.iter().map(|(_, input)| *input));
                true
            }
            None => false,
        }
    }

    /// The values a call of `var` may call, when `var` joins several (an if-expression, `or`, or
    /// an assignment expression of them: `step = keep if deep else obj.method`) and heki types the
    /// join as none: every input, a join among them followed, when each is a function, class, or
    /// bound method a call resolves. `None` when `var` is not such a join, an input is not
    /// resolved, or there are more than [`MAX_ALTERNATIVES`].
    fn value_alternatives(&self, var: VarId) -> Option<Vec<VarId>> {
        use heki_ir::walk::{Answer, Budget, Visit, reach};
        let joins = |v: VarId| self.val(v).is_none() && self.inferred.ty(v).is_none();
        let resolved = |callee: Callee| !matches!(callee, Callee::Unresolved | Callee::TooMany(_));
        let is_phi = |v: VarId| self.guard_inputs().phi(self.shape.copy_root(v)).is_some();
        if !joins(var) || !is_phi(var) {
            return None;
        }
        let budget = Budget::of_function(
            "heki_effect::summary::Extractor::value_alternatives",
            self.f,
        );
        let mut out = Vec::new();
        let mut libraries: Option<bool> = None;
        let failed = reach(
            &budget,
            [var],
            |v, next| {
                self.phi_inputs(self.shape.copy_root(v), next);
            },
            |v| {
                if joins(v) && is_phi(v) {
                    return Visit::Expand;
                }
                let callee = match self.bound_method(v) {
                    Some((recv, method)) => self.method_callee(recv, &method),
                    None if self.partial(v).is_some() => return Visit::Stop(()),
                    None => self
                        .val(v)
                        .map_or(Callee::Unresolved, |val| self.cx.resolve_call(Some(val))),
                };
                // Project functions and library functions together are a value set heki does
                // not list.
                let external = matches!(callee, Callee::External(_));
                if !resolved(callee) || out.len() == MAX_ALTERNATIVES {
                    return Visit::Stop(());
                }
                if *libraries.get_or_insert(external) != external {
                    return Visit::Stop(());
                }
                out.push(self.shape.copy_root(v));
                Visit::Prune
            },
        );
        match failed {
            Answer::Known(None) => {
                out.sort_by_key(|v| v.0);
                out.dedup();
                Some(out)
            }
            _ => None,
        }
    }

    /// Whether `v` is one of the function's parameters.
    fn is_param(&self, v: VarId) -> bool {
        self.f.params.iter().any(|p| p.var == v)
    }

    /// [`Self::must_run`], [`Self::dead_blocks`], [`Self::class_runs`],
    /// [`Self::takes_on_every_return`], and [`MustExec::never_returns`], from the path facts of the function with what the catalog
    /// and the project's declarations know: the members of modules and the context managers
    /// whose exit never suppresses an exception.
    fn path_facts(&mut self) {
        let f = self.f;
        let ir = self.cx.ir();
        let every = |a: Answer<Must>| a == Answer::Known(Must::Every);
        let owner = "heki_effect::summary::Extractor::path_facts";
        let read_points = if self.opt_in.kept_values {
            self.self_read_points()
        } else {
            BTreeMap::new()
        };
        let locks = self.opt_in.locks;
        let mut takes = FxHashSet::default();
        let (must_run, dead_blocks, class_runs, never_returns, must_reads) =
            crate::with_paths(self.cx, f, &self.types, owner, |paths, _| {
                // A point is reached exactly when the head of its block is: the head always
                // reaches the tail.
                let dead_blocks: FxHashSet<BlockId> = f
                    .blocks
                    .iter()
                    .filter(|bb| {
                        paths.on_every_return((bb.id, 0), Progress::Called)
                            == Answer::Known(Must::Dead)
                    })
                    .map(|bb| bb.id)
                    .collect();
                let mut must_run = FxHashMap::default();
                let mut class_runs: FxHashMap<FunctionId, OnEveryReturn> = FxHashMap::default();
                for bb in &f.blocks {
                    for (index, inst) in bb.insts.iter().enumerate() {
                        let at = (bb.id, index);
                        if locks
                            && may_take_lock(&inst.kind)
                            && every(paths.on_every_return(at, Progress::Called))
                        {
                            takes.insert(at);
                        }
                        let class_body = class_body_made(ir, &inst.kind);
                        if class_body.is_none() && !crate::anchors_call_site(&inst.kind) {
                            continue;
                        }
                        let run = OnEveryReturn {
                            called: every(paths.on_every_return(at, Progress::Called)),
                            returned: every(paths.on_every_return(at, Progress::Returned)),
                            unreached: dead_blocks.contains(&bb.id),
                        };
                        match class_body {
                            // A `class` statement in a `finally` body is made once per way out
                            // of its `try`: the body has run when one of them has, and is
                            // reached when one of them is.
                            Some(id) => {
                                let any = class_runs.entry(id).or_insert(OnEveryReturn {
                                    unreached: true,
                                    ..OnEveryReturn::default()
                                });
                                any.called |= run.called;
                                any.returned |= run.returned;
                                any.unreached &= run.unreached;
                            }
                            None => {
                                must_run.insert(at, run);
                            }
                        }
                    }
                }
                let never_returns = f.blocks.first().is_some_and(|entry| {
                    paths.on_every_return((entry.id, 0), Progress::Called)
                        == Answer::Known(Must::NeverCompletes)
                });
                let mut must_reads = BTreeSet::new();
                for (attr, points) in &read_points {
                    let read = |at: &[Position]| {
                        paths.on_every_return_passes_one_of(at, Progress::Returned)
                            == Answer::Known(true)
                    };
                    if read(&points.whole) {
                        must_reads.insert(AttrKeyPath {
                            attr: (*attr).to_owned(),
                            const_key: None,
                        });
                        continue;
                    }
                    for (key, at) in &points.keyed {
                        let either: Vec<Position> =
                            points.whole.iter().chain(at).copied().collect();
                        if read(&either) {
                            must_reads.insert(AttrKeyPath {
                                attr: (*attr).to_owned(),
                                const_key: Some((*key).to_owned()),
                            });
                        }
                    }
                }
                (must_run, dead_blocks, class_runs, never_returns, must_reads)
            });
        if !must_reads.is_empty() {
            self.summary.kept_mut().must_read_self_attrs = must_reads;
        }
        self.must_run = must_run;
        self.dead_blocks = dead_blocks;
        self.class_runs = class_runs;
        self.takes_on_every_return = takes;
        if never_returns && self.opt_in.must_effects {
            self.summary.must_exec = Some(Box::new(MustExec {
                never_returns,
                ..MustExec::default()
            }));
        }
    }

    /// The must-facts of the effects that only several of [`Self::returned_calls`] establish:
    /// every path on which the function returns normally passes a return of one of its calls
    /// with the effect (a handler that makes the client another way when the first constructor
    /// raised). The chain goes through the first such call; with calls of more than one API,
    /// the first call of each is a witness.
    fn must_through_one_of(&mut self) {
        let calls = std::mem::take(&mut self.returned_calls);
        let has = |m: &MustExec, e: ExecEffectKind| m.never_returns || m.effects.get(&e).is_some();
        let mut open: Vec<ExecEffectKind> = calls
            .iter()
            .map(|(e, ..)| *e)
            .filter(|e| calls.iter().filter(|(k, ..)| k == e).nth(1).is_some())
            .filter(|e| self.summary.must_exec.as_ref().is_none_or(|m| !has(m, *e)))
            .collect();
        open.sort_unstable();
        open.dedup();
        if open.is_empty() {
            return;
        }
        let owner = "heki_effect::summary::Extractor::must_through_one_of";
        let established: Vec<ExecEffectKind> =
            crate::with_paths(self.cx, self.f, &self.types, owner, |paths, _| {
                open.into_iter()
                    .filter(|e| {
                        let points: Vec<Position> = (calls.iter())
                            .filter(|(k, ..)| k == e)
                            .map(|(_, at, _)| *at)
                            .collect();
                        paths.on_every_return_passes_one_of(&points, Progress::Returned)
                            == Answer::Known(true)
                    })
                    .collect()
            });
        for e in established {
            let hops: Vec<&Arc<CallHop>> = (calls.iter())
                .filter(|(k, ..)| *k == e)
                .map(|(.., hop)| hop)
                .collect();
            let mut witnesses: Vec<Arc<CallHop>> = Vec::new();
            for hop in &hops {
                if witnesses.iter().all(|w| w.callee != hop.callee) {
                    witnesses.push(Arc::clone(hop));
                }
            }
            let facts = self.summary.must_exec.get_or_insert_with(Box::default);
            facts.effects.insert(e, vec![Arc::clone(hops[0])]);
            if witnesses.len() > 1 {
                facts.alternatives.insert(e, witnesses);
            }
        }
    }

    /// The thread locks the function holds, by its own acquisitions and releases: the facts of
    /// its callees are not known yet ([`guarded::LockPoints::of`]).
    fn thread_lock_points(&self) -> &guarded::LockPoints {
        self.thread_locks.get_or_init(|| {
            guarded::LockPoints::of(self.cx, self.shape, &self.types, &self.live, &|_, _, _| {
                Vec::new()
            })
        })
    }

    /// `EFF117`: the thread locks the function returns holding, its writes of shared state made
    /// holding a named one, the attributes it binds through `self`, and what can run before each
    /// of its calls with project callees.
    fn guarded_facts(&mut self) {
        let thread_starts = self.calls_after();
        let returns_alive = guarded::returns_alive(self.cx, self.shape, &self.types, &self.live);
        let self_stores = self.self_stores();
        let conditions = guarded::condition_bindings(self.cx, self.shape, &self.types);
        let points = self.thread_lock_points();
        if points.is_empty()
            && returns_alive.is_none()
            && self_stores.is_empty()
            && conditions.is_empty()
            && thread_starts.is_empty()
        {
            return;
        }
        let locked_writes: Vec<guarded::LockedWrite> = if points.is_empty() {
            Vec::new()
        } else {
            guarded::state_writes(self.cx, self.shape, &self.types, &self.live)
                .into_iter()
                .filter_map(|w| {
                    let locks = points.named_at(w.at.0, w.at.1);
                    if locks.is_empty() {
                        return None;
                    }
                    Some(guarded::LockedWrite {
                        state: w.state,
                        locks,
                        kind: w.kind,
                        written: w.written,
                        span: w.span,
                    })
                })
                .collect()
        };
        let mut seen: FxHashSet<Span> = locked_writes.iter().map(|w| w.span).collect();
        let locked_field_writes: Vec<guarded::LockedFieldWrite> = (self.typed_write_at.iter())
            .filter(|(span, _)| seen.insert(*span))
            .filter_map(|&(span, (b, i))| {
                let locks = points.named_at(b, i);
                (!locks.is_empty()).then_some(guarded::LockedFieldWrite { locks, span })
            })
            .collect();
        let locked_reads = self.locked_reads(points);
        let facts = guarded::GuardFacts {
            returns_holding: points.returns_holding().clone(),
            locked_writes,
            locked_field_writes,
            locked_reads,
            returns_alive,
            self_stores,
            conditions,
            thread_starts,
        };
        if !facts.is_empty() {
            self.summary.guarded = Some(Box::new(facts));
        }
    }

    /// [`guarded::GuardFacts::locked_reads`]: the function's reads of the attributes and module
    /// names a `read-owners` contract with `guarded-by` names, made holding a named thread lock.
    /// A read is found at the first instruction of its span.
    fn locked_reads(&self, points: &guarded::LockPoints) -> Vec<guarded::LockedRead> {
        let Some(contracts) = self.contracts.filter(|_| !points.is_empty()) else {
            return Vec::new();
        };
        let last_name = |name: &str| name.rsplit(['.', ':']).next().unwrap_or(name).to_owned();
        let typed = (self.summary.typed_field_read_sites.iter())
            .filter(|r| contracts.guarded_read(&r.attr))
            .map(|r| r.span);
        let named = (self.external.iter())
            .filter(|a| a.kind.reads() && contracts.guarded_read(&last_name(&a.name)))
            .map(|a| a.span);
        let spans: BTreeSet<Span> = typed.chain(named).collect();
        if spans.is_empty() {
            return Vec::new();
        }
        let mut at_span: FxHashMap<Span, Position> = FxHashMap::default();
        for bb in &self.f.blocks {
            for (i, inst) in bb.insts.iter().enumerate() {
                if spans.contains(&inst.span) {
                    at_span.entry(inst.span).or_insert((bb.id, i));
                }
            }
        }
        (spans.into_iter())
            .filter_map(|span| {
                let &(b, i) = at_span.get(&span)?;
                let locks = points.named_at(b, i);
                (!locks.is_empty()).then_some(guarded::LockedRead { span, locks })
            })
            .collect()
    }

    /// [`guarded::GuardFacts::self_stores`] of a method.
    fn self_stores(&self) -> BTreeMap<String, guarded::SelfBinding> {
        let mut out: BTreeMap<String, guarded::SelfBinding> = BTreeMap::new();
        if self.self_vars.is_empty() {
            return out;
        }
        let callees = self.callees_by_result();
        for inst in self.f.blocks.iter().flat_map(|b| &b.insts) {
            if let InstKind::AttrStore { obj, attr, value } = &inst.kind
                && self.self_vars.contains(obj)
            {
                let binding = self.self_binding(*value, &callees);
                let weakest = out.entry(attr.clone()).or_insert(binding);
                *weakest = (*weakest).min(binding);
            }
        }
        out
    }

    /// What a binding of `var` through `self` holds ([`guarded::SelfBinding`]). A join is read
    /// one level deep: each value it takes is an object the method makes, a parameter
    /// [`Self::typed_set`] vouches for, or one a test found set on the way in
    /// ([`guards::tested_set_on`]).
    fn self_binding(
        &self,
        var: VarId,
        callees: &FxHashMap<VarId, &Callee>,
    ) -> guarded::SelfBinding {
        if self.made_here(var, callees) {
            return guarded::SelfBinding::Made;
        }
        let root = self.shape.copy_root(var);
        let set = match self.shape.def(root) {
            Def::Phi(b, i) => {
                (self.f.block(b).phis[i as usize].incoming.iter()).all(|&(pred, v)| {
                    self.made_here(v, callees)
                        || self.typed_set(v)
                        || guards::tested_set_on(self.shape, pred, b, v)
                })
            }
            _ => self.typed_set(root),
        };
        if set {
            guarded::SelfBinding::Set
        } else {
            guarded::SelfBinding::Any
        }
    }

    /// Whether `var` holds a parameter whose annotation names one class, which leaves `None`
    /// out ([`resolver::ModuleDecls::param_class`]), and that `None` is no instance of
    /// ([`resolver::none_is_instance`]: not `object`, `Any` or `Hashable`, and no protocol of
    /// the project, which `None` may satisfy). Its default, if it has one, is a literal other
    /// than `None` or a display: a `None` default makes the annotation an implicit `Optional`
    /// (PEP 484 before 2018), and a name or a call may give `None` (`DEFAULT_CACHE = None`).
    fn typed_set(&self, var: VarId) -> bool {
        let root = self.shape.copy_root(var);
        let project = self.cx.project;
        let set_default = |p: &&heki_ir::ParamInfo| {
            !p.has_default
                || p.container_default
                || p.default.as_ref().is_some_and(|d| *d != ConstLiteral::None)
        };
        (self.f.params.iter())
            .find(|p| p.var == root)
            .filter(set_default)
            .and_then(|p| self.cx.module.param_class(project, self.f, p))
            .is_some_and(|class| {
                !resolver::none_is_instance(&class) && project.protocol(&class).is_none()
            })
    }

    /// The function's thread starts ([`guarded::GuardFacts::thread_starts`]), and
    /// [`CallSite::after`] of its calls with project callees.
    fn calls_after(&mut self) -> Vec<guarded::ThreadStart> {
        let mut at_span: FxHashMap<Span, Position> = FxHashMap::default();
        for bb in &self.f.blocks {
            for (i, inst) in bb.insts.iter().enumerate() {
                if crate::anchors_call_site(&inst.kind) {
                    at_span.entry(inst.span).or_insert((bb.id, i));
                }
            }
        }
        let calls: Vec<(u32, Option<Position>)> = (self.sites.iter().enumerate())
            .filter(|(_, site)| !site.project_callees().is_empty())
            .map(|(i, site)| {
                let index = u32::try_from(i).unwrap_or(u32::MAX);
                (index, at_span.get(&site.span).copied())
            })
            .collect();
        let handoffs = (self.unawaited.iter())
            .filter(|h| h.runs_on == Some(heki_kb::RunsOn::Thread) && h.one_thread.is_none())
            .map(|h| {
                let start = guarded::ThreadStart {
                    span: h.span,
                    state: None,
                };
                (start, at_span.get(&h.span).copied())
            });
        let call_at: Vec<Position> = calls.iter().filter_map(|(_, at)| *at).collect();
        let objects = guarded::object_starts(
            self.cx,
            self.shape,
            &self.types,
            &self.thread_objects,
            &call_at,
        );
        // A call handed a thread object may start it: its callee runs on after that start.
        let handing: Vec<Position> = (objects.iter())
            .filter(|(start, at)| start.state.is_none() && call_at.contains(at))
            .map(|&(_, at)| at)
            .collect();
        let starts: Vec<(guarded::ThreadStart, Option<Position>)> = handoffs
            .chain(objects.into_iter().map(|(start, at)| (start, Some(at))))
            .collect();
        if !calls.is_empty() {
            let placed: Vec<guarded::PlacedStart<'_>> = (starts.iter())
                .map(|(s, at)| (*at, s.state.as_ref()))
                .collect();
            let after = guarded::calls_after(self.shape, &calls, &placed);
            for (&(i, at), after) in calls.iter().zip(after) {
                self.sites[i as usize].after = if at.is_some_and(|at| handing.contains(&at)) {
                    Some(Box::new(guarded::After::Start))
                } else {
                    after.map(Box::new)
                };
            }
        }
        starts.into_iter().map(|(start, _)| start).collect()
    }

    /// Whether the function certainly holds a lock before the instruction at `at`: a `with` or
    /// an `acquire()` of a catalog lock (`locks::lock_steps`), computed once per function.
    fn lock_held_at(&self, at: Position) -> bool {
        self.lock_held
            .get_or_init(|| {
                let def = |v: VarId| self.defs.get(&v).copied();
                let steps =
                    // A name bound again still leaves its lock held: only whether one is matters.
                    locks::lock_steps(
                        self.cx,
                        self.f,
                        self.key,
                        &self.types,
                        &def,
                        &self.live,
                        &|_| Vec::new(),
                    );
                let mut out = FxHashSet::default();
                if steps.taken.is_empty() {
                    return out;
                }
                let entry = held::at_entry(self.shape, steps.taken.len(), |b, i| {
                    steps.changes.get(&(b, i))
                });
                let reached = (entry.into_iter().enumerate())
                    .filter_map(|(b, state)| Some((BlockId(b as u32), state?)));
                for (bb, mut state) in reached {
                    for i in 0..self.f.block(bb).insts.len() {
                        if !state.is_empty() {
                            out.insert((bb, i));
                        }
                        state.apply(steps.changes.get(&(bb, i)));
                    }
                }
                out
            })
            .contains(&at)
    }

    /// The allocation a call outside the project makes and the escapes of what a call is
    /// handed, before its callees are bound: a copy or a constructor call allocates its object,
    /// and a call heki cannot resolve may keep everything it is handed. A project call's are
    /// [`Self::project_alloc`] and [`Self::hand_over`].
    fn call_escapes(&mut self, callee: &Callee, call: &Call<'_>) {
        if !self.ownership {
            return;
        }
        match callee {
            Callee::External(symbol) if self.adds_to_container(symbol, call) => {}
            Callee::External(symbol) => {
                // A bare allocation runs no `__init__`: it stays new whatever one keeps.
                let bare = symbol.ends_with(".__new__");
                let exact = self.constructs_exactly(call);
                let new_instance = (call.constructs.as_deref()).is_some_and(|c| {
                    bare || matches!(self.constructor(c, exact), Constructor::KeepsNothing { .. })
                });
                self.external_escapes(
                    symbol,
                    call.dst,
                    call.recv_var,
                    call.args,
                    call.kwargs,
                    new_instance,
                );
            }
            Callee::Project(..) => {}
            Callee::TooMany(_) | Callee::Unresolved => {
                for v in call
                    .recv_var
                    .iter()
                    .chain(call.args)
                    .chain(call.kwargs.iter().map(|(_, v)| v))
                {
                    self.escape(*v, Escape::Definite);
                }
            }
        }
    }

    /// Whether the call of the library method `symbol` stores what it is handed in a builtin
    /// container that may be one a constructor made (`kids.append(part)`,
    /// [`stored_into_container`]), recording its escapes: the receiver's and each argument's
    /// [`Escape::Added`].
    fn adds_to_container(&mut self, symbol: &str, call: &Call<'_>) -> bool {
        let (Some(recv), Some(kind)) = (call.recv_var, stored_into_container(symbol)) else {
            return false;
        };
        let site = AddedBy::Call {
            symbol: symbol.to_owned(),
            recv,
            args: call.args.to_vec(),
            kwargs: call.kwargs.to_vec(),
            star: call.star_from.is_some(),
        };
        let Some(how) = (call.per_item.is_none() && call.args_at.is_some())
            .then(|| self.added_to(recv, (kind, site)))
            .flatten()
        else {
            return false;
        };
        // A keyword argument makes these methods raise before they store anything.
        let keywords = call.kwargs.iter().map(|(_, v)| v);
        for v in std::iter::once(&recv).chain(call.args).chain(keywords) {
            self.escape(*v, how.clone());
        }
        true
    }

    /// The allocation of a project call, its callees bound (`returns`: each with the parameters
    /// the call binds to values without elements): a constructor call allocates its object, a
    /// call handing back an argument as itself ([`Self::same_objects`]) gives that argument's
    /// object, and a project function returning an instance of a project class a new object
    /// when every candidate returns one.
    fn project_alloc(&mut self, call: &Call<'_>, returns: Vec<NewFrom>, inits: &[usize]) {
        if !self.ownership {
            return;
        }
        let Some(dst) = call.dst.filter(|_| self.track && call.per_item.is_none()) else {
            return;
        };
        if let Some(class) = &call.constructs {
            let exact = self.constructs_exactly(call);
            let hands = match self.constructor(class, exact) {
                Constructor::KeepsNothing { .. } => false,
                Constructor::HandsToInit if !inits.is_empty() => true,
                Constructor::HandsToInit | Constructor::Unknown => return,
            };
            // The `__init__`s the call may run, each handed the object as its `self`.
            let site = u32::try_from(self.sites.len()).ok();
            let handed: Option<Vec<Escape>> = (inits.iter().filter(|_| hands))
                .map(|&init| Some(Escape::Initialized(site?, u16::try_from(init).ok()?)))
                .collect();
            let Some(handed) = handed else { return };
            let made = (NewKind::Own, Some((class.as_str(), exact)));
            self.rec.alloc(self.at(), dst, made, Vec::new());
            for how in handed {
                self.escape(dst, how);
            }
        } else if let Some(&arg) = self.same_objects.get(&dst) {
            self.rec.handed_back(dst, arg);
        } else if self.may_be_new(dst) {
            self.rec
                .alloc(self.at(), dst, (NewKind::Own, None), returns);
        }
    }

    /// The objects a call hands to the parameters of its project callee `decl` (the
    /// `callee`-th of the site the call adds). Each object `handed` to a parameter (bound to it
    /// exactly, or held by `*args`) is asked about for `ArgOrigin::new_object` and is kept only
    /// if the callee keeps that parameter; an argument after `*` unpacking, or one no parameter
    /// takes, may be kept. A generator or a
    /// coroutine that is created, not run, keeps its arguments. Only called when an ownership
    /// contract is declared.
    fn hand_over(
        &mut self,
        call: &Call<'_>,
        decl: &FunctionDecl,
        callee: usize,
        handed: &[(u8, VarId)],
    ) {
        let exact: FxHashSet<VarId> = handed.iter().map(|(_, v)| *v).collect();
        for v in call
            .args
            .iter()
            .chain(call.kwargs.iter().map(|(_, v)| v))
            .filter(|v| !exact.contains(v))
        {
            self.escape(*v, Escape::Definite);
        }
        let site = self.sites.len();
        let deferred = decl.is_generator || decl.is_async && !call.is_awaited;
        for &(pos, var) in handed {
            if let Some(query) = self.ask(var, None) {
                self.pending_args
                    .push((site, callee, usize::from(pos), query));
            }
            let how = match (u32::try_from(site), u16::try_from(callee)) {
                (Ok(s), Ok(c)) if pos < 64 && !deferred => Escape::Handed(s, c, pos),
                _ => Escape::Definite,
            };
            self.escape(var, how);
        }
    }

    /// A copy hook can hand back the original object. A deep copy can also
    /// take its result from an entry the caller put in the memo.
    fn copy_allocates(
        &self,
        depth: heki_kb::CopyDepth,
        args: &[VarId],
        kwargs: &[(Option<String>, VarId)],
    ) -> bool {
        let keyword = |name| {
            kwargs
                .iter()
                .find_map(|(k, v)| (k.as_deref() == Some(name)).then_some(*v))
        };
        if depth == heki_kb::CopyDepth::Deep
            && (kwargs.iter().any(|(k, _)| k.is_none())
                || args
                    .get(1)
                    .copied()
                    .or_else(|| keyword("memo"))
                    .is_some_and(|v| {
                        self.constant(v) != Some(&ConstLiteral::None)
                            && !matches!(self.shape.inst(v).map(|i| &i.kind),
                            Some(InstKind::DictLiteral { entries, .. }) if entries.is_empty())
                    }))
        {
            return false;
        }
        let original = args.first().copied().or_else(|| keyword("x"));
        let Some(value) = original.and_then(|v| self.val(v)) else {
            // A shallow copy of an untyped input can still be filled in locally.
            // Nothing establishes that the objects it holds were copied too.
            return original.is_some() && depth == heki_kb::CopyDepth::Shallow;
        };
        let classes = value.tied().instance_classes();
        !classes.is_empty()
            && classes.iter().all(|class| {
                matches!(
                    self.cx.project.copy_of(class, depth, self.cx.kb),
                    resolver::CopyMade::Attributes | resolver::CopyMade::Instance
                )
            })
    }

    /// The escapes and the allocation of a call of a symbol outside the project (`symbol`):
    /// builtins that only inspect their arguments keep nothing. A plain copy
    /// returns a new object. A copy hook can retain the original.
    fn external_escapes(
        &mut self,
        symbol: &str,
        dst: Option<VarId>,
        recv: Option<VarId>,
        args: &[VarId],
        kwargs: &[(Option<String>, VarId)],
        constructs: bool,
    ) {
        // The object an attribute write by name writes (the receiver of a bound
        // `obj.__setattr__`, the first argument of `object.__setattr__(obj, ...)` called on the
        // class), and the name.
        let bound = recv.filter(|r| !matches!(self.val(*r), Some(Val::Ref(_))));
        let written = match bound {
            Some(obj) => Some((obj, args.first())),
            None => args.first().map(|obj| (*obj, args.get(1))),
        };
        if let Some((obj, name)) = written {
            let name = || name.and_then(|a| self.shape.str_const(*a));
            let attr = match symbol {
                "builtins.setattr"
                | "builtins.object.__setattr__"
                | "builtins.delattr"
                | "builtins.object.__delattr__" => Some(name()),
                "builtins.vars" => Some(None),
                // Reading the namespace by name, as `obj.__dict__` does, or under a name heki
                // cannot read.
                "builtins.getattr" | "builtins.object.__getattribute__" => name()
                    .is_none_or(|a| NAMESPACE_ATTRS.contains(&a))
                    .then_some(None),
                _ => None,
            };
            if let Some(attr) = attr {
                self.attr_written(obj, attr);
            }
        }
        let method = symbol.rsplit('.').next().unwrap_or(symbol);
        let deep_kwarg = || {
            kwargs.iter().any(|(k, v)| {
                k.as_deref() == Some("deep") && self.shape.bool_const(*v) == Some(true)
            })
        };
        // The new object it returns, whether the receiver is only read, and how many leading
        // positional arguments are only read.
        let (alloc, recv_read, args_read) = match symbol {
            _ if let Some(depth) = resolver::copy_protocol_depth(symbol)
                && !self.copy_allocates(depth, args, kwargs) =>
            {
                (None, true, 0)
            }
            "copy.copy" | "dataclasses.replace" => (Some(NewKind::Copy), true, 1),
            "copy.deepcopy" => (Some(NewKind::Own), true, 1),
            _ if recv.is_some() && matches!(method, "copy" | "__copy__") => {
                (Some(NewKind::Copy), true, 0)
            }
            _ if recv.is_some() && method == "__deepcopy__" => (Some(NewKind::Own), true, 0),
            _ if recv.is_some() && method == "model_copy" => {
                let kind = if deep_kwarg() {
                    NewKind::Own
                } else {
                    NewKind::Copy
                };
                (Some(kind), true, 0)
            }
            // A project class without a project `__init__`: its fields keep the arguments.
            _ if constructs => (Some(NewKind::Own), true, 0),
            _ if inspecting_builtin(symbol, false) => (None, true, usize::MAX),
            "builtins.setattr" | "builtins.object.__setattr__" | "builtins.delattr" => {
                (None, true, 2)
            }
            _ => (None, false, 0),
        };
        if let (Some(kind), Some(dst)) = (alloc.filter(|_| self.track), dst) {
            self.rec.alloc(self.at(), dst, (kind, None), Vec::new());
        }
        if let Some(v) = recv.filter(|_| !recv_read) {
            self.escape(v, Escape::Definite);
        }
        for v in args
            .iter()
            .skip(args_read)
            .chain(kwargs.iter().map(|(_, v)| v))
        {
            self.escape(*v, Escape::Definite);
        }
        // A builtin container's method storing what it is handed (`KEPT.append(order.data)`).
        if stored_into_container(symbol).is_some() {
            for v in args {
                self.store_part(*v, recv);
            }
        }
    }

    /// The writes of the patchers decorating the function (`@mock.patch("pkg.api.run")`), which
    /// replace their targets while it runs: written at its definition, from the decorator's
    /// text, which names the target by a string constant or by a name its module binds.
    fn decorator_patches(&mut self) {
        let writes = patches::decorator_writes(self.cx.module, self.cx.kb, &self.f.decorators);
        for write in writes {
            let kind = if write.items {
                WriteKind::ContainerMut
            } else {
                WriteKind::SetAttr
            };
            if self.contracts.is_some() {
                let name = (write.name.as_deref(), None);
                self.named_patch(&write.holder, name, kind, self.f.span);
            } else if let (Holder::Dotted(text), Some(name)) = (&write.holder, &write.name) {
                // Without contracts only the imports' facts read a decorator's patches.
                let named = patches::named(self.cx.project, text);
                self.loads_dynamically |= imports::patch_reaches_imports(&named, name);
            }
        }
    }

    /// Records where the patch the call at [`Self::pos`] (at `span`) makes is in force: each
    /// `with` statement entering it, else from the call to its first `stop()` after it, or to the
    /// end of the function (`monkeypatch.setattr(...)`, a patcher's `start()`).
    fn patch_in_force_from(&mut self, span: Span) {
        let made = (self.f.block(self.pos.0).insts.get(self.pos.1)).and_then(|i| i.kind.dst());
        let of_it = |v: &VarId| Some(self.shape.copy_root(*v)) == made;
        let mut statements = Vec::new();
        let mut end = u32::MAX;
        for i in self.f.blocks.iter().flat_map(|b| &b.insts) {
            match &i.kind {
                InstKind::ExitWith { mgr, .. } if of_it(mgr) => statements.push(i.span),
                InstKind::MethodCall { recv, method, .. }
                    if method == "stop" && of_it(recv) && i.span.start > span.start =>
                {
                    end = end.min(i.span.start);
                }
                _ => {}
            }
        }
        if statements.is_empty() {
            statements.push(Span {
                start: span.start,
                end,
            });
        }
        self.patched.spans.extend(statements);
    }

    /// Whether the call at `span` is a decorator of a statement of the function.
    fn decorates(&self, span: Span) -> bool {
        (self.cx.ir().statement_uses_of(self.f.id)).any(|(_, at)| at == span)
    }

    /// Record a write a patch call makes at `span` ([`patches::patch_writes`]), as the
    /// assignment, `del`, or item store it stands for.
    fn patch_write(&mut self, write: PatchWrite<VarId>, deletes: bool, span: Span) {
        let kind = if deletes {
            WriteKind::AttrDelete
        } else {
            WriteKind::SetAttr
        };
        match write {
            // A module or class the argument names is the object a dotted string names.
            PatchWrite::Attr {
                holder: Holder::Arg(obj),
                name,
                ..
            } if let Some(Val::Ref(fqn)) = self.val(obj) => {
                let holder = Holder::Dotted(fqn.clone());
                let (name, ends) = match name {
                    Name::Arg(n) => (self.resolved_str(n), self.key_name(n).ends()),
                    Name::Named(n) => (Some(n), None),
                    Name::Unknown => (None, None),
                };
                self.named_patch(&holder, (name.as_deref(), ends), kind, span);
            }
            PatchWrite::Attr {
                holder: Holder::Arg(obj),
                name,
                ..
            } => {
                let (name, name_var) = match name {
                    Name::Arg(n) => (self.key_name(n), Some(n)),
                    Name::Named(n) => (AttrName::Named(n.into()), None),
                    Name::Unknown => (AttrName::Unknown, None),
                };
                let owner = self.owner_of(obj);
                self.write_named(owner, (&name, name_var), deletes, kind, span);
            }
            PatchWrite::Attr { holder, name, .. } => {
                self.named_patch(&holder, (name.named().as_deref(), None), kind, span);
            }
            // `patch.dict(d, values, k=v)` stores items into a container known to hold them, as
            // subscript stores do: into a namespace, the names `values` and the keywords give;
            // into a container of unknown class, items heki cannot tie.
            PatchWrite::Items {
                holder: Holder::Arg(obj),
                values,
                keys,
                ..
            } => match self.dict_of.get(&obj).cloned() {
                Some(owner) => {
                    let keys = keys.into_iter().map(|key| match key {
                        Name::Named(key) => AttrName::Named(key.into()),
                        _ => AttrName::Unknown,
                    });
                    let names: Vec<AttrName<'_>> = values
                        .map(|v| self.update_keys(v))
                        .into_iter()
                        .chain(keys)
                        .collect();
                    for name in names {
                        self.write_named(
                            owner.clone(),
                            (&name, None),
                            false,
                            WriteKind::DictDirect,
                            span,
                        );
                    }
                }
                None => {
                    if self.unknown_class(obj) {
                        let kind = WriteKind::ContainerMut;
                        self.unresolved(Unresolved::Items(None), Some(obj), kind, span);
                    }
                    let key = (None, EntryKey::Written);
                    self.container_mut(obj, "update", true, None, key, span);
                }
            },
            PatchWrite::Items { holder, name, .. } => {
                let kind = WriteKind::ContainerMut;
                self.named_patch(&holder, (name.named().as_deref(), None), kind, span);
            }
        }
    }

    /// A write of `kind` of the attribute `name` of the object a dotted string or a decorator
    /// names (`holder`): a module's global, a class attribute, a name outside the project, or,
    /// when heki cannot name the object or the attribute (`ends`: the constant text at the ends
    /// of its name), an unresolved write.
    fn named_patch(
        &mut self,
        holder: &Holder<VarId>,
        (name, ends): (Option<&str>, Option<Box<NameEnds>>),
        kind: WriteKind,
        span: Span,
    ) {
        let named = match holder {
            Holder::Dotted(text) => patches::named(self.cx.project, text),
            _ => Named::Unknown,
        };
        let Some(name) = name else {
            let class_object = match named {
                Named::Class(class) => Some(ClassObjectOf::Class(class)),
                _ => None,
            };
            let what = Unresolved::Anything;
            let name = ComputedName {
                ends,
                ..ComputedName::default()
            };
            return self.unresolved_named(what, None, (kind, span), name, None, class_object);
        };
        self.loads_dynamically |=
            self.opt_in.imports && imports::patch_reaches_imports(&named, name);
        match named {
            Named::Module(module) => {
                let access = AccessKind::NamespaceWrite(Some(kind));
                self.namespace_access(&module, name, access, span);
            }
            Named::Class(class) => {
                let key = (None, EntryKey::Written);
                self.typed_site(class, name, key, kind, span, Written::default());
            }
            Named::Outside(holder) => {
                self.external_write(format!("{holder}.{name}"), None, kind, span)
            }
            Named::Unknown => {
                self.unresolved(Unresolved::Receiver(name.to_owned()), None, kind, span)
            }
        }
    }

    /// Keep the start of a party by the call of `row`'s library function at `span`
    /// ([`starts::PartyStart`]), with what it hands the party. The object ending the party is
    /// the call's result or its receiver, as the row says: the result only when the instruction
    /// at [`Self::pos`] makes the call (`own`).
    fn party_start(
        &mut self,
        row: &'a heki_kb::Starts,
        symbol: &str,
        passed: Passed<'_>,
        span: Span,
        own: bool,
    ) {
        let value = |slot: &Option<heki_kb::ArgSlot>| {
            let slot = slot.as_ref()?;
            let v = passed.var((slot.arg, slot.param.as_deref()))?;
            Some(self.party_value(v))
        };
        let handle = match row.handle {
            Some(heki_kb::PartyHandle::Result) if own => {
                let (bb, index) = self.pos;
                self.f.block(bb).insts.get(index).and_then(|i| i.kind.dst())
            }
            Some(heki_kb::PartyHandle::Receiver) => passed.recv,
            _ => None,
        };
        // A thread or process object runs the callable its construction is handed.
        let target = value(&row.target).or_else(|| {
            let made = self.construction_target(passed.recv?)?;
            Some(self.party_value(made))
        });
        let start = starts::PartyStart {
            span,
            symbol: symbol.to_owned(),
            party: row.party,
            argv: value(&row.argv),
            env: value(&row.env),
            cwd: value(&row.cwd),
            target,
            waits: row.waits,
            handle: None,
        };
        self.pending_starts.push(starts::Pending {
            start,
            handle,
            ends: &row.ends,
        });
    }

    /// The callable the construction of the object `recv` holds is handed, when a library call
    /// making one thread or process object made it (`threading.Thread(target=f)`,
    /// `[[calls_unawaited]]`).
    fn construction_target(&self, recv: VarId) -> Option<VarId> {
        self.party_targets.get(&self.shape.copy_root(recv)).copied()
    }

    /// Keep the callable the call of `symbol` the instruction at [`Self::pos`] makes hands the
    /// thread or process object it returns ([`Self::party_targets`]).
    fn party_target(&mut self, symbol: &str, passed: Passed<'_>) {
        let row = self.cx.kb.calls_unawaited.get(symbol);
        let Some(row) = row.filter(|row| row.runs_on.is_some()) else {
            return;
        };
        let (bb, index) = self.pos;
        let made = self.f.block(bb).insts.get(index).and_then(|i| i.kind.dst());
        let handed = passed.var((row.arg, row.param.as_deref()));
        if let (Some(made), Some(handed)) = (made, handed) {
            self.party_targets.insert(made, handed);
        }
    }

    /// Keep the call of the catalog's `symbol` (`entry`) at `span` when it takes a timeout
    /// ([`heki_kb::EcosystemEntry::timeout_slot`], [`heki_kb::Starts::timeout`]), with what it
    /// passes there; and the value of a clock call the instruction at [`Self::pos`] makes
    /// (`own`), which a deadline adds a budget to.
    fn wait_call(
        &mut self,
        entry: &heki_kb::EcosystemEntry,
        symbol: &str,
        passed: Passed<'_>,
        span: Span,
        own: bool,
    ) {
        let row = || self.cx.kb.starts(symbol)?.timeout.as_ref();
        let slot = (entry.timeout_slot()).or_else(|| row().map(|t| (t.arg, t.param.as_deref())));
        if let Some(slot) = slot {
            (self.pending_waits).push((span, symbol.to_owned(), passed.bound(slot)));
        }
        if own && entry.nondeterminism == Some(heki_kb::Nondeterminism::Clock) {
            let (bb, index) = self.pos;
            let made = self.f.block(bb).insts.get(index).and_then(|i| i.kind.dst());
            self.clock_values.extend(made);
        }
    }

    /// [`EffectSummary::waits`] from the waits and project calls the body makes, once every
    /// clock call is known.
    fn wait_facts(&mut self) {
        let calls = std::mem::take(&mut self.pending_waits);
        let handed = std::mem::take(&mut self.pending_handed);
        if calls.is_empty() && handed.is_empty() {
            return;
        }
        let calls: Vec<waits::WaitCall> = (calls.into_iter())
            .map(|(span, symbol, bound)| waits::WaitCall {
                span,
                symbol,
                timeout: match bound {
                    resolver::BoundArg::Var(v) => self.timeout_value(v),
                    resolver::BoundArg::Unbound => waits::Timeout::ABSENT,
                    resolver::BoundArg::Unpacked => waits::Timeout {
                        from: waits::TimeoutFrom::Other,
                        ..waits::Timeout::ABSENT
                    },
                },
            })
            .collect();
        // A value of no source the walk up a chain reads is not kept: its call is "not
        // followed" all the same, and the language server keeps these facts for every call.
        let handed: Vec<waits::Handed> = (handed.into_iter())
            .map(|(span, callee, param, v)| waits::Handed {
                span,
                callee,
                param,
                value: self.timeout_value(v),
            })
            .filter(|h| h.value.from != waits::TimeoutFrom::Other)
            .collect();
        let facts = self.summary.waits.get_or_insert_with(Box::default);
        facts.calls.extend(calls);
        facts.handed.extend(handed);
    }

    /// Where the value `v` given as a timeout comes from ([`waits::TimeoutFrom`]), in this
    /// order: a deadline it is computed from, the parameter it is on every path, the constant
    /// it is (`None` for none), the parameters it is computed from or may be. The values it is
    /// computed from are followed through copies, phis, operators, and the arguments and
    /// receivers of calls, at most [`MAX_TIMEOUT_VALUES`] of them; an attribute's object is not
    /// followed.
    fn timeout_value(&self, v: VarId) -> waits::Timeout {
        let root = self.shape.copy_root(v);
        let mut derived = 0u64;
        let mut deadline = None;
        let mut seen: FxHashSet<VarId> = FxHashSet::from_iter([v]);
        // Each value with the name of the nearest variable it is reached from: a deadline is
        // named by the local holding the sum, not by the sum's own temporary.
        let mut values = vec![(v, self.f.source_var_name(v))];
        let mut at = 0;
        while let Some(&(u, name)) = values.get(at).filter(|_| at < MAX_TIMEOUT_VALUES) {
            at += 1;
            derived |= self.may_params.get(&u).copied().unwrap_or(0);
            let mut inputs = Vec::new();
            if !self.phi_inputs(u, &mut inputs) {
                match self.defs.get(&u).map(|i| &i.kind) {
                    Some(InstKind::Copy { src, .. }) => inputs.push(*src),
                    Some(InstKind::UnaryOp { operand, .. }) => inputs.push(*operand),
                    Some(InstKind::BinOp { op, lhs, rhs, .. }) => {
                        let clock = |x: VarId| self.clock_values.contains(&self.shape.copy_root(x));
                        if *op == BinOpKind::Add && (clock(*lhs) || clock(*rhs)) {
                            deadline = deadline.or(Some(name));
                        }
                        inputs.extend([*lhs, *rhs]);
                    }
                    Some(InstKind::Call { args, kwargs, .. }) => {
                        inputs.extend(args.iter().chain(kwargs.iter().map(|(_, a)| a)));
                    }
                    Some(InstKind::MethodCall {
                        recv, args, kwargs, ..
                    }) => {
                        inputs.push(*recv);
                        inputs.extend(args.iter().chain(kwargs.iter().map(|(_, a)| a)));
                    }
                    _ => {}
                }
            }
            let named = |x: VarId| (x, self.f.source_var_name(x).or(name));
            values.extend(inputs.into_iter().filter(|x| seen.insert(*x)).map(named));
        }
        // The parameter itself on every path; one replaced on some path (`if timeout is None:
        // timeout = 5`) is a value computed from it.
        let whole = match self.param_alias.get(&v) {
            Some((i, None)) if *i < 64 => 1u64 << i,
            _ => 0,
        };
        let from = match deadline {
            Some(name) => waits::TimeoutFrom::Deadline(name.map(str::to_owned)),
            None if whole != 0 => waits::TimeoutFrom::Param(whole),
            None => match timeout_of_fact(&self.arg_fact(v)) {
                Some(from) => from,
                None if derived != 0 => waits::TimeoutFrom::Derived(derived),
                None => waits::TimeoutFrom::Other,
            },
        };
        let name = (self.f.source_var_name(v)).or_else(|| self.f.source_var_name(root));
        waits::Timeout {
            from,
            text: name.map(str::to_owned),
            span: self.shape.inst(root).map(|i| i.span),
            default: false,
        }
    }

    /// A value a call hands a party, by the name the source gives it or the expression
    /// computing it.
    fn party_value(&self, v: VarId) -> starts::PartyValue {
        let root = self.shape.copy_root(v);
        let name = (self.f.source_var_name(v)).or_else(|| self.f.source_var_name(root));
        starts::PartyValue {
            name: name.map(str::to_owned),
            span: self.shape.inst(root).map(|i| i.span),
            params: self.may_params.get(&v).copied().unwrap_or(0),
        }
    }

    /// The call of the library's `symbol` at `span`; `own` when the instruction at [`Self::pos`]
    /// makes it, whose targets are then complete when the instruction's are
    /// ([`Self::targets_complete`]).
    fn external_call(
        &mut self,
        (bb, span): (BlockId, Span),
        symbol: String,
        passed: Passed<'_>,
        is_awaited: bool,
        own: bool,
        runner: Runner,
    ) {
        let args = passed.args;
        if let Some(patch) = self.cx.kb.patch(&symbol) {
            // A patcher used as a decorator replaces its target in the function it decorates.
            if !(patch.patcher && self.decorates(span)) {
                if self.opt_in.must_effects && patches::replaces_attributes(patch) {
                    self.patch_in_force_from(span);
                }
                let kwargs: Vec<(Option<&str>, VarId)> = (passed.kwargs.iter())
                    .map(|(k, v)| (k.as_deref(), *v))
                    .collect();
                let string = |v: VarId| match self.resolved_str(v) {
                    Some(text) => Some(Some(text)),
                    None => matches!(self.val(v), Some(Val::Inst(c, _)) if c == "builtins.str")
                        .then_some(None),
                };
                let site = self.patch_undo_site(&symbol, patch, (args, &kwargs), string, span);
                let writes = patches::patch_writes(patch, args, &kwargs, string);
                if let Some(site) = site {
                    (self.summary.patch_undos.get_or_insert_with(Box::default)).insert(site);
                }
                for write in writes {
                    self.patch_write(write, patch.deletes, span);
                }
                if let Some((container, key)) = patches::patch_item(patch, args, &kwargs) {
                    let key_const = self.resolved_str(key);
                    match container {
                        ItemContainer::Arg(container) => {
                            let deletes = patch.deletes;
                            self.subscript_write(
                                container,
                                key_const.as_deref(),
                                key,
                                deletes,
                                span,
                            );
                        }
                        ItemContainer::Library(container) => {
                            self.external_write(container, key_const, WriteKind::ContainerMut, span)
                        }
                    }
                }
            }
        }
        if symbol == "builtins.setattr" || symbol == "builtins.object.__setattr__" {
            let Some(obj) = args.first() else { return };
            let name = args.get(1).map_or(AttrName::Unknown, |a| self.key_name(*a));
            if self.refused(&symbol, *obj, &name) {
                return;
            }
            let owner = self.owner_of(*obj);
            let name = (&name, args.get(1).copied());
            self.write_named(owner, name, false, WriteKind::SetAttr, span);
            return;
        }
        if symbol == "builtins.delattr" || symbol == "builtins.object.__delattr__" {
            let Some(obj) = args.first() else { return };
            let name = args.get(1).map_or(AttrName::Unknown, |a| self.key_name(*a));
            if self.refused(&symbol, *obj, &name) {
                return;
            }
            let owner = self.owner_of(*obj);
            let name = (&name, args.get(1).copied());
            self.write_named(owner, name, true, WriteKind::AttrDelete, span);
            return;
        }
        let read_kind = match symbol.as_str() {
            "builtins.getattr" | "builtins.object.__getattribute__" => Some(ReadKind::GetAttr),
            "builtins.hasattr" => Some(ReadKind::HasAttr),
            _ => None,
        };
        if let (Some(kind), Some(obj)) = (read_kind, args.first()) {
            let owner = self.owner_of(*obj);
            match args.get(1).and_then(|a| self.resolved_str(*a)) {
                Some(attr) => self.typed_read(owner, &attr, kind, span),
                None => self.computed_read(&owner, kind, span),
            }
            return;
        }
        if self.opt_in.raises && symbol == "sys.exit" && self.is_one(passed.args.first()) {
            self.exits_with_one = true;
        }
        // A call starting a party needs no entry: its row is read only while a reader of starts
        // runs, and an entry it lacks is one with no other fact.
        let starts = (self.opt_in.starts)
            .then(|| self.cx.kb.starts(&symbol))
            .flatten()
            .filter(|row| is_awaited || !row.when_awaited);
        let unlisted = heki_kb::EcosystemEntry::default();
        if self.opt_in.starts && own {
            self.party_target(&symbol, passed);
        }
        let Some(entry) = self.cx.catalog(&symbol).or(starts.map(|_| &unlisted)) else {
            return;
        };
        if let Some(row) = starts {
            self.party_start(row, &symbol, passed, span, own);
        }
        if self.opt_in.waits {
            self.wait_call(entry, &symbol, passed, span, own);
        }
        // An excluded entry (logging) is never reported: of its effects it keeps only the write
        // to the output, and only while a reader of that runs (`heki inspect`).
        let output = self.opt_in.output && entry.effects.contains(&ExecEffectKind::Output);
        if entry.excluded && !output {
            return;
        }
        if self.opt_in.raises && !entry.raises.is_empty() {
            self.catalog_raises(bb, entry, &symbol, passed, span);
        }
        let case = entry.case_for(|i, k| passed.fact((i, k), |v| self.arg_fact(v)));
        // An awaited call never blocks the loop itself; loop-sensitive
        // effects (`DbQuery`, `UnpooledClientAlloc`, ...) are kept for EFF102 / EFF103. A schema
        // or setting statement is no data query, though running it still blocks.
        let ddl = self.runs_ddl(&symbol, args.first().copied());
        // A connection option does not wait on the database (`PRAGMA busy_timeout = 5000`).
        let setting = ddl && self.runs_connection_setting(&symbol, args.first().copied());
        // A wait on a future known to be done returns at once.
        let finished = entry.waits_until_done
            && passed.recv.is_some_and(|r| {
                self.guards
                    .finished_at(&self.guard_inputs(), bb, self.pos.1, r)
            });
        let started = starts.map_or(&[][..], heki_kb::Starts::effects);
        let mut effects: std::collections::BTreeSet<ExecEffectKind> = entry
            .effects_in(case)
            .iter()
            .copied()
            .chain(started.iter().copied())
            .filter(|e| !((is_awaited || finished) && BLOCKING_EFFECTS.contains(e)))
            .filter(|e| !runner.hides(*e))
            .filter(|e| {
                *e != ExecEffectKind::Checkpoint || self.checkpoint_counts(&symbol, is_awaited)
            })
            .filter(|e| self.opt_in.keeps(*e))
            .filter(|e| !entry.excluded || *e == ExecEffectKind::Output)
            .filter(|e| !(ddl && *e == ExecEffectKind::DbQuery))
            .filter(|e| !(setting && *e == ExecEffectKind::BlockingDb))
            .collect();
        // A `put` waits only on a bounded queue: the code may decide its capacity here, or leave
        // it to the project (what the callers bind to a parameter).
        let mut while_full = None;
        if entry.waits_while_full {
            let waits: BTreeSet<ExecEffectKind> = effects
                .iter()
                .copied()
                .filter(|e| BLOCKING_EFFECTS.contains(e))
                .collect();
            if !waits.is_empty() {
                let capacity = passed
                    .recv
                    .map_or_else(CapacityOf::unknown, |r| self.capacity_of(r).capacity);
                effects.retain(|e| !waits.contains(e));
                match capacity.decided() {
                    Some(Some(Answer::Known(Bound::Bounded))) => effects.extend(waits),
                    Some(_) => {}
                    None => {
                        while_full = Some(WhileFull {
                            effects: waits,
                            capacity,
                        });
                    }
                }
            }
        }
        if let Some(k) = entry.offloads_blocking_arg
            && let Some((p, None)) = args
                .get(usize::from(k))
                .and_then(|a| self.param_alias.get(a))
        {
            self.summary.offloads_blocking_params |= 1u64 << p;
        }
        if effects.is_empty() && entry.offloads_blocking_arg.is_none() && while_full.is_none() {
            return;
        }
        let occurrence = self.guards.occurrence(&self.guard_inputs(), bb);
        // Reports and contracts name the library API a catalog class's method is.
        let api = entry.api.clone().unwrap_or_else(|| symbol.clone());
        let flagged = match case {
            Some(_) => None,
            None => self.forwarded_flag(entry, passed),
        };
        let occurrence_of = |e: &ExecEffectKind| match flagged {
            Some((off, param)) if !off.contains(e) => {
                let mut needs_flag = occurrence.clone();
                needs_flag.inputs.insert(InputGuard {
                    subject: GuardSubject { param, attr: None },
                    test: crate::GuardTest::Truthy,
                    holds: true,
                });
                needs_flag
            }
            _ => occurrence.clone(),
        };
        // A queue that only the function's parameter can make bounded: each call decides, so
        // the wait is an effect needing a bounded queue there. Any other is resolved over the
        // project before propagation (`capacity::ParamCapacities::realize`).
        let own_param = while_full.as_ref().and_then(|w| {
            let c = &w.capacity;
            match (c.fixed, c.params.iter().collect::<Vec<_>>().as_slice()) {
                (None | Some(Answer::Known(Bound::Unbounded)), [(f, p)]) if f == self.key => {
                    Some(*p)
                }
                _ => None,
            }
        });
        let guarded = own_param.and(while_full.as_ref()).map(|w| &w.effects);
        let by_value = match case {
            Some(_) => Vec::new(),
            None => self.value_guards(&symbol, entry, passed, &effects),
        };
        // A target the call leaves out has no effect of the function's: its site alone stays.
        let left_out = self.left_out;
        let may = effects.iter().chain(guarded.into_iter().flatten());
        for e in may.filter(|_| !left_out) {
            let mut guards = crate::EffectGuards {
                bounded_queue: own_param.filter(|_| !effects.contains(e)),
                ..occurrence_of(e)
            };
            guards.inputs.extend(
                by_value
                    .iter()
                    .filter(|(of, _)| of == e)
                    .map(|(_, g)| g.clone()),
            );
            if *e == ExecEffectKind::Output {
                self.effect_point(raises::Targets {
                    output: true,
                    ..raises::Targets::default()
                });
            }
            let had = !self.summary.direct_exec_effects.insert(*e);
            guards::add_occurrence(&mut self.summary.exec_guards, *e, had, &guards);
            let chain = vec![Arc::new(self.hop(api.clone(), span))];
            let needs = witness::needs_of(&guards.inputs);
            let cleanup = self.in_cleanup(bb, span);
            self.summary.add_way(*e, needs, cleanup, chain, true);
        }
        for w in while_full
            .iter()
            .filter(|_| own_param.is_none() && !left_out)
        {
            for e in &w.effects {
                self.summary.capacity_waits.push(CapacityWait {
                    wait: WhileFull {
                        effects: BTreeSet::from([*e]),
                        capacity: w.capacity.clone(),
                    },
                    guards: occurrence_of(e),
                    hop: self.hop(api.clone(), span),
                    cleanup: self.in_cleanup(bb, span),
                });
            }
        }
        // The catalog describes the library's class: a project subclass may override the
        // method, and then the call runs no catalogued implementation.
        let complete = own && self.targets_complete();
        // One of the targets of a call running one of several: what it has on every call is
        // the call's when every other target has it too (`callgraph::site_must_chain`).
        let one_of = own && self.one_of.is_some();
        let unconditional = if self.opt_in.must_effects && (complete || one_of) {
            self.unconditional(entry, case, passed, &effects)
        } else {
            0
        };
        let must: Vec<ExecEffectKind> = effects
            .iter()
            .copied()
            .filter(|e| complete && unconditional & crate::effect_bit(*e) != 0)
            .collect();
        let given = if self.opt_in.must_effects && complete && case.is_none() {
            self.given_waits(&symbol, entry, passed, &effects, unconditional)
        } else {
            Vec::new()
        };
        let hop =
            (!must.is_empty() || !given.is_empty()).then(|| Arc::new(self.hop(api.clone(), span)));
        let target = CallTarget::Layer2 {
            symbol: api,
            effects,
            offloads_blocking_arg: entry.offloads_blocking_arg,
            async_safe: entry.async_safe,
            unconditional,
        };
        let mut site = self.site(bb, target, is_awaited, span);
        site.complete &= own;
        site.left_out = left_out;
        // A patch in force may have replaced the call by a double.
        if let Some(hop) = hop.filter(|_| !site.under_patch) {
            for e in must {
                if site.made_on_every_return(e) {
                    let facts = self.summary.must_exec.get_or_insert_with(Box::default);
                    facts.effects.insert_new(e, || vec![Arc::clone(&hop)]);
                } else if site.progress_for(e) == Progress::Returned {
                    self.returned_calls.push((e, self.pos, Arc::clone(&hop)));
                }
            }
            for (e, param, test) in given {
                if site.made_on_every_return(e) {
                    let facts = self.summary.must_exec.get_or_insert_with(Box::default);
                    facts
                        .given
                        .insert(e, vec![(param, test)], vec![Arc::clone(&hop)], Vec::new());
                }
            }
        }
        let queues = while_full.map(|w| {
            Box::new(SiteQueues {
                while_full: Some(w),
                handed: Vec::new(),
            })
        });
        self.sites.push(CallSite { queues, ..site });
    }

    /// The `effects` of a call of `entry` it has whatever the state and the arguments it does
    /// not show (`CallTarget::Layer2::unconditional`, for a call whose only target is the
    /// catalogued one): a database effect only where the entry
    /// `emits` it on every call, and none when a case of the entry that sets effects or when
    /// they wait tests an argument that may be computed from a parameter of the function
    /// (`resolver::from_parameter`), which its callers may pass a value selecting the case. A case
    /// that only types the result leaves the call's effects as they are. An argument heki cannot
    /// evaluate otherwise is one the call waits on (R6).
    fn unconditional(
        &self,
        entry: &heki_kb::EcosystemEntry,
        case: Option<&heki_kb::ArgCase>,
        passed: Passed<'_>,
        effects: &BTreeSet<ExecEffectKind>,
    ) -> u16 {
        let deciding = |c: &&heki_kb::ArgCase| c.effects.is_some() || c.emits.is_some();
        let from_caller = entry
            .cases
            .iter()
            .filter(deciding)
            .flat_map(|c| std::iter::once(c).chain(c.also.as_deref()))
            .any(|c| {
                passed.var((c.arg, c.param.as_deref())).is_some_and(|v| {
                    resolver::from_parameter(
                        &|d| self.defs.get(&d).copied(),
                        &|x, next| self.phi_inputs(x, next),
                        &|x| self.is_param(x),
                        v,
                    )
                })
            });
        if from_caller {
            return 0;
        }
        effects
            .iter()
            .filter(|e| on_every_call(entry.emits_in(case), **e))
            .fold(0, |mask, e| mask | crate::effect_bit(*e))
    }

    /// A case of a catalog entry with its tests only ([`crate::ValueTest::Cases`]), and what
    /// the call passes as the `uri` the case reads.
    fn case_tests(
        &self,
        case: &heki_kb::ArgCase,
        passed: &Passed<'_>,
    ) -> (heki_kb::ArgCase, heki_kb::sqlite::UriFlag) {
        let uri = case.uri_flag(|i, k| passed.fact((i, k), |v| self.arg_fact(v)));
        let tests = heki_kb::ArgCase {
            effects: None,
            return_type: None,
            emits: None,
            ..case.clone()
        };
        (tests, uri)
    }

    /// The effects of a call of `entry` (`symbol`) that selects no case which the call has on
    /// every call when its callers pass a value that passes a test of the function's parameter
    /// (`MustExec::given`): the parameter is the argument every case tests, and a case, or
    /// passing none, has the effect on every call ([`on_every_call`]); or the call is made on the
    /// parameter, or on what catalog methods return of it, and a state of its library class has
    /// the effect on every call. Each with the parameter and the test; none of `unconditional`.
    fn given_waits(
        &self,
        symbol: &str,
        entry: &heki_kb::EcosystemEntry,
        passed: Passed<'_>,
        effects: &BTreeSet<ExecEffectKind>,
        unconditional: u16,
    ) -> Vec<(ExecEffectKind, u8, crate::ValueTest)> {
        let open = effects
            .iter()
            .copied()
            .filter(|e| unconditional & crate::effect_bit(*e) == 0);
        let argument = entry
            .case_slot()
            .and_then(|at| passed.var(at))
            .and_then(|v| self.own_param(v));
        let method = symbol.rsplit('.').next().unwrap_or(symbol);
        let receiver = passed
            .recv
            .filter(|_| entry.cases.is_empty())
            .and_then(|r| self.receiver_root(r, method));
        let mut out = Vec::new();
        for e in open {
            let waits = |case: Option<&heki_kb::ArgCase>| {
                entry.effects_in(case).contains(&e) && on_every_call(entry.emits_in(case), e)
            };
            let test = if let Some(param) = argument {
                let otherwise = waits(None);
                let mut cases: Vec<_> = entry
                    .cases
                    .iter()
                    .map(|c| {
                        let (tests, uri) = self.case_tests(c, &passed);
                        (tests, uri, waits(Some(c)))
                    })
                    .collect();
                // Cases after the last one deciding otherwise than passing none give the same.
                while cases.last().is_some_and(|(_, _, w)| *w == otherwise) {
                    cases.pop();
                }
                let some = otherwise || cases.iter().any(|(_, _, w)| *w);
                some.then_some((param, crate::ValueTest::Cases { cases, otherwise }))
            } else if let Some((param, library, methods)) = &receiver {
                let kb = self.cx.kb;
                let states: Option<Vec<(String, bool)>> = kb
                    .states_of(library)
                    .map(|state| {
                        let waits = match state_call(kb, state, methods)? {
                            StateCall::Entry(s) => {
                                s.cases.is_empty()
                                    && s.effects.contains(&e)
                                    && on_every_call(s.emits, e)
                            }
                            StateCall::Uncatalogued => false,
                        };
                        Some((state.to_owned(), waits))
                    })
                    .collect();
                states
                    .filter(|s| s.iter().any(|(_, w)| *w))
                    .map(|s| (*param, crate::ValueTest::States(s)))
            } else {
                None
            };
            out.extend(test.map(|(param, test)| (e, param, test)));
        }
        out
    }

    /// A `[[tool.heki.ecosystem]]` entry naming the function declares what calling it does, as
    /// for an external function (the built-in catalog does not apply to project code): its
    /// `effects` run in the body, its `offloads_blocking_arg` (the receiver not counted) is a
    /// parameter the body offloads, and `excluded` / `async_safe` keep every effect / the
    /// blocking ones from its callers.
    fn apply_declaration(&mut self) {
        let fqn = self.key.fqn();
        let Some(entry) = self.cx.kb.declared(&fqn) else {
            return;
        };
        let hidden: BTreeSet<ExecEffectKind> = if entry.excluded {
            let loop_sensitive = [
                ExecEffectKind::UnpooledClientAlloc,
                ExecEffectKind::DbQuery,
                ExecEffectKind::QuadraticRealloc,
            ];
            BLOCKING_EFFECTS
                .iter()
                .copied()
                .chain(loop_sensitive)
                .collect()
        } else if entry.async_safe {
            BLOCKING_EFFECTS.iter().copied().collect()
        } else {
            BTreeSet::new()
        };
        for &e in entry.effects.iter().filter(|e| self.opt_in.keeps(**e)) {
            let had = !self.summary.direct_exec_effects.insert(e);
            guards::add_occurrence(
                &mut self.summary.exec_guards,
                e,
                had,
                &crate::EffectGuards::default(),
            );
            let chain = vec![Arc::new(self.hop(fqn.clone(), self.f.span))];
            self.summary.add_way(e, Vec::new(), false, chain, true);
        }
        if let Some(k) = entry.offloads_blocking_arg {
            let static_method = self
                .f
                .has_decorator(&["staticmethod"], heki_ast::Branches::Any);
            let bound_first = self.f.owner_class_qualname.is_some() && !static_method;
            let p = u32::from(k) + u32::from(bound_first);
            if p < 64 {
                self.summary.offloads_blocking_params |= 1u64 << p;
            }
        }
        self.summary.hide_exec_effects(&hidden);
        self.summary.declared_hidden = hidden;
    }

    /// A flag of the catalog call that only `False` switches off (`Executor.shutdown(wait=...)`,
    /// `Lock.acquire(blocking=...)`), passed on from a parameter of this function: the effects
    /// besides the case's (`.0`) run only when the parameter (`.1`) is true, a guard its callers
    /// decide (`close(wait=False)`). The flags are read for their truth, as the APIs do.
    fn forwarded_flag<'e>(
        &self,
        entry: &'e heki_kb::EcosystemEntry,
        passed: Passed<'_>,
    ) -> Option<(&'e [ExecEffectKind], u8)> {
        entry.cases.iter().find_map(|c| {
            if c.equals != Some(heki_kb::ArgLiteral::Bool(false)) {
                return None;
            }
            let at = (c.arg, c.param.as_deref());
            let v = passed.var(at)?;
            let (p, None) = self.param_alias.get(&v)? else {
                return None;
            };
            Some((c.effects.as_deref()?, *p))
        })
    }

    /// The tests of a parameter of the function the catalog sets on `effects` of a call of
    /// `entry` (`symbol`) that selects no case ([`GuardTest::Value`]): the parameter is the
    /// argument every case of the entry tests, or the receiver the call (or the catalog calls
    /// whose results it is made on) is made on, and some case, or some state of the receiver's
    /// library class, lacks the effect. A caller decides each from the value it binds there.
    fn value_guards(
        &self,
        symbol: &str,
        entry: &heki_kb::EcosystemEntry,
        passed: Passed<'_>,
        effects: &BTreeSet<ExecEffectKind>,
    ) -> Vec<(ExecEffectKind, InputGuard)> {
        let guard = |param, test| InputGuard {
            subject: GuardSubject { param, attr: None },
            test: crate::GuardTest::Value(Box::new(test)),
            holds: true,
        };
        let mut out = Vec::new();
        if let Some(param) = entry
            .case_slot()
            .and_then(|at| passed.var(at))
            .and_then(|v| self.own_param(v))
        {
            for &e in effects {
                let mut cases: Vec<_> = entry
                    .cases
                    .iter()
                    .map(|c| {
                        let (tests, uri) = self.case_tests(c, &passed);
                        (tests, uri, entry.effects_in(Some(c)).contains(&e))
                    })
                    .collect();
                // Cases after the last one without the effect give what passing none does.
                while cases.last().is_some_and(|(_, _, keeps)| *keeps) {
                    cases.pop();
                }
                if !cases.is_empty() {
                    let test = crate::ValueTest::Cases {
                        cases,
                        otherwise: true,
                    };
                    out.push((e, guard(param, test)));
                }
            }
        }
        let method = symbol.rsplit('.').next().unwrap_or(symbol);
        if let Some((param, library, methods)) =
            passed.recv.and_then(|r| self.receiver_root(r, method))
        {
            let kb = self.cx.kb;
            for &e in effects {
                let states: Option<Vec<(String, bool)>> = kb
                    .states_of(&library)
                    .map(|state| {
                        Some((
                            state.to_owned(),
                            state_call(kb, state, &methods)?.may_have(e),
                        ))
                    })
                    .collect();
                if let Some(states) = states.filter(|s| s.iter().any(|(_, keeps)| !keeps)) {
                    out.push((e, guard(param, crate::ValueTest::States(states))));
                }
            }
        }
        out
    }

    /// The function's own parameter `var` is on every path, itself (through copies).
    fn own_param(&self, var: VarId) -> Option<u8> {
        let alias = self.param_alias.get(&var);
        match alias.or_else(|| self.param_alias.get(&self.shape.copy_root(var)))? {
            (p, None) => Some(*p),
            _ => None,
        }
    }

    /// The parameter a method call's receiver `recv` is made from by catalog method calls, the
    /// library class it is an instance of, and the methods called in turn from it, `method`
    /// last (`c.execute(sql).fetchone()`: `c`, `execute`, `fetchone`), when the class has
    /// states the catalog knows.
    fn receiver_root(&self, recv: VarId, method: &str) -> Option<(u8, String, Vec<String>)> {
        let mut methods = vec![method.to_owned()];
        let mut cur = recv;
        for _ in 0..MAX_RECEIVER_CALLS {
            if let Some(p) = self.own_param(cur) {
                let class = self.instance_of(cur)?;
                self.cx.kb.states_of(&class).next()?;
                methods.reverse();
                return Some((p, class, methods));
            }
            let root = self.shape.copy_root(cur);
            let Some(InstKind::MethodCall { recv, method, .. }) =
                self.defs.get(&root).map(|i| &i.kind)
            else {
                return None;
            };
            methods.push(method.clone());
            cur = *recv;
        }
        None
    }

    /// The function returns (through `step`) the result of the read-only producer `producer`
    /// it calls or reads at `span` (`MUT202` return flow; `produced` as the contracts naming
    /// the producer protect its result).
    fn seed_protected(
        &mut self,
        var: VarId,
        producer: String,
        produced: ContractSharing,
        span: Span,
    ) {
        let chain = vec![Arc::new(self.hop(producer.clone(), span))];
        let produced = ProtectedReturn::declared(producer, produced, chain);
        let exit_tests = self.exit_tests();
        let at_exits = |r: &ProtectedReturn, exits: u64| {
            let at = CallTests::default();
            r.at_call(|when| guards::returned_given(when, &at, exit_tests.as_ref(), exits))
        };
        let s = &mut self.summary;
        if let Some(flows) = self.returned_flows.get(&var) {
            for flow in flows {
                let (root, items) = (&mut s.returns_protected, &mut s.returned_items);
                let at_exits = |r: &ProtectedReturn| at_exits(r, flow.exits);
                readonly::returned_into(root, items, Some(&produced), None, *flow, &at_exits);
            }
        } else {
            // The callers ask only about a value the function may return (`may_return`). No
            // argument is known here, so no exit is ruled out: `at_exits` keeps the value.
            let exits = self.returned_exits.get(&var).copied().unwrap_or(0);
            let kept = (self.returned.get(&var)).zip(at_exits(&produced, exits));
            (kept.into_iter())
                .for_each(|(step, p)| ProtectedReturn::add(&mut s.returns_protected, p, *step));
        }
    }

    /// [`CallSite::returned_flows`] of a call whose result is `var`: its flows at positions, else
    /// the whole value through the exits it reaches when it reaches only some, so that a caller
    /// joins what the callee returns under the tests of those exits.
    fn returned_result_flows(&self, var: VarId) -> Option<Vec<ItemFlow>> {
        if let Some(flows) = self.returned_flows.get(&var) {
            return Some(flows.clone());
        }
        let step = *self.returned.get(&var)?;
        let exits = self.returned_exits.get(&var).copied()?;
        (exits != self.all_exits).then_some(vec![ItemFlow {
            read: readonly::Projection::NONE,
            into: readonly::ItemPath::ROOT,
            step,
            exits,
        }])
    }

    /// The tests of the function's inputs holding at each exit returning a value, when one is
    /// behind any ([`EffectSummary::exit_tests`]).
    fn exit_tests(&self) -> Option<ExitTests> {
        let cx = self.guard_inputs();
        let tests: Vec<Vec<InputGuard>> = (self.exit_blocks.iter())
            .map(|b| self.guards.facts_at(&cx, *b))
            .collect();
        tests
            .iter()
            .any(|t| !t.is_empty())
            .then_some(ExitTests(tests))
    }

    /// Keep [`Self::exit_tests`] when the function may return a call's result, for its summary
    /// to join what the callee returns under the tests of the exits returning it.
    fn keep_exit_tests(&mut self) {
        let returns_results =
            (self.sites.iter()).any(|s| s.returned.is_some() || s.returned_flows.is_some());
        if returns_results {
            self.summary.exit_tests = self.exit_tests().map(Box::new);
        }
    }

    /// Whether the function may return `var`, a part of it, or a value derived from it.
    fn may_return(&self, var: VarId) -> bool {
        self.returned.contains_key(&var) || self.returned_flows.contains_key(&var)
    }

    /// Keep the positions where the function returns tuple displays when a value it returns may
    /// be shared (a call's result, a producer's value): a caller reading a position of the tuple
    /// then reads no other exit's value there.
    fn keep_returned_tuples(&mut self) {
        let tuples = std::mem::take(&mut self.returned_tuples);
        if tuples.tuples.is_empty() && !tuples.open {
            return;
        }
        let sourced = self.summary.returns_protected.is_some()
            || self.summary.returned_items.is_some()
            || (self.sites.iter()).any(|s| s.returned.is_some() || s.returned_flows.is_some());
        if sourced {
            (self.summary.returned_items.get_or_insert_default()).join(&tuples);
        }
    }
}

/// The method calls [`Extractor::receiver_root`] follows back from a receiver, at most.
const MAX_RECEIVER_CALLS: usize = 8;

/// The most values a join of callables is followed to ([`Extractor::value_alternatives`]).
const MAX_ALTERNATIVES: usize = 8;

/// Whether a catalog call that does its effects as `emits` says has effect `e` on every call:
/// a database effect only where it is done on every call, except that a SQLite connection that
/// may be in memory sends its statements without waiting; file system I/O only where the call
/// cannot do its work without it; nothing a configuration can switch off.
fn on_every_call(emits: heki_kb::Emits, e: ExecEffectKind) -> bool {
    match emits {
        heki_kb::Emits::Always => true,
        heki_kb::Emits::IfOnDisk => e != ExecEffectKind::BlockingDb,
        heki_kb::Emits::MayAvoidTheFileSystem => e != ExecEffectKind::BlockingFs,
        heki_kb::Emits::UnlessConfiguredOtherwise => false,
        _ => !matches!(e, ExecEffectKind::BlockingDb | ExecEffectKind::DbQuery),
    }
}

/// What calling the catalog methods `methods` in turn on an instance of the catalog class
/// `class` ends in, as the calls written on such an instance resolve: the entry of the last
/// one, or [`StateCall::Uncatalogued`] when a step names no entry or the class of no result.
/// `None` when a step's result depends on its arguments (a case changes the class).
pub(crate) fn state_call<'k>(
    kb: &'k heki_kb::EffectiveEcosystemKb,
    class: &str,
    methods: &[String],
) -> Option<StateCall<'k>> {
    let mut class = class.to_owned();
    let (last, steps) = methods.split_last()?;
    for m in steps {
        let Some(entry) = kb.lookup(&format!("{class}.{m}")) else {
            return Some(StateCall::Uncatalogued);
        };
        if entry.cases.iter().any(|c| c.return_type.is_some()) {
            return None;
        }
        if !entry.returns_receiver_in(None) {
            match entry.return_type_in(None) {
                Some(returned) => class = returned.to_owned(),
                None => return Some(StateCall::Uncatalogued),
            }
        }
    }
    Some(
        kb.lookup(&format!("{class}.{last}"))
            .map_or(StateCall::Uncatalogued, StateCall::Entry),
    )
}

/// [`state_call`].
pub(crate) enum StateCall<'k> {
    Entry(&'k heki_kb::EcosystemEntry),
    /// The calls run nothing the catalog knows of.
    Uncatalogued,
}

impl StateCall<'_> {
    /// Whether the call may have effect `e`, in some case.
    pub(crate) fn may_have(&self, e: ExecEffectKind) -> bool {
        match self {
            Self::Entry(entry) => {
                entry.effects.contains(&e)
                    || entry
                        .cases
                        .iter()
                        .any(|c| entry.effects_in(Some(c)).contains(&e))
            }
            Self::Uncatalogued => false,
        }
    }
}

/// The arguments a call passes, as written, and the keywords a `functools.partial` object it
/// calls holds.
#[derive(Clone, Copy)]
struct Passed<'c> {
    args: &'c [VarId],
    kwargs: &'c [(Option<String>, VarId)],
    /// `InstKind::Call::star_from`.
    star_from: Option<u8>,
    /// The bound receiver of a method call.
    recv: Option<VarId>,
    /// [`Call::held`].
    held: &'c HeldKeywords,
}

impl<'c> Passed<'c> {
    const NOTHING: Passed<'static> = Passed {
        args: &[],
        kwargs: &[],
        star_from: None,
        recv: None,
        held: HeldKeywords::NONE,
    };

    /// The arguments `args`, `kwargs` and `star_from` of a call passing nothing else.
    fn written(
        args: &'c [VarId],
        kwargs: &'c [(Option<String>, VarId)],
        star_from: Option<u8>,
    ) -> Self {
        Self {
            args,
            kwargs,
            star_from,
            recv: None,
            held: HeldKeywords::NONE,
        }
    }

    /// What the call binds to the parameter at position `index` that `keyword` also names
    /// ([`resolver::bound_arg`]): a keyword held for it and not written is an argument with no
    /// variable here, as one a mapping unpacked with `**` passes.
    fn bound(&self, at: (Option<u8>, Option<&str>)) -> resolver::BoundArg {
        match resolver::bound_arg(self.args, self.kwargs, self.star_from, at) {
            resolver::BoundArg::Unbound if self.holds(at.1) => resolver::BoundArg::Unpacked,
            bound => bound,
        }
    }

    /// The variable the call passes there ([`Self::bound`]).
    fn var(&self, at: (Option<u8>, Option<&str>)) -> Option<VarId> {
        match self.bound(at) {
            resolver::BoundArg::Var(v) => Some(v),
            resolver::BoundArg::Unbound | resolver::BoundArg::Unpacked => None,
        }
    }

    /// What the call passes there for the catalog's argument cases ([`resolver::passed_arg`]),
    /// `fact` describing a variable: a held keyword's own fact.
    fn fact(
        &self,
        at: (Option<u8>, Option<&str>),
        fact: impl Fn(VarId) -> heki_kb::ArgFact,
    ) -> Option<heki_kb::ArgFact> {
        match resolver::bound_arg(self.args, self.kwargs, self.star_from, at) {
            resolver::BoundArg::Unbound if self.holds(at.1) => Some(
                at.1.and_then(|k| self.held.get(k))
                    .cloned()
                    .unwrap_or_default(),
            ),
            _ => resolver::passed_arg(self.args, self.kwargs, self.star_from, at, fact),
        }
    }

    /// Whether a held keyword may pass `keyword`.
    fn holds(&self, keyword: Option<&str>) -> bool {
        keyword.is_some_and(|k| self.held.open || self.held.get(k).is_some())
    }
}

/// A `functools.partial` object a call reads ([`Extractor::typed_partial`]).
struct TypedPartial {
    callable: Val,
    /// The named objects `callable` is one of.
    names: Vec<String>,
    held: Held,
    /// The keywords a call through it passes, the callable's own among them when it is a module
    /// global holding a partial object too ([`HeldKeywords::over`]).
    keywords: HeldKeywords,
}

/// A class a `raise` statement constructs ([`Extractor::raised_classes`]).
struct RaisedClass {
    /// The end of the block the statement ends: Python constructs the class after the
    /// statement evaluated its operands.
    at: Position,
    class: VarId,
    /// Where the class is named, or the statement when no expression of it names it there (a
    /// parameter).
    span: Span,
    statement: Span,
}

/// The written parts of a `Call` instruction ([`Extractor::call_value`]).
#[derive(Clone, Copy)]
struct CallParts<'a> {
    kind: &'a InstKind,
    dst: &'a VarId,
    callee: &'a str,
    args: &'a [VarId],
    kwargs: &'a [(Option<String>, VarId)],
    star_from: &'a Option<u8>,
    is_awaited: &'a bool,
    span: Span,
}

/// What a call on a receiver holding an instance of one of several classes runs a method on
/// ([`Extractor::runs_on`]).
enum RunsOn<'m> {
    /// An instance of this class, the one whose MRO alone holds the method's class.
    Member(&'m UnionMember),
    /// An instance of this class: the class of a subclass's override no member's MRO holds, or
    /// the member, where another of its subclasses binds the override too.
    Override(String),
    /// An instance of any of several of the classes, which inherit the method.
    Several,
}

/// One call instruction as [`Extractor::call`] sees it.
#[derive(Clone)]
struct Call<'c> {
    /// The variable the call defines: none for the getter a call of a property runs
    /// (`obj.prop(...)`), whose value only that call uses.
    dst: Option<VarId>,
    /// The called value (`f` of `f(...)`), when it is a variable.
    value: Option<VarId>,
    /// The origin of a bound receiver (`obj` of `obj.m(...)`).
    recv: Option<ArgOrigin>,
    /// The variable holding the bound receiver.
    recv_var: Option<VarId>,
    args: &'c [VarId],
    kwargs: &'c [(Option<String>, VarId)],
    /// `InstKind::Call::star_from`.
    star_from: Option<u8>,
    /// Where `args` start among the instruction's arguments, whose `*` unpacking marks them
    /// (`IrFunction::is_starred` of `dst`); `None` for arguments a partial object holds, which
    /// are never unpacked.
    args_at: Option<usize>,
    is_awaited: bool,
    recv_is_self: bool,
    /// The project class the call constructs (`CallSite::constructs`).
    constructs: Option<String>,
    /// A builtin or a pool calls the callees once per item (`CallSite::per_item`), passing them
    /// these items: `dst` holds what the API returns, never what they return.
    per_item: Option<&'c PassedItems>,
    /// The keywords a `functools.partial` object the call calls holds, which the code does not
    /// show (a table's item, a module global, a class attribute: [`TypeCtx::method_keywords`],
    /// [`TypeCtx::called_keywords`]); one the call writes replaces it.
    held: &'c HeldKeywords,
    span: Span,
    /// For the call on a receiver of one of several classes that one of them runs
    /// ([`Extractor::one_of_calls`]): that class, whose instance the receiver then is.
    member: Option<&'c UnionMember>,
    /// The member a method call names (`obj.<method>(...)`), which the receiver's class looks up.
    method: Option<&'c str>,
}

impl<'c> Call<'c> {
    fn passed(&self) -> Passed<'c> {
        Passed {
            args: self.args,
            kwargs: self.kwargs,
            star_from: self.star_from,
            recv: self.recv_var,
            held: self.held,
        }
    }
}

/// How a call binds the parameters of one callee ([`Extractor::bindings`]), as Python binds
/// them.
#[derive(Default)]
struct Bindings<'c> {
    /// Each positional argument with its slot ([`Extractor::positional_slots`]): the parameter
    /// it binds, if any, is [`FunctionDecl::positional_param`].
    slots: Vec<(usize, VarId)>,
    /// Each keyword the call passes by name ([`Keywords`]) with the parameter it binds
    /// ([`FunctionDecl::keyword_param`]); one binding none lands in `**kwargs`, or the call
    /// raises `TypeError`.
    keywords: Vec<(Cow<'c, str>, KwArg<'c>, Option<usize>)>,
    /// `*` unpacking, or `**` unpacking of anything but a constant dict display, may pass any
    /// parameter an argument binds.
    unpacks: bool,
    /// Two keywords share a name: the call raises `TypeError`.
    repeated: bool,
    /// The callee is handed arguments heki does not know ([`Self::unknown`]).
    unknown: bool,
}

impl Bindings<'_> {
    /// The bindings of a call whose arguments a decorator may replace
    /// ([`ProjectDecls::binds_call_arguments`]): no argument binds a known parameter, and any
    /// parameter may be bound or left to its default.
    fn unknown() -> Self {
        Self {
            unpacks: true,
            unknown: true,
            ..Self::default()
        }
    }

    /// Whether the call raises `TypeError` instead of running `decl` (whose first positional
    /// argument binds parameter `offset`, the receiver taking the slots before it): two keywords
    /// share a name, a keyword binds a parameter a position binds too, a keyword binds no
    /// parameter and `decl` takes no `**kwargs`, a position is past the positional parameters
    /// and `decl` takes no `*args`, or a parameter without a default is left unbound where no
    /// unpacking may bind it ([`Self::unpacks`]). The work is that of the call's arguments: the
    /// parameters without a default are counted in the declaration
    /// ([`FunctionDecl::required_positional`]).
    fn raises(&self, decl: &FunctionDecl, offset: usize) -> bool {
        let passed = offset + self.slots.len();
        let by_position = |p: usize| decl.positional_param(p).is_some() && p < passed;
        let doubled = self.repeated
            || self
                .keywords
                .iter()
                .any(|&(_, _, p)| p.map_or(!decl.has_kwargs, by_position));
        let past_positionals = passed
            .checked_sub(1)
            .is_some_and(|last| decl.positional_param(last).is_none());
        if doubled || (past_positionals && !decl.has_varargs) {
            return true;
        }
        let required = usize::from(decl.required_positional);
        let first_keyword_only = usize::from(decl.positional_params);
        let keyword_only = |p: usize| {
            p.checked_sub(first_keyword_only)
                .is_some_and(|j| j < 8 && decl.required_keyword_only >> j & 1 == 1)
        };
        // The receiver and the positions bind the leading parameters, the keywords the others.
        let (mut bound, mut bound_keyword_only) = (passed.min(required), 0);
        for p in self.keywords.iter().filter_map(|k| k.2) {
            bound += usize::from(p < required);
            bound_keyword_only += usize::from(keyword_only(p));
        }
        !self.unpacks
            && (bound < required
                || bound_keyword_only < decl.required_keyword_only.count_ones() as usize)
    }

    /// The arguments `*args` and `**kwargs` collect, by their parameter's position: a new tuple
    /// or dict of them in each call, equal from one call to the next when they are. None when
    /// the call unpacks, or a keyword it collects is a value a partial object holds.
    fn collected(&self, decl: &FunctionDecl) -> Vec<(usize, Vec<VarId>)> {
        if self.unpacks {
            return Vec::new();
        }
        let positions = (self.slots.iter())
            .filter(|(slot, _)| decl.positional_param(*slot).is_none())
            .map(|(_, a)| *a)
            .collect();
        let keywords: Option<Vec<VarId>> = (self.keywords.iter())
            .filter(|k| k.2.is_none())
            .map(|k| match k.1 {
                KwArg::Var(v) => Some(v),
                KwArg::Held(_) => None,
            })
            .collect();
        let kwargs = decl.has_kwargs.then(|| decl.param_names.len() - 1);
        (decl.varargs_param().map(|p| (p, positions)).into_iter())
            .chain(kwargs.zip(keywords))
            .collect()
    }

    /// The parameters among `defaults` (position, value) that the call may leave to their
    /// defaults: no position before a `*` unpacking binds them, and no keyword. An unpacking
    /// may bind one or not: it is kept, as a parameter the call may leave unbound.
    fn unbound_defaults<'d>(
        &self,
        call: &Call<'_>,
        decl: &FunctionDecl,
        offset: usize,
        defaults: &'d [(u8, Box<str>)],
    ) -> impl Iterator<Item = (u8, &'d str)> {
        let passed =
            offset + call.args.len() + call.per_item.and_then(|p| p.positions).unwrap_or(0);
        // A call whose arguments a decorator may replace may leave any parameter to its default.
        let known = if self.unknown { offset } else { usize::MAX };
        let exact = (call.star_from)
            .map_or(passed, |s| passed.min(offset + usize::from(s)))
            .min(known);
        let by_keyword: Vec<usize> = self.keywords.iter().filter_map(|k| k.2).collect();
        (defaults.iter())
            .filter(move |(p, _)| {
                let p = usize::from(*p);
                let by_position = decl.positional_param(p).is_some() && p < exact;
                !by_position && !by_keyword.contains(&p)
            })
            .map(|(p, value)| (*p, &**value))
    }

    /// The parameters of `decl` that take their literal defaults: no position or keyword binds
    /// them, and no unpacking may ([`Self::unpacks`]).
    fn defaults<'d>(
        &self,
        call: &Call<'_>,
        decl: &'d FunctionDecl,
        offset: usize,
    ) -> impl Iterator<Item = (usize, &'d heki_kb::ArgFact)> {
        let unpacks = self.unpacks;
        let passed =
            offset + call.args.len() + call.per_item.and_then(|p| p.positions).unwrap_or(0);
        let by_position = move |p: usize| decl.positional_param(p).is_some() && p < passed;
        let by_keyword: Vec<usize> = self.keywords.iter().filter_map(|k| k.2).collect();
        decl.defaults
            .iter()
            .filter(move |_| !unpacks)
            .map(|(p, c)| (usize::from(*p), c))
            .filter(move |(p, _)| !by_position(*p) && !by_keyword.contains(p))
    }
}

/// The parameters a call binds to a value without elements ([`crate::ConstArg::has_no_elements`]),
/// by what it knows of each bound argument: a literal default, or a constant the call passes.
fn params_without_elements(params: &[ArgOrigin]) -> u64 {
    (params.iter().enumerate().take(64))
        .filter(|(_, o)| {
            (o.binding.as_ref().and_then(ArgBinding::constant)).is_some_and(|c| c.has_no_elements())
        })
        .fold(0, |mask, (k, _)| mask | 1u64 << k)
}

/// What a builtin or a pool calling a callable once per item passes it
/// ([`Extractor::passed_items`]).
struct PassedItems {
    /// The API's loop over the items (`guards::per_item_bit`).
    bit: u64,
    passed: ItemArgs,
    /// How many positional arguments each call passes after the held ones, when the builtin
    /// fixes it: the parameters after them get their defaults.
    positions: Option<usize>,
    /// What is known of an item of each iterable.
    items: Vec<ArgBinding>,
}

impl PassedItems {
    /// The one position an itemgetter binds, without an iterable argument of its own.
    fn key(fact: Box<heki_kb::ArgFact>) -> Self {
        Self {
            bit: 0,
            passed: ItemArgs::OnePerIterable,
            positions: Some(1),
            items: vec![ArgBinding {
                fact: Some(fact),
                ..ArgBinding::default()
            }],
        }
    }

    /// Bind the items to the parameters below `positional` from `first` on (after the receiver
    /// and the arguments a partial object holds) that no keyword binds. The items and the objects bound before them
    /// are the same objects through the builtin's loop (`ArgBinding::stays_in_loops`), as the
    /// objects a `for` loop takes from its iterable are.
    fn bind(&self, params: &mut Vec<ArgOrigin>, first: usize, positional: usize) {
        for b in params.iter_mut().filter_map(|o| o.binding.as_mut()) {
            b.stays_in_loops |= self.bit;
        }
        let slots: Vec<(usize, &ArgBinding)> = match self.passed {
            ItemArgs::OnePerIterable => self
                .items
                .iter()
                .enumerate()
                .map(|(i, b)| (first + i, b))
                .collect(),
            ItemArgs::Elements => self
                .items
                .first()
                .map(|b| (first..positional).map(|slot| (slot, b)).collect())
                .unwrap_or_default(),
            ItemArgs::AfterAccumulator => self
                .items
                .first()
                .map(|b| (first + 1, b))
                .into_iter()
                .collect(),
        };
        // A parameter a keyword binds already takes no item (Python raises if one also comes
        // by position).
        let free = |slot: usize, params: &[ArgOrigin]| {
            slot < positional && params.get(slot).is_none_or(|o| o.binding.is_none())
        };
        let slots: Vec<(usize, &ArgBinding)> = slots
            .into_iter()
            .filter(|(slot, _)| free(*slot, params))
            .collect();
        for (slot, b) in slots {
            if params.len() <= slot {
                params.resize(slot + 1, ArgOrigin::default());
            }
            params[slot].binding = Some(ArgBinding {
                stays_in_loops: b.stays_in_loops | self.bit,
                ..b.clone()
            });
        }
    }
}

/// The methods that enter the context manager they are handed and exit it when their stack
/// closes.
const ENTERS_CONTEXT: &[&str] = &[
    "contextlib.ExitStack.enter_context",
    "contextlib.AsyncExitStack.enter_context",
];

/// The operands through which the instruction `kind` (calling `callee`) may enter a context
/// manager: all but the values it only hands on (copies, stored values, and the arguments of a
/// call other than `ExitStack.enter_context`). A value put in a container the function made
/// (`made_here`: a display, a comprehension's accumulator) stays one: a list of managers is made
/// to be entered.
fn entering_operands(
    kind: &InstKind,
    callee: Option<&Callee>,
    made_here: impl Fn(VarId) -> bool,
) -> Vec<VarId> {
    let enters_context = matches!(callee,
        Some(Callee::External(symbol)) if ENTERS_CONTEXT.contains(&symbol.as_str()));
    match kind {
        _ if enters_context => kind.operands(),
        InstKind::Copy { .. } | InstKind::StoreGlobal { .. } | InstKind::StoreDeref { .. } => {
            Vec::new()
        }
        InstKind::AttrStore { obj, .. } => vec![*obj],
        InstKind::SubscriptStore { obj, index, .. } if !made_here(*obj) => vec![*obj, *index],
        InstKind::Call { callee_var, .. } => callee_var.iter().copied().collect(),
        InstKind::MethodCall { recv, .. } if !made_here(*recv) => vec![*recv],
        _ => kind.operands(),
    }
}

/// Another site of the callees of the call site `site`, for a use of the object the call
/// returns (`SiteRole`): at `span` and loop depth `depth`, awaited, driven and entered as `flags`
/// says (the use is no call of the callees themselves).
fn role_site(
    site: &CallSite,
    role: SiteRole,
    span: Span,
    depth: u16,
    flags: Option<(bool, bool, bool)>,
) -> CallSite {
    let (is_awaited, drives, enters_result) = flags.unwrap_or((false, false, false));
    let runs_bodies_here = matches!(role, SiteRole::Iterate | SiteRole::Call);
    CallSite {
        caller: site.caller.clone(),
        target: site.target.clone(),
        is_awaited,
        span,
        loop_depth: depth,
        recv_is_self: site.recv_is_self,
        recv_is_super: site.recv_is_super,
        drives_coroutine_manually: drives,
        enters_result,
        constructs: None,
        role,
        returned: None,
        returned_flows: None,
        gives: None,
        flow: None,
        // The callees' facts run only where the object was made: under the guards of its call.
        // A lazy initialization of the caller around the call bounds them per call, not per
        // iteration of a loop around the other use.
        guards: site.guards.clone(),
        once_per: site.once_per,
        forced: site.forced.clone(),
        once_loops: 0,
        drops_last: false,
        kept: Vec::new(),
        // The call's own: `guards::rebase_drops` moves them to the position where the bodies
        // run when that is in this function.
        kept_drops: site.kept_drops.clone(),
        caught_in_loops: site.caught_in_loops,
        runner: site.runner,
        offloads_to: site.offloads_to,
        worker_unstarted: site.worker_unstarted,
        binds_recv: site.binds_recv,
        handed_callable: site.handed_callable,
        handed_by: site.handed_by.clone(),
        per_item: site.per_item.clone(),
        dispatch: site.dispatch.clone(),
        result_discarded: false,
        queues: site.queues.clone(),
        result_held: false,
        after: None,
        is_base: false,
        is_read: false,
        into_wrapper: false,
        state_tests: site.state_tests.clone(),
        locks: site.locks,
        held_locks: site.held_locks.clone(),
        shield: site.shield,
        // An iterated generator or an awaited coroutine runs, there, the bodies of the call's
        // targets: the call's targets are theirs.
        complete: runs_bodies_here && site.complete,
        unlocked: runs_bodies_here && site.unlocked,
        under_patch: site.under_patch,
        on_every_return: crate::OnEveryReturn {
            unreached: site.on_every_return.unreached,
            ..crate::OnEveryReturn::default()
        },
        made_by: Some(site.span),
        module_member: None,
        one_of: None,
        left_out: false,
        cleanup: site.cleanup,
        off_windows: false,
    }
}

/// Builtins that only inspect their arguments: calling one keeps none of them, and what it
/// returns holds none of them.
const INSPECTING_BUILTINS: &[&str] = &[
    "len",
    "isinstance",
    "issubclass",
    "id",
    "type",
    "hasattr",
    "vars",
    "callable",
    "repr",
    "str",
    "hash",
    "bool",
    "print",
    "format",
];

/// Builtins that read an attribute of their first argument: calling one keeps none of its
/// arguments, but what it returns may hold one (a bound method holds its object, and `getattr`
/// returns its default as it is).
const ATTRIBUTE_READING_BUILTINS: &[&str] = &["getattr", "object.__getattribute__"];

/// Whether calling the builtin `symbol` keeps none of its arguments ([`INSPECTING_BUILTINS`],
/// [`ATTRIBUTE_READING_BUILTINS`]); with `detached`, also whether what it returns holds none of
/// them.
fn inspecting_builtin(symbol: &str, detached: bool) -> bool {
    symbol.strip_prefix("builtins.").is_some_and(|n| {
        INSPECTING_BUILTINS.contains(&n) || !detached && ATTRIBUTE_READING_BUILTINS.contains(&n)
    })
}

/// Calls that only name what they are handed: typing forms, `super`, and the call form of an
/// `except` clause. (`typing.cast` hands its value back: [`ownership::handed_back`].)
const NAMING_CALLS: &[&str] = &[
    "builtins.super",
    "contextlib.suppress",
    "typing.NewType",
    "typing.TypeVar",
    "typing_extensions.NewType",
    "typing_extensions.TypeVar",
];

/// Whether calling `callee` hands none of its arguments on: a builtin that only inspects them
/// ([`inspecting_builtin`]), or a call of [`NAMING_CALLS`].
fn names_only(callee: &Callee) -> bool {
    let Callee::External(symbol) = callee else {
        return false;
    };
    names_only_symbol(symbol)
}

/// [`names_only`] of the library function `symbol`.
pub(crate) fn names_only_symbol(symbol: &str) -> bool {
    NAMING_CALLS.contains(&symbol) || inspecting_builtin(symbol, false)
}

/// The construction of a write (`rebinds`: it rebinds an attribute) of an object the answer
/// describes: a shallow copy's containers are the original's.
fn construction_of(answer: &NewArg, rebinds: bool) -> Construction {
    match answer {
        NewArg::New { kind, .. } if !rebinds && *kind == NewKind::Copy => Construction::No,
        NewArg::New { cond, .. } if cond.is_empty() => Construction::Yes,
        NewArg::New { cond, .. } => Construction::Pending {
            cond: cond.clone(),
            own: !rebinds,
        },
        NewArg::Param { param, cond } => Construction::Param {
            param: *param,
            own: !rebinds,
            cond: cond.clone(),
        },
        NewArg::Old => Construction::No,
    }
}

/// Give `dst` the alias shared by every aliased phi input (if they all agree).
/// A step of [`Extractor::element_paths`]: the object a value holds is below another value's
/// object, or is one of its items (under the constant key the index names; any item for
/// `None`), or one of the elements an iteration over it yields.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum ItemStep {
    Below,
    Items(Option<VarId>),
    Iterated,
}

/// The walks of [`Extractor::element_paths`] or [`Extractor::entry_params`], one per narrowing
/// scope ([`crate::infer::NarrowedVals::scope`]): their steps read the values of the block being
/// read (the classes of an attribute's object, the views of a receiver's methods), so an answer
/// holds only in the blocks where the checks give every value the same types.
struct ElementWalks<S>(Vec<Closure<(VarId, ItemStep), S>>);

impl<S: Join + Default> ElementWalks<S> {
    fn new(scopes: usize) -> Self {
        Self((0..scopes).map(|_| Closure::new()).collect())
    }

    /// The walk of the narrowing scope `scope`.
    fn of(&self, scope: usize) -> &Closure<(VarId, ItemStep), S> {
        &self.0[scope]
    }
}

/// What a function may rebind on some object: the attribute names it stores or deletes (also
/// through `setattr` / `delattr` and `__dict__`), `None` when it may set one it does not name;
/// and the constant keys it stores or deletes, `None` when it stores under a key it does not name
/// (`d[k] = v`, `d.update(...)`). An attribute or item of a shallow copy that the function may
/// rebind may hold a value of its own rather than the original's (`param_copy_alias`), and so
/// may an item of a parameter ([`Extractor::keeps_items`]).
struct Rebound<'f> {
    attrs: Option<FxHashSet<&'f str>>,
    keys: Option<FxHashSet<&'f str>>,
}

impl<'f> Rebound<'f> {
    /// The names `f` may rebind, `namespace` telling the namespaces its instructions load
    /// ([`resolver::namespace_load`]).
    fn of(f: &'f IrFunction, namespace: impl Fn(&InstKind) -> Option<(VarId, VarId)>) -> Self {
        let insts = || f.blocks.iter().flat_map(|b| &b.insts);
        let mut strings: FxHashMap<VarId, &'f str> = FxHashMap::default();
        let mut dicts: FxHashSet<VarId> = FxHashSet::default();
        for inst in insts() {
            if let InstKind::Const {
                dst,
                literal: ConstLiteral::Str(text),
            } = &inst.kind
            {
                strings.insert(*dst, text.as_str());
            } else if let Some((dst, _)) = namespace(&inst.kind) {
                dicts.insert(dst);
            }
        }
        let mut attrs = Some(FxHashSet::default());
        let mut keys = Some(FxHashSet::default());
        let add = |set: &mut Option<FxHashSet<&'f str>>, name: Option<&'f str>| match (name, set) {
            (Some(n), Some(named)) => {
                named.insert(n);
            }
            (_, set) => *set = None,
        };
        for inst in insts() {
            match &inst.kind {
                InstKind::AttrStore { attr, .. } | InstKind::AttrDelete { attr, .. } => {
                    add(&mut attrs, Some(attr.as_str()));
                }
                InstKind::SubscriptStore { obj, key_const, .. }
                | InstKind::SubscriptDelete { obj, key_const, .. } => {
                    let key = key_const.as_deref();
                    if dicts.contains(obj) {
                        add(&mut attrs, key);
                    }
                    add(&mut keys, key);
                }
                InstKind::Call { callee, args, .. }
                    if matches!(
                        callee.as_str(),
                        "setattr" | "delattr" | "object.__setattr__" | "object.__delattr__"
                    ) =>
                {
                    add(
                        &mut attrs,
                        args.get(1).and_then(|a| strings.get(a)).copied(),
                    );
                }
                InstKind::MethodCall { recv, method, .. }
                    if matches!(method.as_str(), "update" | "setdefault" | "__setitem__") =>
                {
                    if dicts.contains(recv) {
                        attrs = None;
                    }
                    keys = None;
                }
                InstKind::BinOp {
                    lhs,
                    op: BinOpKind::BitOr,
                    in_place: true,
                    ..
                } if dicts.contains(lhs) => attrs = None,
                _ => {}
            }
        }
        Self { attrs, keys }
    }

    /// Whether the function leaves attribute `attr` of every object it holds as it was.
    fn keeps_attr(&self, attr: &str) -> bool {
        self.attrs.as_ref().is_some_and(|a| !a.contains(attr))
    }

    /// Whether the function leaves the item under `key` of every object it holds as it was.
    fn keeps_key(&self, key: &str) -> bool {
        self.keys.as_ref().is_some_and(|k| !k.contains(key))
    }
}

fn merge_phi<T: Clone + PartialEq>(
    map: &mut FxHashMap<VarId, T>,
    dst: VarId,
    inputs: &[VarId],
    conv: impl Fn(&T) -> T,
) {
    if map.contains_key(&dst) {
        return;
    }
    let mut found: Option<T> = None;
    for v in inputs {
        match (map.get(v), &found) {
            (Some(a), None) => found = Some(conv(a)),
            (Some(a), Some(f)) if conv(a) != *f => return,
            (None, _) => return,
            _ => {}
        }
    }
    if let Some(a) = found {
        map.insert(dst, a);
    }
}

/// [`merge_phi`] for `obj.<attr>` aliases: the inputs must name one class attribute; the
/// objects' parameters and origins (`Reach`) are united (the merged object may be any of them). Inputs are inserted
/// with their final parameters (`may_params` is complete before the alias pass), so the first
/// insertion is final too.
fn merge_obj_attr_phi(map: &mut FxHashMap<VarId, ObjAttr>, dst: VarId, inputs: &[VarId]) {
    if map.contains_key(&dst) {
        return;
    }
    if let Some(a) = joined_obj_attr(inputs.iter().map(|v| map.get(v))) {
        map.insert(dst, a);
    }
}

/// The `obj.<attr>` alias of a value that is one of `inputs` ([`merge_obj_attr_phi`]): `None`
/// when one has none, or when they name different class attributes.
fn joined_obj_attr<'m>(inputs: impl IntoIterator<Item = Option<&'m ObjAttr>>) -> Option<ObjAttr> {
    let mut found: Option<ObjAttr> = None;
    for a in inputs {
        let a = a?;
        match &mut found {
            None => {
                found = Some(ObjAttr {
                    direct: false,
                    ..a.clone()
                });
            }
            Some(f) => {
                if f.classes != a.classes || f.attr != a.attr {
                    return None;
                }
                f.obj_params |= a.obj_params;
                f.fresh &= a.fresh;
                f.reach = f.reach.join(a.reach);
                if f.holder != a.holder {
                    f.holder = None;
                }
            }
        }
    }
    found
}

/// The object every input is the namespace of (`obj.__dict__`), when all are one of the same
/// classes; `None` when one is no namespace.
fn joined_owner<'m>(inputs: impl IntoIterator<Item = Option<&'m Owner>>) -> Option<Owner> {
    let mut found: Option<Owner> = None;
    for o in inputs {
        let o = o?;
        match &mut found {
            None => found = Some(o.clone()),
            Some(f) => {
                if f.typed_classes != o.typed_classes
                    || f.unknown_class != o.unknown_class
                    || f.any_module != o.any_module
                {
                    return None;
                }
                f.reach = f.reach.join(o.reach);
                // One input of declared classes states them for the joined object.
                f.guessed &= o.guessed;
            }
        }
    }
    found
}

/// The entry alias of a value that is one of `inputs`: `None` when one has none, or when they
/// name entries of different class attributes (of differing keys: an entry heki cannot name);
/// the objects' parameters are united, as in [`merge_obj_attr_phi`].
fn joined_item<'m>(inputs: impl IntoIterator<Item = Option<&'m ItemOf>>) -> Option<ItemOf> {
    let mut found: Option<ItemOf> = None;
    for a in inputs {
        let a = a?;
        match &mut found {
            None => found = Some(a.clone()),
            Some(f) => {
                if f.classes != a.classes || f.attr != a.attr {
                    return None;
                }
                if f.key != a.key {
                    f.key = (None, EntryKey::Unknown);
                }
                f.obj_params |= a.obj_params;
                f.fresh &= a.fresh;
                f.reach = f.reach.join(a.reach);
                if f.holder != a.holder {
                    f.holder = None;
                }
                f.items = joined_obj_attr([f.items.as_deref(), a.items.as_deref()]).map(Box::new);
            }
        }
    }
    found
}

/// The shared state a value may be reached from ([`Extractor::reached_state`]), kept to one
/// name so that the fact of each value is one step to join.
#[derive(Debug, Clone, PartialEq, Default)]
enum Reached {
    /// No module global and no closure cell.
    #[default]
    None,
    /// This one state.
    One(SharedState),
    /// More than one state, a module global among them or not.
    Many { global: bool },
}

impl Reached {
    /// Whether a module global is among the states.
    fn global(&self) -> bool {
        match self {
            Reached::None => false,
            Reached::One(state) => matches!(state, SharedState::Global(_)),
            Reached::Many { global } => *global,
        }
    }

    /// The states a change of an object reached this way changes: the one state, or for more
    /// than one a module global whose name is not known (an empty name), as in
    /// [`Extractor::shared_states`].
    fn states(&self) -> impl Iterator<Item = SharedState> + '_ {
        let state = match self {
            Reached::None => None,
            Reached::One(state) => Some(state.clone()),
            Reached::Many { .. } => Some(SharedState::Global(String::new())),
        };
        state.into_iter()
    }
}

impl Join for Reached {
    fn join(&mut self, other: &Self) -> bool {
        let joined = match (&*self, other) {
            (_, Reached::None) => return false,
            (Reached::None, _) => other.clone(),
            (Reached::One(a), Reached::One(b)) if a == b => return false,
            _ => Reached::Many {
                global: self.global() || other.global(),
            },
        };
        let grew = joined != *self;
        *self = joined;
        grew
    }
}

/// A node of the walk of [`Extractor::add_object_changes`]: a recorded change of an object, by
/// its index, or a value it is reached from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum ChangeNode {
    Change(usize),
    Value(VarId),
}

/// Where an object that outlives the call is held ([`Extractor::global_roots`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Root<'a> {
    /// A module global, by name.
    Global(&'a str),
    /// The closure cell of an enclosing function's variable, by name.
    Cell(&'a str),
}

/// What a function establishes of the class of a value ([`Extractor::built`]), from the most
/// to the least.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Built {
    /// A builtin value of its exact class, never a subclass's, whose items (if any) are such
    /// values too and never change: a constant, a string, a number, a `bool`, a tuple of them.
    Atomic,
    /// A builtin value of its exact class whose items heki does not establish: a list, set, or
    /// dict display, a new container a builtin returns.
    Exact,
    /// A value whose class heki does not establish.
    Unknown,
}

impl Built {
    /// The fact [`Extractor::established_values`] keeps (no fact for `Atomic`, the least).
    fn fact(self) -> Option<(bool, bool)> {
        match self {
            Self::Atomic => None,
            Self::Exact => Some((false, true)),
            Self::Unknown => Some((true, true)),
        }
    }

    fn of_fact(fact: Option<&(bool, bool)>) -> Self {
        match fact {
            None | Some((false, false)) => Self::Atomic,
            Some((false, true)) => Self::Exact,
            Some((true, _)) => Self::Unknown,
        }
    }
}

/// How an instruction's result gets its [`Built`] from the least established of its operands.
#[derive(Debug, Clone, Copy)]
enum BuiltRule {
    /// Whatever its operands are.
    Is(Built),
    /// As its operands: a copy, a phi, a builtin operator (whose result is of a builtin class
    /// when both operands are builtin values of their exact classes).
    Joined,
    /// A tuple display: of its exact class, holding its elements.
    Tuple,
    /// A string or a `bool` when the operands are builtin values of their exact classes.
    OfExact,
    /// A builtin value whose items are established when the operands' are.
    OfAtomic,
}

impl BuiltRule {
    fn apply(self, least: Built) -> Built {
        match self {
            Self::Is(built) => built,
            Self::Joined => least,
            Self::Tuple => least.min(Built::Exact),
            Self::OfExact if least <= Built::Exact => Built::Atomic,
            Self::OfAtomic if least == Built::Atomic => Built::Atomic,
            Self::OfExact | Self::OfAtomic => Built::Unknown,
        }
    }
}

/// The attributes whose store or deletion replaces an object's whole namespace or its class.
pub(crate) const NAMESPACE_ATTRS: &[&str] = &["__dict__", "__class__"];

/// A store into a container that may be one a constructor made ([`Escape::Added`]).
enum AddedBy {
    /// A call of the library method `symbol` storing what it is handed in its receiver.
    Call {
        symbol: String,
        recv: VarId,
        args: Vec<VarId>,
        kwargs: Vec<(Option<String>, VarId)>,
        star: bool,
    },
    /// An item store, `obj[key] = value`.
    Item { obj: VarId, value: VarId },
}

/// The kind of the builtin container whose method `symbol` stores what it is handed in it
/// (`ownership::STORING_METHODS`: `list.append`, `set.add`, `dict.setdefault`, ...).
fn stored_into_container(symbol: &str) -> Option<ContainerKind> {
    let (class, method) = symbol.rsplit_once('.')?;
    ownership::STORING_METHODS
        .contains(&method)
        .then(|| ContainerKind::of_class(class))
        .flatten()
}

/// The operands of a call or method call instruction ([`call_operands`]).
struct CallOperands<'i> {
    /// A method call's receiver and method.
    method: Option<(VarId, &'i str)>,
    /// What a plain call calls (`None` also for a comprehension's own scope).
    callee_var: Option<VarId>,
    args: &'i [VarId],
    kwargs: &'i [(Option<String>, VarId)],
    /// Some arguments are unpacked (`*args`, `**kwargs`).
    star: bool,
}

fn call_operands(kind: &InstKind) -> Option<CallOperands<'_>> {
    match kind {
        InstKind::Call {
            callee_var,
            args,
            kwargs,
            star_from,
            ..
        } => Some(CallOperands {
            method: None,
            callee_var: *callee_var,
            args,
            kwargs,
            star: star_from.is_some(),
        }),
        InstKind::MethodCall {
            recv,
            method,
            args,
            kwargs,
            star_from,
            ..
        } => Some(CallOperands {
            method: Some((*recv, method)),
            callee_var: None,
            args,
            kwargs,
            star: star_from.is_some(),
        }),
        _ => None,
    }
}

/// The step by which an instruction's result is reached from an operand's object (`dst`, `src`):
/// a copy, an attribute or item of it, an iterator over it or an item it yields, an element its
/// accessor returns (`get`, `pop`, `setdefault`, ...).
fn reached_through(kind: &InstKind) -> Option<(VarId, VarId)> {
    match kind {
        InstKind::Copy { dst, src }
        | InstKind::AttrLoad { dst, obj: src, .. }
        | InstKind::SubscriptLoad { dst, obj: src, .. }
        | InstKind::MakeIter {
            dst, iterable: src, ..
        }
        | InstKind::IterNext { dst, iter: src, .. } => Some((*dst, *src)),
        InstKind::MethodCall {
            dst, recv, method, ..
        } if readonly::ELEMENT_ACCESSORS.contains(&method.as_str())
            || matches!(method.as_str(), "pop" | "popitem" | "setdefault") =>
        {
            Some((*dst, *recv))
        }
        _ => None,
    }
}

/// `map[var] = map[var] ∪ r`; whether it grew.
fn join_reach(map: &mut FxHashMap<VarId, Reach>, var: VarId, r: Reach) -> bool {
    if !r.any() {
        return false;
    }
    let slot = map.entry(var).or_default();
    let joined = slot.join(r);
    let grown = joined != *slot;
    *slot = joined;
    grown
}

/// The values [`Extractor::timeout_value`] follows, at most: realistic timeouts are computed from
/// a handful.
const MAX_TIMEOUT_VALUES: usize = 64;

/// What a constant given as a timeout is: none (`None`), or a constant.
fn timeout_of_fact(fact: &heki_kb::ArgFact) -> Option<waits::TimeoutFrom> {
    if fact.literal.is_some() {
        Some(waits::TimeoutFrom::Constant)
    } else if fact.class.as_deref() == Some("builtins.NoneType") {
        Some(waits::TimeoutFrom::Absent)
    } else {
        None
    }
}

/// The text of the number or the `None` the constant `fact` is, as Python writes it; a string
/// or a boolean, which no timeout is, has none.
fn fact_text(fact: &heki_kb::ArgFact) -> Option<String> {
    if let Some(heki_kb::LiteralValue::Int(i)) = fact.literal {
        return Some(i.to_string());
    }
    if let Some(heki_kb::LiteralValue::Float(f)) = fact.literal {
        return Some(format!("{f:?}"));
    }
    (fact.class.as_deref() == Some("builtins.NoneType")).then(|| "None".to_owned())
}

/// `map[var] |= bits`; whether it grew.
fn or_bits(map: &mut FxHashMap<VarId, u64>, var: VarId, bits: u64) -> bool {
    if bits == 0 {
        return false;
    }
    let slot = map.entry(var).or_default();
    let grown = *slot | bits != *slot;
    *slot |= bits;
    grown
}

impl BlindCall {
    /// The project method a parameter calls without arguments, once the caller supplies
    /// its class. Every implementation must bind the receiver and run as defined.
    /// The call remains local to this route through the helper.
    pub fn parameter_method(
        &self,
        project: &ProjectDecls,
        kb: &EffectiveEcosystemKb,
        caller: &FuncKey,
        (class, exact): (&str, bool),
    ) -> Option<CallSite> {
        let (
            Some(object),
            Blind::Unresolved {
                name: Some(method), ..
            },
        ) = (self.member_receiver.as_deref(), &self.blind)
        else {
            return None;
        };
        if !project.method_read_runs_no_code(class, method) {
            return None;
        }
        let asker = resolver::Asker::of(project.module(&caller.module)?.test_module);
        let excluded = crate::types::Excluded::NONE;
        let (callee, complete) = if exact {
            let callee = project.class_targets(class, method, kb);
            let complete = project.exact_targets_complete(class, method, &callee, kb, asker);
            (callee, complete)
        } else {
            let callee = project.method_targets(class, method, false, excluded, kb, asker);
            let complete = project.instance_targets_complete(
                (class, resolver::LookupOn::Instance),
                method,
                excluded,
                &callee,
                kb,
                asker,
            );
            (callee, complete)
        };
        // A value a module stores under the name through a receiver of no project class may be
        // what the lookup finds first.
        let objects = || match exact {
            true => vec![class.to_owned()],
            false => project.object_classes(class),
        };
        let complete = complete && !project.callable_stored_on(method, objects, asker);
        let (targets, binds) = callee.into_project()?;
        let mut callees = Vec::new();
        for callee in targets {
            let decl = project.function_decl(&callee)?;
            let bound = binds && !decl.is_staticmethod;
            if !complete
                || !decl.is_method
                || !decl.called_as_defined
                || decl.definitions_differ
                || decl.offloaded_by.is_some()
                || decl.named_params.saturating_sub(decl.positional_params) > 8
                || Bindings::default().raises(decl, usize::from(bound))
            {
                return None;
            }
            let mut params = Vec::new();
            if bound && !decl.is_classmethod && decl.positional_param(0).is_some() {
                let param = u8::try_from(self.receiver_params.trailing_zeros()).ok()?;
                params.push(ArgOrigin {
                    param: Some((param, None)),
                    may_params: self.receiver_params,
                    new_object: object.clone(),
                    ..ArgOrigin::default()
                });
            }
            callees.push(BoundCallee { callee, params });
        }
        Some(CallSite {
            is_awaited: self.is_awaited,
            binds_recv: binds,
            complete,
            ..CallSite::project(caller.clone(), self.span, self.loop_depth, callees, None)
        })
    }
}

impl CallSite {
    /// The site of a project call before the context in which it runs is known.
    pub(crate) fn project(
        caller: FuncKey,
        span: Span,
        loop_depth: u16,
        callees: Vec<BoundCallee>,
        constructs: Option<String>,
    ) -> Self {
        CallSite {
            caller,
            target: CallTarget::Project(callees),
            is_awaited: false,
            span,
            loop_depth,
            recv_is_self: false,
            recv_is_super: false,
            drives_coroutine_manually: false,
            enters_result: false,
            constructs,
            role: SiteRole::Call,
            returned: None,
            returned_flows: None,
            gives: None,
            flow: None,
            guards: Vec::new(),
            once_per: None,
            forced: crate::MayGiven::default(),
            once_loops: 0,
            drops_last: false,
            kept: Vec::new(),
            kept_drops: Vec::new(),
            caught_in_loops: 0,
            runner: Runner::Caller,
            offloads_to: OffloadsTo::Thread,
            worker_unstarted: false,
            binds_recv: false,
            handed_callable: None,
            handed_by: None,
            per_item: None,
            dispatch: None,
            result_discarded: false,
            result_held: false,
            after: None,
            is_base: false,
            is_read: false,
            into_wrapper: false,
            queues: None,
            state_tests: None,
            locks: crate::LockHeld::None,
            held_locks: None,
            shield: crate::ShieldAt::Unshielded,
            // Handing a function on does not run it: no must-fact goes through the reference.
            complete: false,
            unlocked: false,
            under_patch: false,
            on_every_return: OnEveryReturn::default(),
            made_by: None,
            module_member: None,
            one_of: None,
            left_out: false,
            cleanup: false,
            off_windows: false,
        }
    }
}

/// What hands a callable to the callees of a call ([`Extractor::handed_callable`]).
#[derive(Clone, Copy)]
enum Handing<'s> {
    /// A library API (its symbol) that runs one of the call's arguments.
    Api(&'s str),
    /// A project callee calling the parameter the call binds to `value` (and awaiting it).
    Param { value: VarId, awaited: bool },
    /// A project callee calling the member `name` of the parameter the call binds to `value`, a
    /// module (and awaiting it).
    Member {
        value: VarId,
        name: &'s str,
        awaited: bool,
    },
}

/// What one callee of a project call calls of the argument `value` it binds to parameter
/// `slot` ([`Extractor::handed_callable`]): itself (awaited or not), and members of it.
struct HandedRun<'d> {
    /// The callee's index among the call's project callees.
    callee: usize,
    slot: u8,
    value: VarId,
    called: Option<bool>,
    members: Vec<(&'d str, bool)>,
    /// The element of a tuple display the argument is at each item position the callee calls
    /// ([`SparseDecls::called_items`]), with whether it is awaited.
    items: Vec<(Option<VarId>, bool)>,
}
