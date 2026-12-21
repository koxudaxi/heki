//! The eight Family 3 (`OPT`) rules: IR patterns, Proof Obligations, Profitability, and minimal
//! byte-span [`TextEdit`]s.
//!
//! A candidate is produced for every pattern occurrence; [`OptCandidate::is_reportable`]
//! decides whether it becomes a diagnostic (not `Disproved`, profitable, and the container's
//! exact type established — without that there is no evidence of a quadratic cost).
//! Edits are offered for `Safe` candidates only ([`OptCandidate::fix`]).

use crate::edits::{
    ends_statement, header_colon_follows, indentation, is_identifier, is_plain_assign, line_start,
    slice, squash, starts_statement, strip_token, trim_element,
};
use crate::interpreter::{Analysis, BuiltinScope, FnCtx, UseSite};
use crate::liveness::Liveness;
use crate::obligations::{Checker, ObligationKind, ProofObligation, SafetyVerdict};
use crate::{ElemKinds, FrameState, KindMask, ObligationStatus, ProfitabilityTier, SafetyTier};
use heki_ast::text::{OneFile, Piece, Text};
use heki_ast::{LineIndex, Place, Span, text};
use heki_ir::walk::{Answer, Budget, Closure, Def, FnShape, JoinMap, KeySet, Memo, Min};
use heki_ir::{
    BinOpKind, BlockId, BuiltinKind, CompareOpKind, DictEntry, FnIndex, FunctionId, Inst, InstKind,
    IrFunction, LoopBound, ModuleBindings, ModuleIr, NaturalLoop, PatternTest, Terminator, VarId,
};
use heki_kb::{EffectiveSoundnessKb, SoundnessParamEffect};
use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};
use std::cell::{OnceCell, RefCell};
use std::cmp::Reverse;
use std::path::Path;
use std::rc::Rc;

use BuiltinKind::{Bytes, Dict, List, Set, Str, Tuple};
use ObligationKind as K;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum OptRule {
    Opt101,
    Opt102,
    Opt103,
    Opt110,
    Opt111,
    Opt120,
    Opt121,
    Opt130,
}

impl OptRule {
    pub const ALL: [Self; 8] = [
        Self::Opt101,
        Self::Opt102,
        Self::Opt103,
        Self::Opt110,
        Self::Opt111,
        Self::Opt120,
        Self::Opt121,
        Self::Opt130,
    ];

    pub fn code(self) -> &'static str {
        match self {
            Self::Opt101 => "OPT101",
            Self::Opt102 => "OPT102",
            Self::Opt103 => "OPT103",
            Self::Opt110 => "OPT110",
            Self::Opt111 => "OPT111",
            Self::Opt120 => "OPT120",
            Self::Opt121 => "OPT121",
            Self::Opt130 => "OPT130",
        }
    }

    /// `Unconditional` only for `OPT101` / `OPT102`.
    pub fn profitability(self) -> ProfitabilityTier {
        match self {
            Self::Opt101 | Self::Opt102 => ProfitabilityTier::Unconditional,
            _ => ProfitabilityTier::SizeDependent,
        }
    }
}

/// Minimal byte-span replacement in the analyzed source.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TextEdit {
    pub span: Span,
    pub replacement: Text,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OptCandidate {
    pub rule: OptRule,
    /// Module-relative qualname of the function.
    pub function: String,
    /// The rewritten statement or expression.
    pub span: Span,
    /// The accumulator / container (baseline key target).
    pub target: String,
    /// What the pattern costs, in one sentence.
    pub message: String,
    /// The rewrite that removes the cost, in words.
    pub help: String,
    pub verdict: SafetyVerdict,
    pub profitability: ProfitabilityTier,
    /// Why the rewrite would not pay off here (small constant input, bounded loop).
    pub not_profitable: Option<String>,
    /// What proves the quadratic / linear cost (`None`: nothing does, e.g. `x in param`).
    pub cost_evidence: Option<String>,
    /// The loop a size-dependent rewrite pays off over, as its function and its index into that
    /// function's loops; `None` for the others.
    pub trip_loop: Option<(FunctionId, usize)>,
    /// How the code fixes or caps the trip count of that loop, when it may (`FnIndex::fixed_trips`).
    pub fixed_trips: Option<heki_ir::Trips>,
    pub edits: Vec<TextEdit>,
    /// The list a `set` would be built from, when the proof cannot tell whether its elements
    /// hash (`ZeroTripExceptionSafe` not established): the Advisory lane may know their types.
    pub unhashed_elements: Option<(FunctionId, VarId)>,
}

impl OptCandidate {
    pub fn is_safe(&self) -> bool {
        self.verdict.tier == SafetyTier::Safe
    }

    /// Reported as a diagnostic: not `Disproved`, profitable, and with proven cost (an exact
    /// builtin container), whatever the remaining blockers.
    pub fn is_reportable(&self) -> bool {
        self.verdict.tier != SafetyTier::Disproved
            && self.not_profitable.is_none()
            && self.cost_evidence.is_some()
    }

    /// The edits, when the rewrite is proven safe.
    pub fn fix(&self) -> Option<&[TextEdit]> {
        (self.is_safe() && !self.edits.is_empty()).then_some(self.edits.as_slice())
    }

    /// Renders the places its texts name from `sources`.
    pub fn render(&mut self, sources: &dyn heki_ast::text::Sources) {
        for o in &mut self.verdict.obligations {
            match &mut o.status {
                ObligationStatus::Established { evidence: text }
                | ObligationStatus::Blocked { blocker: text }
                | ObligationStatus::Disproved {
                    counterexample: text,
                } => text.render(sources),
            }
        }
        for e in &mut self.edits {
            e.replacement.render(sources);
        }
    }
}

/// Per-run options.
#[derive(Debug, Clone, Default)]
pub struct AnalysisOptions {
    /// Some module of the project rebinds attributes of `builtins` (see
    /// [`module_patches_builtins`]): no builtin name can be trusted (Assumption A1(b)).
    pub project_patches_builtins: bool,
    /// Obligations recorded as established. ONLY for obligation-stripping tests, which show
    /// that each obligation is what rejects its counterexample.
    #[doc(hidden)]
    pub disabled_obligations: Vec<ObligationKind>,
}

/// The module imports `builtins` or touches `__builtins__` (it may patch builtin names).
pub fn module_patches_builtins(ir: &ModuleIr) -> bool {
    ir.functions.iter().any(|f| {
        f.blocks
            .iter()
            .flat_map(|b| &b.insts)
            .any(|i| match &i.kind {
                InstKind::Import { module, name, .. } => {
                    module.as_deref() == Some("builtins")
                        || (module.is_none() && name == "builtins")
                }
                InstKind::LoadGlobal { name, .. } | InstKind::StoreGlobal { name, .. } => {
                    name == "__builtins__"
                }
                _ => false,
            })
    })
}

/// Module-level facts for edits.
struct ModuleCtx<'a> {
    path: &'a Path,
    source: &'a str,
    builtins: BuiltinScope,
    used_names: FxHashSet<String>,
    /// Per function (by its span): the names it binds itself (parameters, assignments,
    /// imports, handler names, free variables), i.e. every name but the module globals it reads.
    local_names: Vec<(Span, FxHashSet<&'a str>)>,
    /// How to spell `collections.deque` (`None`: no safe way to import it).
    deque: Option<DequeRef>,
    ir: &'a ModuleIr,
}

#[derive(Debug, Clone)]
struct DequeRef {
    spelling: String,
    /// The edit adding `from collections import deque as <spelling>` first, when the module
    /// binds `deque` in no way the rewrite can reuse (`crate::imports::deque_import`).
    import: Option<(Span, String)>,
}

/// The name the added `deque` import binds. A leading underscore keeps it out of what
/// `from module import *` binds in an importer of a module without `__all__`.
const DEQUE_ALIAS: &str = "_deque";

impl<'a> ModuleCtx<'a> {
    fn new(ir: &'a ModuleIr, (path, source): (&'a Path, &'a str), opts: &AnalysisOptions) -> Self {
        let builtins = BuiltinScope::for_module(ir, opts.project_patches_builtins);
        let mut used_names = FxHashSet::default();
        for f in &ir.functions {
            used_names.extend(f.var_names.iter().flatten().cloned());
            for inst in f.blocks.iter().flat_map(|b| &b.insts) {
                match &inst.kind {
                    InstKind::LoadGlobal { name, .. }
                    | InstKind::LoadDeref { name, .. }
                    | InstKind::LoadName { name, .. }
                    | InstKind::StoreDeref { name, .. } => {
                        used_names.insert(name.clone());
                    }
                    InstKind::StoreGlobal { name, .. } => {
                        used_names.insert(name.clone());
                    }
                    InstKind::Call { callee, .. } => {
                        used_names.insert(callee.split('.').next().unwrap_or(callee).to_owned());
                    }
                    _ => {}
                }
            }
        }
        // A PEP 695 type parameter binds its name in the scope of what it parameterizes, which no
        // instruction stores (`def drain[_deque](n)`): a new name must not take it.
        used_names.extend(ir.type_param_names.iter().cloned());
        let module_fn = ir.function(ir.module_fn);
        let mut deque = None;
        // An import the rewrite reuses is one the module binds once, on every path through its
        // body, that nothing deletes or a star import may rebind (the module bindings the path
        // facts trust).
        let bindings = ModuleBindings::of(ir);
        let imports = module_fn.blocks.iter().flat_map(|b| &b.insts);
        for inst in imports {
            let InstKind::Import {
                dst,
                module,
                name,
                relative,
                ..
            } = &inst.kind
            else {
                continue;
            };
            let bound = module_fn.var_name(*dst).unwrap_or_default();
            // `from .collections import deque` names another module.
            let single = bindings.bound_once(bound) && !relative;
            if module.as_deref() == Some("collections") && name == "deque" && single {
                deque = Some(DequeRef {
                    spelling: bound.to_owned(),
                    import: None,
                });
            } else if module.is_none()
                // `import collections.abc` binds `collections` too.
                && (name == "collections" || name.starts_with("collections."))
                && bound == "collections"
                && single
                && deque.is_none()
            {
                deque = Some(DequeRef {
                    spelling: "collections.deque".into(),
                    import: None,
                });
            }
        }
        // `dir()` in the module body lists the module's names (`__all__ = [n for n in dir()
        // ...]`): a new import would be among them.
        let lists_names = module_fn.blocks.iter().flat_map(|b| &b.insts).any(|i| {
            matches!(&i.kind, InstKind::Call { callee, callee_var: Some(_), args, kwargs, .. }
                if callee == "dir" && args.is_empty() && kwargs.is_empty() && builtins.resolves("dir"))
        });
        if deque.is_none() && !lists_names {
            let alias = unused_name(DEQUE_ALIAS, &used_names, &FxHashSet::default());
            deque = Some(DequeRef {
                import: Some(crate::imports::deque_import(source, module_fn, &alias)),
                spelling: alias,
            });
        }
        let local_names = ir
            .functions
            .iter()
            .filter(|f| !f.is_module_body && !f.is_class_body)
            .map(|f| {
                let global_reads: FxHashSet<VarId> = f
                    .blocks
                    .iter()
                    .flat_map(|b| &b.insts)
                    .filter(|i| matches!(i.kind, InstKind::LoadGlobal { .. }))
                    .filter_map(|i| i.kind.dst())
                    .collect();
                let names = f
                    .var_names
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| !global_reads.contains(&VarId(*i as u32)))
                    .filter_map(|(_, n)| n.as_deref())
                    .collect();
                (f.span, names)
            })
            .collect();
        // An import heki sees may be rebound behind the IR (star import, `exec`, `globals()`),
        // and so may a new one: no spelling of `deque` is trusted then.
        let deque = deque.filter(|_| !builtins.dynamic_globals());

        Self {
            path,
            source,
            builtins,
            used_names,
            local_names,
            deque,
            ir,
        }
    }

    /// The kind every `self.<attr> = ...` of the methods of `class` in this module stores,
    /// when they all store the same `str` / `bytes` / `tuple` literal kind.
    fn self_attr_kind(&self, class: &str, attr: &str) -> Option<BuiltinKind> {
        same_kind(
            self.ir
                .functions
                .iter()
                .filter(|f| f.owner_class_qualname.as_deref() == Some(class))
                .filter_map(|f| Some((f, f.params.first()?.var)))
                .flat_map(|(f, this)| {
                    attribute_stores(f, this)
                        .filter(|(a, _)| *a == attr)
                        .map(|(_, k)| k)
                }),
        )
    }

    /// `f` or a function enclosing it binds `name`, so a reference to `name` added inside `f`
    /// would not reach the module global or the builtin. Enclosing functions are the ones whose
    /// span contains `f`'s (class bodies in between are not scopes `f` sees, and qualnames do
    /// not always name the functions around a class).
    fn binds_locally(&self, f: &IrFunction, name: &str) -> bool {
        self.local_names.iter().any(|(span, names)| {
            let encloses = span.start <= f.span.start && f.span.end <= span.end;
            // A bare annotation (`set: object`) makes the name local without a value the IR
            // records.
            encloses
                && (names.contains(name)
                    || self
                        .text(*span)
                        .is_some_and(|t| annotated_declarations(t, name).next().is_some()))
        })
    }

    fn text(&self, span: Span) -> Option<&'a str> {
        slice(self.source, span.start, span.end)
    }

    /// `part` as a text copies it: the excerpt of its place when it is a slice of the module's
    /// source, which renders as the run reads the source, else the text itself (a name the IR
    /// holds).
    fn copied(&self, part: &str) -> Piece {
        let start = (part.as_ptr() as usize).wrapping_sub(self.source.as_ptr() as usize);
        if start
            .checked_add(part.len())
            .is_some_and(|end| end <= self.source.len())
        {
            Piece::Excerpt(Place::new(
                self.path,
                Span {
                    start: start as u32,
                    end: (start + part.len()) as u32,
                },
            ))
        } else {
            Piece::Lit(part.to_owned())
        }
    }

    /// A name not used anywhere in the module nor `taken` by another edit of the function.
    fn fresh_name(&self, base: &str, taken: &FxHashSet<String>) -> String {
        let base = if is_identifier(base) { base } else { "hoisted" };
        unused_name(base, &self.used_names, taken)
    }
}

/// `base`, or `base_1`, `base_2`, ... for the first one in neither `used` nor `taken`.
fn unused_name(base: &str, used: &FxHashSet<String>, taken: &FxHashSet<String>) -> String {
    let free = |n: &str| !used.contains(n) && !taken.contains(n);
    if free(base) {
        return base.to_owned();
    }
    (1u64..)
        .map(|i| format!("{base}_{i}"))
        .find(|n| free(n))
        .expect("a module uses finitely many names")
}

/// The abstract state holds a fact of each variable at each block, so its size is their
/// product. A function whose product passes a multiple of its source size (at least a floor,
/// at most a bound) is not analyzed and gets no candidate: real code rarely passes it, and
/// none that has a candidate in the corpora.
const STATE_CELLS_PER_SOURCE_BYTE: usize = 8;
const MIN_STATE_CELLS: usize = 4096;
const MAX_STATE_CELLS: usize = 250_000;

fn state_fits(f: &IrFunction) -> bool {
    let source_bytes = f.span.end.saturating_sub(f.span.start) as usize;
    let budget =
        (source_bytes * STATE_CELLS_PER_SOURCE_BYTE).clamp(MIN_STATE_CELLS, MAX_STATE_CELLS);
    f.blocks.len() * f.var_names.len() <= budget
}

/// Analyze every function of a module for `OPT` candidates (module and class bodies are
/// skipped: their namespaces are observable from outside the frame).
pub fn analyze_module(
    ir: &ModuleIr,
    (path, source): (&Path, &str),
    kb: &EffectiveSoundnessKb,
    opts: &AnalysisOptions,
) -> Vec<OptCandidate> {
    let m = ModuleCtx::new(ir, (path, source), opts);
    let mut out = Vec::new();
    for f in &ir.functions {
        if f.is_module_body || f.is_class_body || !state_fits(f) {
            continue;
        }
        let ix = FnIndex::new(f, &ir.constants);
        let cx = FnCtx::new(&ix.shape, kb, &m.builtins);
        let sites = find_sites(&cx);
        if sites.is_empty() {
            continue;
        }
        let an = cx.run();
        // Liveness past its budget: no candidate.
        let live = Liveness::compute(cx.shape);
        let Answer::Known(live) = live else { continue };
        let mutations = cx.mutations(&an);
        let ck = Checker::new(
            &cx,
            &an,
            &live,
            &mutations,
            &opts.disabled_obligations,
            path,
        );
        let rules = Rules {
            m: &m,
            ck: &ck,
            ix: &ix,
            hoisted_names: RefCell::new(FxHashSet::default()),
            lists_locals: OnceCell::new(),
            set_order: RefCell::default(),
            bindings: BindingOrigins::default(),
        };
        for site in &sites {
            if let Some(c) = rules.evaluate(site) {
                out.push(c);
            }
        }
    }
    // A `finally` body is lowered once per way out of its `try`: a statement in it has a
    // candidate per copy, and is rewritten only if every copy is. Keep the least safe one.
    let strength = |c: &OptCandidate| (Reverse(c.verdict.tier), c.fix().is_some());
    out.sort_by_key(|a| (a.span.start, a.span.end, a.rule, strength(a)));
    out.dedup_by(|later, kept| later.rule == kept.rule && later.span == kept.span);
    if !out.is_empty() {
        let lines = LineIndex::from_source(source);
        let file = OneFile {
            path,
            text: source,
            lines: &lines,
        };
        for c in &mut out {
            c.render(&file);
        }
    }
    out
}

// ================================================================================ patterns

#[derive(Debug, Clone, Copy)]
enum Membership<'a> {
    /// `e in lst` (`OPT110`).
    Plain,
    /// `e in set(keys)`: the container is rebuilt by the call at `at` (`OPT130`).
    Rebuild {
        at: (BlockId, usize),
        callee: &'a str,
        args: &'a [VarId],
    },
    /// `if v not in seen: seen.append(v)`: the append at `(block, index)` (`OPT111`).
    Dedup(BlockId, usize),
}

/// Why a deque rewrite is blocked when the walk over the bindings of the variables the list
/// reaches runs past its budget.
const BINDINGS_PAST_BUDGET: &str =
    "the bindings of the variables it reaches are past the walk budget; rewrite it by hand";

#[derive(Debug, Clone, Copy)]
enum FrontForm {
    /// `q.pop(0)`
    PopCall,
    /// `del q[0]`
    DelIndex,
    /// `q = q[1:]`: the `Copy` binding the slice.
    SliceRebind { copy: (BlockId, usize) },
}

#[derive(Debug, Clone, Copy)]
enum Site<'a> {
    /// `x = x + [e, ...]`: `BinOp` at `at`, list display `list`, `Copy` at `copy`.
    ListConcat {
        at: (BlockId, usize),
        acc: VarId,
        list: VarId,
        copy: (BlockId, usize),
    },
    /// `d = {**d, ...}`: `DictLiteral` at `at` defining `dst`.
    DictMerge {
        at: (BlockId, usize),
        acc: VarId,
        dst: VarId,
        entries: &'a [DictEntry],
        copy: (BlockId, usize),
    },
    /// `s = s | rhs`
    SetOr {
        at: (BlockId, usize),
        acc: VarId,
        rhs: VarId,
        copy: (BlockId, usize),
    },
    /// `acc = acc + rhs` / `acc += rhs` on a loop-carried local.
    ImmutableConcat {
        at: (BlockId, usize),
        acc: VarId,
        rhs: VarId,
        copy: Option<(BlockId, usize)>,
    },
    /// `obj.attr += rhs` in a loop.
    AttrConcat {
        at: (BlockId, usize),
        obj: VarId,
        attr: &'a str,
        rhs: VarId,
    },
    Membership {
        at: (BlockId, usize),
        probe: VarId,
        container: VarId,
        kind: Membership<'a>,
    },
    FrontPop {
        at: (BlockId, usize),
        q: VarId,
        form: FrontForm,
    },
    FrontInsert {
        at: (BlockId, usize),
        q: VarId,
    },
}

fn inst_at(f: &IrFunction, at: (BlockId, usize)) -> &Inst {
    &f.block(at.0).insts[at.1]
}

/// The single use of `v`, if it is a `Copy` into a variable named `name`.
fn sole_copy_to(cx: &FnCtx<'_>, v: VarId, name: &str) -> Option<(BlockId, usize)> {
    let [UseSite::Inst(b, i)] = cx.uses(v) else {
        return None;
    };
    match &cx.f.block(*b).insts[*i].kind {
        InstKind::Copy { dst, src } if *src == v && cx.f.var_name(*dst) == Some(name) => {
            Some((*b, *i))
        }
        _ => None,
    }
}

/// `v` is the self-accumulating loop-carried phi of a loop containing `b`.
fn loop_carried_phi(shape: &FnShape<'_>, v: VarId, b: BlockId) -> bool {
    let f = shape.f;
    f.loop_carried.iter().any(|lc| {
        lc.phi_var == v
            && lc.self_accumulating
            && f.loops
                .iter()
                .any(|lp| lp.header == lc.loop_header && shape.in_body(lp, b))
    })
}

fn find_sites<'a>(cx: &FnCtx<'a>) -> Vec<Site<'a>> {
    let f = cx.f;
    let mut sites = Vec::new();
    let mut dedup_compares: FxHashSet<(BlockId, usize)> = FxHashSet::default();
    for bb in &f.blocks {
        if cx.shape.loop_depth(bb.id) == 0 {
            continue;
        }
        for (i, inst) in bb.insts.iter().enumerate() {
            let at = (bb.id, i);
            match &inst.kind {
                InstKind::BinOp {
                    dst,
                    op,
                    lhs,
                    rhs,
                    in_place,
                } => {
                    let name = f.var_name(*lhs);
                    let carried = name.is_some() && loop_carried_phi(cx.shape, *lhs, bb.id);
                    let list_rhs = cx.shape.inst(*rhs).is_some_and(|d| {
                        matches!(d.kind, InstKind::AllocBuiltin { kind: List, .. })
                    });
                    if let (true, Some(name)) = (carried, name) {
                        let copy = sole_copy_to(cx, *dst, name);
                        match (op, in_place, copy) {
                            (BinOpKind::Add, false, Some(copy)) if list_rhs => {
                                sites.push(Site::ListConcat {
                                    at,
                                    acc: *lhs,
                                    list: *rhs,
                                    copy,
                                });
                            }
                            (BinOpKind::BitOr, false, Some(copy)) => sites.push(Site::SetOr {
                                at,
                                acc: *lhs,
                                rhs: *rhs,
                                copy,
                            }),
                            (BinOpKind::Add, false, Some(copy)) => {
                                sites.push(Site::ImmutableConcat {
                                    at,
                                    acc: *lhs,
                                    rhs: *rhs,
                                    copy: Some(copy),
                                })
                            }
                            (BinOpKind::Add, true, _) if f.var_name(*dst) == Some(name) => sites
                                .push(Site::ImmutableConcat {
                                    at,
                                    acc: *lhs,
                                    rhs: *rhs,
                                    copy: None,
                                }),
                            _ => {}
                        }
                    }
                    // `obj.attr += rhs`: AttrLoad -> BinOp(in place) -> AttrStore(same attr).
                    if *op == BinOpKind::Add
                        && *in_place
                        && let Some(load) = cx.shape.inst(*lhs)
                        && let InstKind::AttrLoad { obj, attr, .. } = &load.kind
                        && bb.insts.iter().skip(i + 1).any(|s| {
                            matches!(&s.kind, InstKind::AttrStore { obj: o, attr: a, value }
                                if o == obj && a == attr && value == dst)
                        })
                    {
                        sites.push(Site::AttrConcat {
                            at,
                            obj: *obj,
                            attr,
                            rhs: *rhs,
                        });
                    }
                }
                InstKind::DictLiteral { dst, entries } if entries.len() >= 2 => {
                    let acc = entries.iter().find_map(|e| match e {
                        DictEntry::Unpack { dict }
                            if f.var_name(*dict).is_some()
                                && loop_carried_phi(cx.shape, *dict, bb.id) =>
                        {
                            Some(*dict)
                        }
                        _ => None,
                    });
                    if let Some(acc) = acc
                        && let Some(copy) = sole_copy_to(cx, *dst, f.var_name(acc).unwrap_or(""))
                    {
                        sites.push(Site::DictMerge {
                            at,
                            acc,
                            dst: *dst,
                            entries,
                            copy,
                        });
                    }
                }
                InstKind::Compare {
                    op: op @ (CompareOpKind::In | CompareOpKind::NotIn),
                    lhs,
                    rhs,
                    dst,
                } => {
                    let defined = match cx.shape.def(*rhs) {
                        Def::Inst(db, di) => Some((db, di as usize, inst_at(f, (db, di as usize)))),
                        _ => None,
                    };
                    let defined_inside = defined.filter(|(_, _, d)| {
                        d.span.start >= inst.span.start && d.span.end <= inst.span.end
                    });
                    let kind = match defined_inside {
                        Some((db, di, d)) => match &d.kind {
                            InstKind::Call {
                                callee_var,
                                callee,
                                args,
                                ..
                            } if cx.builtin_callee(*callee_var, callee).is_some_and(|n| {
                                matches!(n, "set" | "list" | "tuple" | "dict" | "frozenset")
                            }) =>
                            {
                                Some(Membership::Rebuild {
                                    at: (db, di),
                                    callee,
                                    args,
                                })
                            }
                            _ => None,
                        },
                        None => {
                            let dedup = (*op == CompareOpKind::NotIn)
                                .then(|| dedup_append(cx, bb.id, *dst, *lhs, *rhs))
                                .flatten();
                            Some(dedup.map_or(Membership::Plain, |(b, i)| {
                                dedup_compares.insert(at);
                                Membership::Dedup(b, i)
                            }))
                        }
                    };
                    if let Some(kind) = kind {
                        sites.push(Site::Membership {
                            at,
                            probe: *lhs,
                            container: *rhs,
                            kind,
                        });
                    }
                }
                InstKind::MethodCall {
                    recv,
                    method,
                    args,
                    kwargs,
                    ..
                } if kwargs.is_empty() => match (method.as_str(), args.as_slice()) {
                    ("pop", [c]) if cx.shape.int_const(*c) == Some(0) => {
                        sites.push(Site::FrontPop {
                            at,
                            q: *recv,
                            form: FrontForm::PopCall,
                        })
                    }
                    ("insert", [c, _]) if cx.shape.int_const(*c) == Some(0) => {
                        sites.push(Site::FrontInsert { at, q: *recv })
                    }
                    _ => {}
                },
                InstKind::SubscriptDelete { obj, index, .. }
                    if cx.shape.int_const(*index) == Some(0) =>
                {
                    sites.push(Site::FrontPop {
                        at,
                        q: *obj,
                        form: FrontForm::DelIndex,
                    })
                }
                InstKind::SubscriptLoad {
                    dst,
                    obj,
                    is_slice: true,
                    slice_lower_const: Some(1),
                    slice_upper_const: None,
                    ..
                } => {
                    if let Some(name) = f.var_name(*obj)
                        && loop_carried_phi(cx.shape, *obj, bb.id)
                        && let Some(copy) = sole_copy_to(cx, *dst, name)
                    {
                        sites.push(Site::FrontPop {
                            at,
                            q: *obj,
                            form: FrontForm::SliceRebind { copy },
                        });
                    }
                }
                _ => {}
            }
        }
    }
    sites
}

/// `if v not in seen: seen.append(v)`: the compare's result drives the block's branch and the
/// then-block appends `v` to `seen`.
fn dedup_append(
    cx: &FnCtx<'_>,
    b: BlockId,
    cmp: VarId,
    probe: VarId,
    seen: VarId,
) -> Option<(BlockId, usize)> {
    let Terminator::Branch { cond, then_bb, .. } = &cx.f.block(b).terminator else {
        return None;
    };
    if *cond != cmp {
        return None;
    }
    cx.f.block(*then_bb)
        .insts
        .iter()
        .position(|i| {
            matches!(&i.kind, InstKind::MethodCall { recv, method, args, kwargs, .. }
                if *recv == seen && method == "append" && args.as_slice() == [probe] && kwargs.is_empty())
        })
        .map(|i| (*then_bb, i))
}

/// What one use of a value holding an accumulated set does with the set's iteration order.
enum SetUse {
    /// Its result does not depend on the order: `x in s`, `len(s)`, truthiness, `s == t` with
    /// a builtin `t`, `del s`.
    OrderFree,
    /// The set passes on to this value, whose uses count too: a copy, the result of a set
    /// operator.
    PassesOn(VarId),
    /// It may observe the order: how, and on which line.
    Observes(Text),
}

/// One value of a `SetOrderUnobserved` walk not yet decided: its depth-first index and
/// lowlink, its own observing use, and the values it passes the set on to.
struct SetOrderNode {
    index: usize,
    low: usize,
    own: Option<Text>,
    next: Vec<VarId>,
}

/// The state of one depth-first `SetOrderUnobserved` walk: its undecided values, the stack of
/// the components still open, and the path with the next successor of each value on it.
#[derive(Default)]
struct SetOrderWalk {
    nodes: FxHashMap<VarId, SetOrderNode>,
    stack: Vec<VarId>,
    path: Vec<(VarId, usize)>,
}

impl SetOrderWalk {
    fn open(&mut self, v: VarId, (own, next): (Option<Text>, Vec<VarId>)) {
        let index = self.nodes.len();
        let low = index;
        self.nodes.insert(
            v,
            SetOrderNode {
                index,
                low,
                own,
                next,
            },
        );
        self.stack.push(v);
        self.path.push((v, 0));
    }

    fn lower(&mut self, v: VarId, low: usize) {
        let node = self.nodes.get_mut(&v).expect("in the walk");
        node.low = node.low.min(low);
    }
}

/// What makes an object a value may hold: the caller of a parameter, or an instruction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Origin {
    Param(VarId),
    Made(BlockId, usize),
}

/// The value an instruction binds unchanged: a copy's source, the target of `q += ...`.
fn passed_on(inst: &Inst) -> Option<VarId> {
    match inst.kind {
        InstKind::Copy { src, .. } => Some(src),
        InstKind::BinOp {
            lhs,
            in_place: true,
            ..
        } => Some(lhs),
        _ => None,
    }
}

/// The objects the variables of one function may hold, for the deque rewrite's check that every
/// variable a list reaches holds the deque alone (`OPT120` / `OPT121`): one budget, and one
/// answer per value and per variable for all the function's candidates.
#[derive(Default)]
struct BindingOrigins<'a> {
    budget: OnceCell<Budget>,
    /// The values of each variable.
    values: OnceCell<FxHashMap<&'a str, Vec<VarId>>>,
    /// Per value, the origins of the objects it may hold, through copies, `+=`, and phis.
    of_value: Closure<VarId, KeySet<Origin>>,
    /// Per variable, each origin with the first of its values that may hold one.
    of_name: Memo<&'a str, Rc<JoinMap<Origin, Min<VarId>>>>,
}

/// What `SetOrderUnobserved` has decided in one function: the observing use of each value it
/// visited (`None`: none), and the exact types of the values of the blocks it stepped through.
#[derive(Default)]
struct SetOrderFacts {
    observers: FxHashMap<VarId, Option<Text>>,
    types: FxHashMap<VarId, Option<BuiltinKind>>,
    typed_blocks: FxHashSet<BlockId>,
    /// The element kinds of the operands of the comparisons and operators of the blocks in
    /// `element_blocks`, by instruction and operand.
    elements: FxHashMap<(BlockId, usize, VarId), Option<KindMask>>,
    element_blocks: FxHashSet<BlockId>,
}

// ============================================================================ evaluation

struct Rules<'a, 'c> {
    m: &'c ModuleCtx<'a>,
    ck: &'c Checker<'a, 'c>,
    /// The shared size and lifetime facts (`heki_ir::FnIndex`): profitability only.
    ix: &'c FnIndex<'a>,
    /// Names the function's proven hoists bind: two fixes applied in one pass must not bind
    /// the same name.
    hoisted_names: RefCell<FxHashSet<String>>,
    /// Whether the function lists its own local names ([`Rules::hoisted_name_listed`]).
    lists_locals: OnceCell<bool>,
    set_order: RefCell<SetOrderFacts>,
    bindings: BindingOrigins<'a>,
}

fn established(evidence: &str) -> ObligationStatus {
    ObligationStatus::Established {
        evidence: evidence.into(),
    }
}

/// Every kind in `kinds` is an `int` / `str` / `bytes` / `bool` / `float` (`None`: unknown).
fn only_scalars(kinds: Option<KindMask>) -> bool {
    kinds.is_some_and(|m| m.is_subset_of(KindMask::scalar()))
}

fn blocked(blocker: impl Into<Text>) -> ObligationStatus {
    ObligationStatus::Blocked {
        blocker: blocker.into(),
    }
}

fn disproved(counterexample: impl Into<Text>) -> ObligationStatus {
    ObligationStatus::Disproved {
        counterexample: counterexample.into(),
    }
}

/// A Layer 1 parameter effect that neither changes nor stores the argument (it is only read,
/// or kept alive by the result).
fn reads_only(effect: &SoundnessParamEffect) -> bool {
    matches!(
        effect,
        SoundnessParamEffect::ReadOnly | SoundnessParamEffect::RetainedInReturn
    )
}

/// Bounded loops do not pay for size-dependent rewrites.
fn loop_bound_note(lp: &NaturalLoop) -> Option<String> {
    match lp.bound {
        LoopBound::ConstSmall(n) => Some(format!("the loop runs at most {n} times")),
        LoopBound::RetryPattern => Some("the loop is a retry loop".into()),
        LoopBound::DaemonPolling | LoopBound::Unbounded => None,
    }
}

impl<'a, 'c> Rules<'a, 'c> {
    /// The line of a source offset, as a message names it.
    fn line(&self, offset: u32) -> Piece {
        self.ck.line(offset)
    }

    fn f(&self) -> &'a IrFunction {
        self.ck.cx.f
    }

    fn cx(&self) -> &'c FnCtx<'a> {
        self.ck.cx
    }

    fn an(&self) -> &'c Analysis {
        self.ck.an
    }

    fn state(&self, at: (BlockId, usize)) -> Option<FrameState> {
        self.cx().state_before(self.an(), at.0, at.1)
    }

    fn var(&self, v: VarId) -> String {
        self.f()
            .var_name(v)
            .filter(|n| !n.starts_with('.'))
            .unwrap_or("<expr>")
            .to_owned()
    }

    fn base(&self) -> Vec<ProofObligation> {
        vec![self.ck.a1_hazard_free(), self.ck.converged()]
    }

    fn a1_blocks(&self) -> bool {
        !self.f().a1_hazards.is_empty() && !self.ck.disabled.contains(&K::A1HazardFree)
    }

    /// Every obligation is established: the candidate's edits will be offered.
    fn proven(&self, obs: &[ProofObligation]) -> bool {
        SafetyVerdict::evaluate(obs.to_vec(), self.a1_blocks()).tier == SafetyTier::Safe
    }

    /// A fresh name for a value a proven hoist binds, distinct from the function's other ones.
    fn hoisted_name(&self, base: &str) -> String {
        let mut taken = self.hoisted_names.borrow_mut();
        let name = self.m.fresh_name(base, &taken);
        taken.insert(name.clone());
        name
    }

    /// `lp`: the loop a size-dependent rewrite is profitable for (`None` for `OPT101` /
    /// `OPT102`, profitable from one iteration).
    #[allow(clippy::too_many_arguments)]
    fn candidate(
        &self,
        rule: OptRule,
        lp: Option<&NaturalLoop>,
        span: Span,
        target: String,
        message: String,
        help: String,
        obligations: Vec<ProofObligation>,
        not_profitable: Option<String>,
        cost_evidence: Option<String>,
        edits: Vec<TextEdit>,
    ) -> OptCandidate {
        let a1 = self.a1_blocks();
        OptCandidate {
            rule,
            function: self.f().qualname.clone(),
            span,
            target,
            message,
            help,
            verdict: SafetyVerdict::evaluate(obligations, a1),
            profitability: rule.profitability(),
            not_profitable,
            cost_evidence,
            trip_loop: lp.and_then(|lp| Some((self.f().id, self.ix.shape.index_of(lp)?))),
            fixed_trips: lp.and_then(|lp| match self.ix.fixed_trips(lp, &mut |_| None) {
                Answer::Known(trips) => Some(trips),
                Answer::Open => None,
            }),
            edits,
            unhashed_elements: None,
        }
    }

    /// The exact kind every loop-entry value of the loop-carried `phi` has, if one of `allowed`.
    fn init_kind(
        &self,
        st: &FrameState,
        phi: VarId,
        allowed: &[BuiltinKind],
    ) -> Option<BuiltinKind> {
        let lc = self.f().loop_carried.iter().find(|lc| lc.phi_var == phi)?;
        let first = st.exact_type(*lc.init_vars.first()?)?;
        let all_first = lc
            .init_vars
            .iter()
            .all(|v| st.exact_type(*v) == Some(first));
        (allowed.contains(&first) && all_first).then_some(first)
    }

    /// Cost evidence: `v`'s exact type at the site is one of `allowed`.
    fn exact_evidence(&self, st: &FrameState, v: VarId, allowed: &[BuiltinKind]) -> Option<String> {
        st.exact_type(v)
            .filter(|k| allowed.contains(k))
            .map(|k| format!("`{}` is an exact `{}`", self.var(v), k.name()))
    }

    /// Cost evidence of an accumulation: it starts as an exact `allowed` container.
    fn init_evidence(
        &self,
        st: &FrameState,
        phi: VarId,
        allowed: &[BuiltinKind],
    ) -> Option<String> {
        self.init_kind(st, phi, allowed)
            .map(|k| format!("`{}` starts as an exact `{}`", self.var(phi), k.name()))
    }

    fn evaluate(&self, site: &Site<'a>) -> Option<OptCandidate> {
        match *site {
            Site::ListConcat {
                at,
                acc,
                list,
                copy,
            } => self.list_concat(at, acc, list, copy),
            Site::DictMerge {
                at,
                acc,
                dst,
                entries,
                copy,
            } => self.dict_merge(at, acc, dst, entries, copy),
            Site::SetOr { at, acc, rhs, copy } => self.set_or(at, acc, rhs, copy),
            Site::ImmutableConcat { at, acc, rhs, copy } => {
                self.immutable_concat(at, acc, rhs, copy)
            }
            Site::AttrConcat { at, obj, attr, rhs } => self.attr_concat(at, obj, attr, rhs),
            Site::Membership {
                at,
                probe,
                container,
                kind,
            } => match kind {
                Membership::Plain => self.membership(at, probe, container),
                Membership::Rebuild {
                    at: call_at,
                    callee,
                    args,
                } => self.rebuild(at, call_at, container, callee, args),
                Membership::Dedup(b, i) => self.dedup(at, probe, container, (b, i)),
            },
            Site::FrontPop { at, q, form } => self.front(OptRule::Opt120, at, q, Some(form)),
            Site::FrontInsert { at, q } => self.front(OptRule::Opt121, at, q, None),
        }
    }

    /// `EvalOrderPreserved`: no instruction inside `span` rebinds `name` or changes the objects
    /// `acc` refers to.
    fn eval_order(
        &self,
        subject: &str,
        span: Span,
        name: &str,
        st: &FrameState,
        acc: VarId,
    ) -> ProofObligation {
        let f = self.f();
        let allocs = st.allocs_of(acc);
        let mut status =
            established("evaluating the right-hand side neither rebinds nor changes it");
        for bb in &f.blocks {
            for (i, inst) in bb.insts.iter().enumerate() {
                if inst.span.start < span.start || inst.span.end > span.end {
                    continue;
                }
                if let Some(d) = inst.kind.dst()
                    && f.var_name(d) == Some(name)
                {
                    status = disproved(text![
                        format!("the right-hand side rebinds `{name}` (line "),
                        self.line(inst.span.start),
                        ")"
                    ]);
                    break;
                }
                if self
                    .ck
                    .mutations
                    .get(&(bb.id, i))
                    .is_some_and(|m| m.iter().any(|a| allocs.contains(a)))
                {
                    status = disproved(text![
                        format!(
                            "the right-hand side changes `{name}` before the original reads it (line "
                        ),
                        self.line(inst.span.start),
                        ")"
                    ]);
                    break;
                }
            }
        }
        self.ck.ob(K::EvalOrderPreserved, subject, status)
    }

    /// `[stmt_start, value_end)` of `name = <value>` with `Copy` at `copy`, when it is a plain
    /// single-target assignment statement.
    fn assignment_span(&self, copy: (BlockId, usize), value: Span) -> Option<Span> {
        let target = inst_at(self.f(), copy).span;
        let between = self.m.text(Span {
            start: target.end,
            end: value.start,
        })?;
        (is_plain_assign(between)
            && starts_statement(self.m.source, target.start)
            && ends_statement(self.m.source, value.end))
        .then_some(Span {
            start: target.start,
            end: value.end,
        })
    }

    // ------------------------------------------------------------------------ OPT101

    fn list_concat(
        &self,
        at: (BlockId, usize),
        acc: VarId,
        list: VarId,
        copy: (BlockId, usize),
    ) -> Option<OptCandidate> {
        let f = self.f();
        let st = self.state(at)?;
        let name = self.var(acc);
        let binop = inst_at(f, at);
        let dst = binop.kind.dst()?;
        let list_inst = self.cx().shape.inst(list)?;
        let mut obs = self.base();
        obs.push(self.ck.exact_type(&name, &st, acc, &[List]));
        obs.push(
            self.ck
                .ob(K::ExactType, "[...]", established("list display")),
        );
        obs.push(self.ck.unique(&name, &st, acc));
        obs.push(self.ck.exclusive_access(&name, &st, acc, at, &[dst], true));
        obs.push(self.eval_order(&name, list_inst.span, &name, &st, acc));
        obs.push(
            self.ck
                .exception_state_safe(&name, &st, acc, at.0, &name, &[dst]),
        );
        obs.push(self.ck.ob(
            K::ExceptionStateSafe,
            "append",
            established("the elements are evaluated before the list changes; `append` / `extend` of a built list cannot fail"),
        ));
        let stmt = self.assignment_span(copy, binop.span);
        let span = stmt.unwrap_or(binop.span);
        let mut edits = Vec::new();
        if let Some(stmt) = stmt
            && let Some(lhs_text) = self.m.text(Span {
                start: binop.span.start,
                end: list_inst.span.start,
            })
            && squash(lhs_text) == format!("{name}+")
            && list_inst.span.end == binop.span.end
            && let Some(display) = self.m.text(list_inst.span)
        {
            let one_plain_element = matches!(&list_inst.kind,
                InstKind::AllocBuiltin { elems, .. } if matches!(elems.as_slice(), [e] if !f.is_unpacked(*e)));
            let inner = display
                .strip_prefix('[')
                .and_then(|d| d.strip_suffix(']'))
                .map(trim_element);
            let replacement = match inner {
                Some(e) if one_plain_element => {
                    text![format!("{name}.append("), self.m.copied(e), ")"]
                }
                _ => text![format!("{name}.extend("), self.m.copied(display), ")"],
            };
            edits.push(TextEdit {
                span: stmt,
                replacement,
            });
        }
        Some(self.candidate(
            OptRule::Opt101,
            None,
            span,
            name.clone(),
            format!(
                "`{name} = {name} + [...]` copies the whole list each time it runs in the loop"
            ),
            format!("append in place with `{name}.append(...)` / `{name}.extend(...)`"),
            obs,
            None,
            self.init_evidence(&st, acc, &[List]),
            edits,
        ))
    }

    // ------------------------------------------------------------------------ OPT102

    fn dict_merge(
        &self,
        at: (BlockId, usize),
        acc: VarId,
        dst: VarId,
        entries: &[DictEntry],
        copy: (BlockId, usize),
    ) -> Option<OptCandidate> {
        let f = self.f();
        let st = self.state(at)?;
        let name = self.var(acc);
        let lit = inst_at(f, at);
        let leading = matches!(entries.first(), Some(DictEntry::Unpack { dict }) if *dict == acc);
        let unpacked_again = entries
            .iter()
            .skip(1)
            .any(|e| matches!(e, DictEntry::Unpack { dict } if *dict == acc));
        let mut obs = self.base();
        obs.push(self.ck.exact_type(&name, &st, acc, &[Dict]));
        // After the display: its own entries may store the accumulator, or an iterator or view
        // of it, in the new dict (`{**d, k: d}`), which updating in place would make cyclic.
        let after = self.state((at.0, at.1 + 1))?;
        obs.push(self.ck.unique(&name, &after, acc));
        obs.push(self.ck.exclusive_access(&name, &st, acc, at, &[dst], true));
        obs.push(self.ck.ob(
            K::DictUnpackLeading,
            &name,
            if !leading {
                disproved(format!(
                    "`**{name}` is not the first entry: earlier entries keep their keys in the original, but `{name}.update(...)` would overwrite them"
                ))
            } else if unpacked_again {
                disproved(format!("`**{name}` is unpacked again later in the same display"))
            } else {
                established("the accumulator is the leading `**` entry")
            },
        ));
        obs.push(self.eval_order(&name, lit.span, &name, &st, acc));
        obs.push(
            self.ck
                .exception_state_safe(&name, &st, acc, at.0, &name, &[dst]),
        );
        let added = &entries[1..];
        let one_insertion = matches!(added, [DictEntry::KeyValue { .. }]);
        obs.push(self.insertion_order(&st, &name, added));
        obs.push(self.partial_update(&name, at.0, one_insertion));
        obs.extend(self.copy_and_release(&name, &after, dst, one_insertion));
        let stmt = self.assignment_span(copy, lit.span);
        let span = stmt.unwrap_or(lit.span);
        let mut edits = Vec::new();
        if let (Some(stmt), true, false) = (stmt, leading, unpacked_again)
            && let Some(replacement) = self.dict_update_text(&st, &name, entries, lit.span)
        {
            edits.push(TextEdit {
                span: stmt,
                replacement,
            });
        }
        Some(self.candidate(
            OptRule::Opt102,
            None,
            span,
            name.clone(),
            format!(
                "`{name} = {{**{name}, ...}}` copies the whole dict each time it runs in the loop"
            ),
            format!("update `{name}` in place"),
            obs,
            None,
            self.init_evidence(&st, acc, &[Dict]),
            edits,
        ))
    }

    /// `d[k] = v` for one simple `k: v` entry, otherwise `d.update({...rest...})`.
    fn dict_update_text(
        &self,
        st: &FrameState,
        name: &str,
        entries: &[DictEntry],
        lit: Span,
    ) -> Option<Text> {
        let display = self.m.text(lit)?;
        let inner = display.strip_prefix('{')?.strip_suffix('}')?;
        let rest = strip_token(inner, "**")?;
        let rest = strip_token(rest, name)?;
        // Keep a multi-line display's layout; drop the space after `**d,` on one line. The
        // display has a second entry (`find_sites`), so `rest` is never empty.
        let rest = strip_token(rest, ",")?.trim_start_matches([' ', '\t']);
        let rest_trim = rest.trim();
        if let [_, DictEntry::KeyValue { key, value }] = entries
            && let (Some(k), Some(v)) = (self.simple_text(*key), self.simple_text(*value))
        {
            let squashed = squash(rest_trim);
            let expect = squash(&format!("{k}:{v}"));
            if squashed == expect || squashed == format!("{expect},") {
                return Some(text![
                    format!("{name}["),
                    self.m.copied(k),
                    "] = ",
                    self.m.copied(v)
                ]);
            }
        }
        if let [_, DictEntry::Unpack { dict }] = entries
            && st.exact_type(*dict) == Some(Dict)
            && let Some(e) = rest.trim_start().strip_prefix("**")
        {
            return Some(text![
                format!("{name}.update("),
                self.m.copied(trim_element(e)),
                ")"
            ]);
        }
        Some(text![
            format!("{name}.update({{"),
            self.m.copied(rest),
            "})"
        ])
    }

    /// `EvalOrderPreserved(update)`: the display inserts each entry into the copy before it
    /// evaluates the next one, and an insertion may run a key's `__eq__` (on a hash collision)
    /// or a mapping's `keys()` / `__getitem__`; `d.update({...})` evaluates every entry first,
    /// then inserts them, comparing the new keys with each other twice. That is the same only
    /// for one entry, for the entries of one exact dict, or for keys that are `int` / `str` /
    /// `bytes` / `bool` / `float` values whose later entries evaluate no code.
    fn insertion_order(&self, st: &FrameState, name: &str, added: &[DictEntry]) -> ProofObligation {
        let status = match added {
            [DictEntry::KeyValue { .. }] => {
                established("one entry: evaluated, then inserted, as in the display")
            }
            [DictEntry::Unpack { dict }] if st.exact_type(*dict) == Some(Dict) => {
                established("the entries of one exact dict are inserted in the same order")
            }
            _ if added.iter().enumerate().all(|(i, e)| match e {
                DictEntry::KeyValue { key, value } => {
                    self.cx()
                        .possible_kinds(st, *key)
                        .is_some_and(|m| m.is_subset_of(KindMask::hash_consistent()))
                        && (i == 0
                            || (self.evaluates_no_code(*key) && self.evaluates_no_code(*value)))
                }
                DictEntry::Unpack { .. } => false,
            }) =>
            {
                established("builtin keys, and the later entries are constants or local names")
            }
            _ => blocked(format!(
                "`{name}.update({{...}})` evaluates every entry before inserting any; the display inserts each entry (running key `__eq__` or a mapping's methods) before it evaluates the next"
            )),
        };
        self.ck.ob(K::EvalOrderPreserved, "update", status)
    }

    /// `ExceptionStateSafe(update)`: an insertion that raises (a key's `__eq__`) leaves the
    /// accumulator updated in place up to that key, where the display left it unchanged; only
    /// a handler that reads it can tell.
    fn partial_update(&self, name: &str, at: BlockId, one_insertion: bool) -> ProofObligation {
        let status = if one_insertion {
            established("one insertion: it happens entirely or not at all")
        } else if self.ck.handler_observed_names(at).contains(name) {
            blocked(format!(
                "an insertion that raises would leave `{name}` partly updated, and an exception handler reads `{name}`"
            ))
        } else {
            established("no exception handler reads the accumulator")
        };
        self.ck.ob(K::ExceptionStateSafe, "update", status)
    }

    /// `EvalOrderPreserved(copy)` and `EvalOrderPreserved(release)` of the dict forms:
    /// rebinding the name releases the old dict and with it the values the new entries
    /// replaced, in the old dict's order, while updating in place releases each replaced value
    /// as it inserts the new one. Both release the same way unless a value is not a scalar and
    /// the update inserts more than one entry.
    fn copy_and_release(
        &self,
        name: &str,
        after: &FrameState,
        merged: VarId,
        one_insertion: bool,
    ) -> [ProofObligation; 2] {
        let contents = self.cx().contents_of(after, merged);
        let values = match contents {
            ElemKinds::Entries { values, .. } => values,
            _ => None,
        };
        let release = if one_insertion {
            established("one insertion replaces at most one value")
        } else if only_scalars(values) {
            established(
                "every value is an `int` / `str` / `bytes` / `bool` / `float`: releasing one runs no finalizer",
            )
        } else {
            blocked(format!(
                "updating `{name}` in place releases each replaced value as it inserts the new one, while rebinding `{name}` releases them in the old dict's order, and a value that is not an `int` / `str` / `bytes` / `bool` / `float` may run a finalizer"
            ))
        };
        [
            self.copy_compares_no_code(name, "key", contents),
            self.ck.ob(K::EvalOrderPreserved, "release", release),
        ]
    }

    /// `EvalOrderPreserved(copy)`: `x = x | ...` and `{**x, ...}` insert into a new table built
    /// from `x`, without the slots its removed entries left, while updating `x` in place inserts
    /// into the table `x` has. The two probe different slots, so they compare different pairs
    /// of a dict's keys or a set's elements with `__eq__`, which runs no code only when every
    /// one is a scalar. `merged` holds the result's contents, so it covers both operands.
    fn copy_compares_no_code(&self, name: &str, item: &str, merged: ElemKinds) -> ProofObligation {
        let compared = match merged {
            ElemKinds::Known(elems) => Some(elems),
            ElemKinds::Entries { keys, .. } => Some(keys),
            ElemKinds::Unknown => None,
        };
        let status = if only_scalars(compared) {
            established(&format!(
                "every {item} is an `int` / `str` / `bytes` / `bool` / `float`: comparing two runs no code"
            ))
        } else {
            blocked(format!(
                "copying `{name}` and updating it in place may compare different pairs of {item}s with `__eq__`, and its {item}s are not known to be `int` / `str` / `bytes` / `bool` / `float` values"
            ))
        };
        self.ck.ob(K::EvalOrderPreserved, "copy", status)
    }

    /// Evaluating `v` runs no code and cannot raise: a constant, or a local name that is
    /// bound on every path and that no nested function can rebind.
    fn evaluates_no_code(&self, v: VarId) -> bool {
        match self.cx().shape.inst(v) {
            Some(inst) if matches!(inst.kind, InstKind::Const { .. }) => true,
            _ => self.bound_local_name(v).is_some() && !self.cx().is_captured(v),
        }
    }

    /// A display of one element or entry, without unpacking (`{e}`, `{k: v}`).
    fn single_item_display(&self, v: VarId) -> bool {
        match self.cx().shape.inst(v).map(|i| &i.kind) {
            Some(InstKind::AllocBuiltin { elems, .. }) => {
                matches!(elems.as_slice(), [e] if !self.f().is_unpacked(*e))
            }
            Some(InstKind::DictLiteral { entries, .. }) => {
                matches!(entries.as_slice(), [DictEntry::KeyValue { .. }])
            }
            _ => false,
        }
    }

    /// Source text of a side-effect-free, non-raising operand (constant or bound local).
    fn simple_text(&self, v: VarId) -> Option<&'a str> {
        match self.cx().shape.inst(v) {
            Some(inst) if matches!(inst.kind, InstKind::Const { .. }) => self.m.text(inst.span),
            // Any other value: a local name bound on every path (`definitely_bound` is false
            // for a variable without a definition).
            _ => self.bound_local_name(v),
        }
    }

    fn bound_local_name(&self, v: VarId) -> Option<&'a str> {
        let n = self.f().var_name(v)?;
        (is_identifier(n) && self.ck.definitely_bound(v)).then_some(n)
    }

    fn set_or(
        &self,
        at: (BlockId, usize),
        acc: VarId,
        rhs: VarId,
        copy: (BlockId, usize),
    ) -> Option<OptCandidate> {
        let f = self.f();
        let st = self.state(at)?;
        let name = self.var(acc);
        let binop = inst_at(f, at);
        let dst = binop.kind.dst()?;
        let kind = st.exact_type(acc);
        if kind.is_some_and(|k| !matches!(k, Set | Dict)) {
            return None;
        }
        let mut obs = self.base();
        obs.push(self.ck.exact_type(&name, &st, acc, &[Set, Dict]));
        obs.push(
            self.ck
                .exact_type("right operand", &st, rhs, &[kind.unwrap_or(Set)]),
        );
        obs.push(self.ck.unique(&name, &st, acc));
        obs.push(self.ck.exclusive_access(&name, &st, acc, at, &[dst], true));
        obs.push(self.eval_order(&name, binop.span, &name, &st, acc));
        obs.push(
            self.ck
                .exception_state_safe(&name, &st, acc, at.0, &name, &[dst]),
        );
        let one_insertion = self.single_item_display(rhs);
        obs.push(self.partial_update(&name, at.0, one_insertion));
        let after = self.state((at.0, at.1 + 1))?;
        // A dict iterates in insertion order, which updating it in place keeps; adding an
        // element equal to one already in a set keeps the element there either way.
        if kind == Some(Dict) {
            obs.extend(self.copy_and_release(&name, &after, dst, one_insertion));
        } else {
            obs.push(self.set_order_unobserved(&name, kind, dst));
            let merged = self.cx().contents_of(&after, dst);
            obs.push(self.copy_compares_no_code(&name, "element", merged));
        }
        let stmt = self.assignment_span(copy, binop.span);
        let span = stmt.unwrap_or(binop.span);
        let mut edits = Vec::new();
        if let Some(stmt) = stmt
            && let Some(text) = self.m.text(binop.span)
            && let Some(rest) = strip_token(text, &name)
            && let Some(rhs_text) = strip_token(rest, "|")
        {
            edits.push(TextEdit {
                span: stmt,
                replacement: text![format!("{name} |= "), self.m.copied(rhs_text.trim())],
            });
        }
        Some(self.candidate(
            OptRule::Opt102,
            None,
            span,
            name.clone(),
            format!(
                "`{name} = {name} | ...` copies the whole container each time it runs in the loop"
            ),
            format!("update it in place with `{name} |= ...`"),
            obs,
            None,
            self.init_evidence(&st, acc, &[Set, Dict]),
            edits,
        ))
    }

    /// `SetOrderUnobserved`: `s | t` copies `s` into a new table sized for the copy, while
    /// `s |= t` grows the table of `s`, so the two sets can iterate in different orders.
    /// `Unique` and `ExclusiveAccessAtWrite` leave the write's result `dst` the only reference
    /// to the set, so every later use is of a value the set passes on to from it.
    fn set_order_unobserved(
        &self,
        name: &str,
        kind: Option<BuiltinKind>,
        dst: VarId,
    ) -> ProofObligation {
        let status = match kind {
            Some(Set) => match self.set_order_observer(dst) {
                Some(why) => blocked(text![
                    why,
                    format!(
                        ": `{name} |= ...` grows the set in place where `{name} | ...` builds a new one, and the two can iterate in different orders"
                    )
                ]),
                None => established(
                    "the set is only tested (`in`, `len`, truthiness, `==`), never iterated or handed on",
                ),
            },
            _ => {
                blocked("it may be a set, whose iteration order can change when it grows in place")
            }
        };
        self.ck.ob(K::SetOrderUnobserved, name, status)
    }

    /// The first use that may observe the iteration order of a set `v` holds, through every
    /// value the set passes on to (`None`: no use can). Each value is decided once per
    /// function, and the values a loop passes around in a cycle share one answer: a depth-first
    /// walk that closes each strongly connected component (Tarjan) before the values reaching
    /// it.
    fn set_order_observer(&self, v: VarId) -> Option<Text> {
        let facts = &mut *self.set_order.borrow_mut();
        if let Some(answer) = facts.observers.get(&v) {
            return answer.clone();
        }
        let mut walk = SetOrderWalk::default();
        walk.open(v, self.set_value_uses(v, facts));
        while let Some(&(w, i)) = walk.path.last() {
            if let Some(&x) = walk.nodes[&w].next.get(i) {
                walk.path.last_mut().expect("on the path").1 += 1;
                if facts.observers.contains_key(&x) {
                    continue;
                }
                match walk.nodes.get(&x).map(|n| n.index) {
                    // Still on the stack: in the component of `w`.
                    Some(index) => walk.lower(w, index),
                    None => walk.open(x, self.set_value_uses(x, facts)),
                }
                continue;
            }
            walk.path.pop();
            let (index, low) = (walk.nodes[&w].index, walk.nodes[&w].low);
            if let Some(&(parent, _)) = walk.path.last() {
                walk.lower(parent, low);
            }
            if low == index {
                let at = walk
                    .stack
                    .iter()
                    .rposition(|m| *m == w)
                    .expect("on the stack");
                let members = walk.stack.split_off(at);
                let nodes = &walk.nodes;
                let answer = members
                    .iter()
                    .find_map(|m| nodes[m].own.clone())
                    .or_else(|| {
                        members
                            .iter()
                            .flat_map(|m| &nodes[m].next)
                            .find_map(|x| facts.observers.get(x).cloned().flatten())
                    });
                for m in members {
                    facts.observers.insert(m, answer.clone());
                }
            }
        }
        facts.observers[&v].clone()
    }

    /// The first use of `v` that may observe the order of a set it holds, and the values its
    /// uses pass the set on to; after an observing use the rest no longer matter.
    fn set_value_uses(&self, v: VarId, facts: &mut SetOrderFacts) -> (Option<Text>, Vec<VarId>) {
        let f = self.f();
        let mut next = Vec::new();
        for &site in self.cx().uses(v) {
            let at = match site {
                UseSite::Phi { block, pred } => {
                    let phis = f.block(block).phis.iter();
                    next.extend(
                        phis.filter(|phi| phi.incoming.contains(&(pred, v)))
                            .map(|phi| phi.dst),
                    );
                    continue;
                }
                UseSite::Term(b) => match &f.block(b).terminator {
                    Terminator::Return(_) => {
                        let line = self.line(crate::interpreter::term_span(f, b).start);
                        let why = text![
                            format!("{} is returned (line ", self.ck.name(v)),
                            line.clone(),
                            ")"
                        ];
                        return (Some(why), next);
                    }
                    // A branch tests the set's truthiness, and `raise` of a set raises
                    // `TypeError` whatever its order.
                    _ => continue,
                },
                UseSite::Inst(b, i) => (b, i),
            };
            match self.set_use(v, at, facts) {
                SetUse::OrderFree => {}
                SetUse::PassesOn(to) => next.push(to),
                SetUse::Observes(why) => return (Some(why), next),
            }
        }
        (None, next)
    }

    /// The exact type `v` gets where it is defined, which an SSA value keeps; the values of a
    /// block are typed in one step through it.
    fn defined_type(&self, v: VarId, facts: &mut SetOrderFacts) -> Option<BuiltinKind> {
        match self.cx().shape.def(v) {
            Def::Inst(b, _) => {
                if facts.typed_blocks.insert(b) {
                    let types = self.cx().defined_types(self.an(), b);
                    facts.types.extend(types);
                }
                facts.types.get(&v).copied().flatten()
            }
            Def::Phi(b, _) => self.an().block_in[b.0 as usize]
                .as_ref()
                .and_then(|st| st.exact_type(v)),
            Def::Param | Def::None => None,
        }
    }

    /// Every element of the set `v`, an operand of the comparison or operator at `at`, holds
    /// there is an `int` / `str` / `bytes` / `bool` / `float`. The operands of a block are
    /// typed in one step through it.
    fn scalar_elements(&self, at: (BlockId, usize), v: VarId, facts: &mut SetOrderFacts) -> bool {
        if facts.element_blocks.insert(at.0) {
            let elements = self.cx().operand_elements(self.an(), at.0);
            facts
                .elements
                .extend(elements.into_iter().map(|((i, v), m)| ((at.0, i, v), m)));
        }
        only_scalars(facts.elements.get(&(at.0, at.1, v)).copied().flatten())
    }

    /// Why an operation that steps through the set and looks each element up in a set of other
    /// kinds observes its order: those elements' `__eq__` runs in the order of the set's table,
    /// which `s |= t` and `s | t` lay out differently.
    fn compared_in_table_order(&self, who: &str, line: Piece) -> Text {
        text![
            format!(
                "{who} is compared with a set whose elements are not known to be `int` / `str` / `bytes` / `bool` / `float` (line "
            ),
            line.clone(),
            "): their `__eq__` runs in the order of the set's table"
        ]
    }

    /// What the instruction at `at` does with the iteration order of `u`, a value holding the
    /// accumulated set.
    fn set_use(&self, u: VarId, at: (BlockId, usize), facts: &mut SetOrderFacts) -> SetUse {
        let inst = inst_at(self.f(), at);
        let who = self.ck.name(u);
        let line = self.line(inst.span.start);
        let other = |lhs: VarId, rhs: VarId| if lhs == u { rhs } else { lhs };
        match &inst.kind {
            InstKind::Copy { dst, .. } => SetUse::PassesOn(*dst),
            // `t |= s` puts the set's elements, in its order, into an object other names may
            // hold too.
            InstKind::BinOp {
                lhs,
                in_place: true,
                ..
            } if *lhs != u => SetUse::Observes(text![
                format!(
                    "{} is updated in place from {who} (line ",
                    self.ck.name(*lhs)
                ),
                line.clone(),
                ")"
            ]),
            // A set operator's result takes the set's order; an operand that is not an exact
            // set would hand the set to its reflected operator. `s | t` and `s ^ t` copy `s` and
            // look the elements of `t` up in the copy, in the order of `t`; `t | s`, `s & t`,
            // and `s - t` may step through `s` and look each element up in `t`.
            InstKind::BinOp {
                dst,
                op: op @ (BinOpKind::BitOr | BinOpKind::BitAnd | BinOpKind::BitXor | BinOpKind::Sub),
                lhs,
                rhs,
                ..
            } => match self.defined_type(other(*lhs, *rhs), facts) {
                Some(Set)
                    if (*lhs == u && matches!(op, BinOpKind::BitOr | BinOpKind::BitXor))
                        || self.scalar_elements(at, other(*lhs, *rhs), facts) =>
                {
                    SetUse::PassesOn(*dst)
                }
                Some(Set) => SetUse::Observes(self.compared_in_table_order(&who, line.clone())),
                _ => SetUse::Observes(text![
                    format!("{who} is combined with an operand that may not be a set (line "),
                    line.clone(),
                    "), whose reflected operator would receive it"
                ]),
            },
            InstKind::Delete { .. }
            | InstKind::UnaryOp {
                op: heki_ir::UnaryOpKind::Not,
                ..
            } => SetUse::OrderFree,
            // A set is neither a sequence nor a mapping: a `match` shape test only reads its
            // type.
            InstKind::Const { dst, .. } => match self.f().pattern_test(*dst) {
                Some(PatternTest::Shape { .. }) => SetUse::OrderFree,
                _ => SetUse::Observes(text![
                    format!("{who} is the subject of a class pattern (line "),
                    line.clone(),
                    "), whose `isinstance` hands it to the class's `__instancecheck__`"
                ]),
            },
            InstKind::Compare {
                op: CompareOpKind::In | CompareOpKind::NotIn,
                lhs,
                rhs,
                ..
            } if *rhs == u && *lhs != u => SetUse::OrderFree,
            // The `__eq__` of a builtin value that is not a set runs no code with the set; two
            // sets look up each element of one in the other, in the order of its table.
            InstKind::Compare {
                op: CompareOpKind::Eq | CompareOpKind::NotEq,
                lhs,
                rhs,
                ..
            } => match self.defined_type(other(*lhs, *rhs), facts) {
                Some(Set) if !self.scalar_elements(at, other(*lhs, *rhs), facts) => {
                    SetUse::Observes(self.compared_in_table_order(&who, line.clone()))
                }
                Some(_) => SetUse::OrderFree,
                None => SetUse::Observes(text![
                    format!("{who} is compared with a value of unknown type (line "),
                    line.clone(),
                    "), whose `__eq__` would receive it"
                ]),
            },
            InstKind::Call {
                callee_var,
                callee,
                args,
                kwargs,
                star_from: None,
                ..
            } if kwargs.is_empty()
                && args.as_slice() == [u]
                && matches!(
                    self.cx().builtin_callee(*callee_var, callee),
                    Some("len" | "bool")
                ) =>
            {
                SetUse::OrderFree
            }
            kind if kind
                .comprehension_operands()
                .is_some_and(|(iterable, _)| iterable == u) =>
            {
                SetUse::Observes(text![
                    format!("{who} is iterated (line "),
                    line.clone(),
                    ")"
                ])
            }
            InstKind::Call { callee, .. } => SetUse::Observes(text![
                format!("{who} is passed to `{callee}(...)` (line "),
                line.clone(),
                ")"
            ]),
            InstKind::MethodCall { recv, method, .. } if *recv == u => SetUse::Observes(text![
                format!("`.{method}(...)` is called on {who} (line "),
                line.clone(),
                ")"
            ]),
            InstKind::MethodCall { method, .. } => SetUse::Observes(text![
                format!("{who} is passed to `.{method}(...)` (line "),
                line.clone(),
                ")"
            ]),
            InstKind::MakeIter { .. } | InstKind::YieldFrom { .. } => SetUse::Observes(text![
                format!("{who} is iterated (line "),
                line.clone(),
                ")"
            ]),
            InstKind::Yield { .. } => {
                SetUse::Observes(text![format!("{who} is yielded (line "), line.clone(), ")"])
            }
            InstKind::Convert { .. } | InstKind::Format { .. } => SetUse::Observes(text![
                format!("{who} is formatted (line "),
                line.clone(),
                ")"
            ]),
            InstKind::AllocBuiltin { .. }
            | InstKind::DictLiteral { .. }
            | InstKind::AttrStore { .. }
            | InstKind::SubscriptStore { .. }
            | InstKind::StoreGlobal { .. }
            | InstKind::StoreDeref { .. }
            | InstKind::MakeGenExpr { .. }
            | InstKind::MakeClosure { .. } => {
                SetUse::Observes(text![format!("{who} is stored (line "), line.clone(), ")"])
            }
            _ => SetUse::Observes(text![
                format!("{who} is used beyond `in`, `len`, truthiness, and `==` (line "),
                line.clone(),
                ")"
            ]),
        }
    }

    // ------------------------------------------------------------------------ OPT103

    /// Uses of `name`'s SSA versions inside the loop other than the accumulation itself.
    fn intermediate_read(
        &self,
        name: &str,
        lp: &NaturalLoop,
        allowed: &[(BlockId, usize)],
    ) -> Option<u32> {
        let f = self.f();
        for &b in &lp.body {
            for (i, inst) in f.block(b).insts.iter().enumerate() {
                if allowed.contains(&(b, i)) {
                    continue;
                }
                if f.reads(&inst.kind)
                    .iter()
                    .any(|v| f.var_name(*v) == Some(name))
                {
                    return Some(inst.span.start);
                }
            }
            if let Some(v) = crate::interpreter::term_use(&f.block(b).terminator)
                && f.var_name(v) == Some(name)
            {
                return Some(crate::interpreter::term_span(f, b).start);
            }
        }
        None
    }

    fn immutable_concat(
        &self,
        at: (BlockId, usize),
        acc: VarId,
        rhs: VarId,
        copy: Option<(BlockId, usize)>,
    ) -> Option<OptCandidate> {
        let f = self.f();
        let st = self.state(at)?;
        let entry = self.init_kind(
            &st,
            acc,
            &[
                List,
                Dict,
                Set,
                Tuple,
                Str,
                Bytes,
                BuiltinKind::Int,
                BuiltinKind::Float,
                BuiltinKind::Bool,
            ],
        );
        let kind = st.exact_type(acc).or(entry);
        // Lists are `OPT101` (or already in place); numbers do not grow; CPython optimizes local
        // `str` concatenation in place.
        if kind.is_some_and(|k| !matches!(k, Bytes | Tuple)) {
            return None;
        }
        let lp = self.cx().shape.innermost(at.0)?;
        let name = self.var(acc);
        let binop = inst_at(f, at);
        let dst = binop.kind.dst()?;
        let mut allowed = vec![at];
        allowed.extend(copy);
        let mut obs = self.base();
        obs.push(self.ck.exact_type(&name, &st, acc, &[Bytes, Tuple]));
        obs.push(
            self.ck
                .exact_type("right operand", &st, rhs, &[kind.unwrap_or(Bytes)]),
        );
        obs.push(self.ck.unique(&name, &st, acc));
        obs.push(self.ck.exclusive_access(&name, &st, acc, at, &[dst], true));
        obs.push(self.ck.ob(
            K::NoIntermediateReads,
            &name,
            match self.intermediate_read(&name, lp, &allowed) {
                Some(off) => blocked(text![
                    format!("`{name}` is read inside the loop (line "),
                    self.line(off),
                    "); a buffer would have to be joined there"
                ]),
                None => established("only the accumulation reads it inside the loop"),
            },
        ));
        let observed = self.ck.handler_observed_names(at.0);
        obs.push(self.ck.ob(
            K::ExceptionStateSafe,
            &name,
            if observed.contains(name.as_str()) {
                blocked(format!(
                    "an exception handler reads `{name}` before the buffer is joined"
                ))
            } else {
                established("no exception handler reads the accumulator")
            },
        ));
        let span = copy
            .and_then(|c| self.assignment_span(c, binop.span))
            .unwrap_or(binop.span);
        let what = kind.map_or("immutable value", BuiltinKind::name);
        // `while len(acc) < N` with a small constant `N`: no copy is longer than `N`.
        let capped = lp.len_caps.iter().find(|c| c.var == acc).map(|c| {
            format!(
                "the loop's test keeps `len({name})` below {} whatever the input",
                c.limit
            )
        });
        Some(self.candidate(
            OptRule::Opt103,
            Some(lp),
            span,
            name.clone(),
            format!(
                "concatenating to `{name}` copies the whole `{what}` each time it runs in the loop"
            ),
            match kind {
                Some(Tuple) => {
                    "extend a list with each piece and convert it once with `tuple(...)` after the loop"
                }
                _ => "collect the pieces in a list and join them once after the loop",
            }
            .to_owned(),
            obs,
            capped.or_else(|| loop_bound_note(lp)),
            self.init_evidence(&st, acc, &[Bytes, Tuple]),
            Vec::new(),
        ))
    }

    /// `v` is a `str` or an instance of a subclass of it, wherever its exact type is not known:
    /// the result of `str(x)`, `repr(x)`, `ascii(x)`, or `format(x)` (they return what
    /// `__str__` / `__repr__` / `__format__` return, which is a `str` or a subclass instance
    /// or raises), an f-string field or conversion, a `BuildString`, or a concatenation of such
    /// pieces and exact strings.
    fn str_valued(&self, st: &FrameState, v: VarId) -> bool {
        let cx = self.cx();
        // Nested concatenations are looked into to a fixed depth; a deeper one is not a piece.
        const DEPTH: usize = 5;
        // The operands of each concatenation of one level, or `None` when a value of it is
        // not a string piece.
        let next = |level: &[VarId]| -> Option<Vec<VarId>> {
            let mut operands = Vec::new();
            for &x in level {
                match &cx.shape.inst(x)?.kind {
                    InstKind::Copy { src, .. } => operands.push(*src),
                    InstKind::BinOp {
                        op: BinOpKind::Add,
                        lhs,
                        rhs,
                        ..
                    } => operands.extend([*lhs, *rhs]),
                    InstKind::Convert { .. }
                    | InstKind::Format { .. }
                    | InstKind::BuildString { .. }
                    | InstKind::Const {
                        literal: heki_ir::ConstLiteral::Str(_),
                        ..
                    } => {}
                    InstKind::Call {
                        callee_var,
                        callee,
                        args,
                        kwargs,
                        ..
                    } if !(0..args.len()).any(|i| cx.f.is_starred(x, i))
                        && kwargs.is_empty()
                        && matches!(
                            cx.builtin_callee(*callee_var, callee),
                            Some("str" | "repr" | "ascii" | "format")
                        ) => {}
                    // `str.format` of an exact `str` template: a lone field returns its operand's
                    // `__format__` result, a `str` or a subclass instance.
                    InstKind::MethodCall { recv, method, .. }
                        if method == "format" && st.exact_type(*recv) == Some(Str) => {}
                    _ => return None,
                }
            }
            Some(operands)
        };
        let mut level = vec![v];
        for _ in 0..DEPTH {
            match next(&level) {
                Some(operands) if operands.is_empty() => return true,
                Some(operands) => level = operands,
                None => return false,
            }
        }
        false
    }

    fn attr_concat(
        &self,
        at: (BlockId, usize),
        obj: VarId,
        attr: &str,
        rhs: VarId,
    ) -> Option<OptCandidate> {
        let f = self.f();
        let st = self.state(at)?;
        let lp = self.cx().shape.innermost(at.0)?;
        let binop = inst_at(f, at);
        let target = format!("{}.{attr}", self.var(obj));
        let mut obs = self.base();
        // The attribute's own type is not tracked; the right operand shows what it holds. A piece
        // that is only known to be a `str` or a subclass of it leaves the exact type open.
        let str_piece = st.exact_type(rhs).is_none() && self.str_valued(&st, rhs);
        obs.push(if str_piece {
            self.ck.ob(
                K::ExactType,
                &target,
                blocked(
                    "the piece is a `str` or a subclass of it (a `str` subclass returned by \
                     `__str__` / `__format__` may override `__radd__`)",
                ),
            )
        } else {
            self.ck.exact_type(&target, &st, rhs, &[Str, Bytes, Tuple])
        });
        obs.push(self.ck.ob(
            K::Unique,
            &target,
            blocked(format!(
                "`{target}` is reachable through `{}`: every reader would need the joined value",
                self.var(obj)
            )),
        ));
        // Only one object's attribute accumulates: the loop element, or an object created in
        // the iteration, gets one piece each.
        let fresh_receiver = (!self.ix.lives_across(lp, obj)).then(|| {
            format!(
                "`{}` is a different object in every iteration: no attribute grows across them",
                self.var(obj)
            )
        });
        // `list += x` extends in place whatever `x` is: only an attribute that holds a `str`,
        // `bytes`, or `tuple` is copied by `+=`.
        let receiver = self.cx().shape.copy_root(obj);
        let held = match (&f.owner_class_qualname, f.params.first()) {
            (Some(class), Some(this)) if receiver == this.var => self.m.self_attr_kind(class, attr),
            _ => same_kind(
                attribute_stores(f, receiver)
                    .filter(|(a, _)| *a == attr)
                    .map(|(_, k)| k),
            ),
        };
        let cost = st
            .exact_type(rhs)
            .filter(|k| matches!(k, Str | Bytes | Tuple) && held == Some(*k))
            .map(|k| {
                format!(
                    "`{target}` is assigned an exact `{}` and grows by concatenation",
                    k.name()
                )
            })
            .or_else(|| {
                (str_piece && held == Some(Str)).then(|| {
                    format!("`{target}` is assigned an exact `str` and grows by concatenation")
                })
            });
        Some(
            self.candidate(
                OptRule::Opt103,
                Some(lp),
                binop.span,
                target.clone(),
                format!(
                    "`{target} += ...` copies the whole attribute each time it runs in the loop"
                ),
                "accumulate in a local list and assign the joined result once after the loop"
                    .to_owned(),
                obs,
                fresh_receiver.or_else(|| loop_bound_note(lp)),
                cost,
                Vec::new(),
            ),
        )
    }

    // ------------------------------------------------------------------- hoisting helpers

    /// `SideEffectFree(set)` is blocked when the `set(...)` a hoisting edit writes would not be
    /// the builtin: rebound in the module, or a local name of this function or an enclosing one
    /// (`def f(items, set=...)`).
    fn set_not_builtin(&self) -> Option<ProofObligation> {
        let why = if !self.m.builtins.resolves("set") {
            "`set` is rebound in this module"
        } else if self.m.binds_locally(self.f(), "set") {
            "`set` is a local name of this function or an enclosing one"
        } else {
            return None;
        };
        Some(self.ck.ob(K::SideEffectFree, "set", blocked(why)))
    }

    /// `SideEffectFree(name)` is blocked when the function lists its own local names: `dir()`
    /// without arguments, or the builtin `dir` held by another name, would show the name a
    /// hoisting edit binds.
    fn hoisted_name_listed(&self) -> Option<ProofObligation> {
        let cx = self.cx();
        let f = self.f();
        // `dir(obj)` lists the attributes of `obj`, not the frame's names.
        let lists_an_object = |site: &UseSite, dir: VarId| {
            matches!(site, UseSite::Inst(b, i) if matches!(&inst_at(f, (*b, *i)).kind,
                InstKind::Call { callee_var: Some(c), args, kwargs, .. }
                    if *c == dir && !(args.is_empty() && kwargs.is_empty())))
        };
        let lists_locals = *self.lists_locals.get_or_init(|| {
            f.blocks.iter().flat_map(|b| &b.insts).any(|inst| {
                matches!(&inst.kind, InstKind::LoadGlobal { dst, name, .. }
                    if name == "dir"
                        && self.m.builtins.resolves(name)
                        && cx.uses(*dst).iter().any(|site| !lists_an_object(site, *dst)))
            })
        });
        lists_locals.then(|| {
            self.ck.ob(
                K::SideEffectFree,
                "name",
                blocked("`dir()` lists the function's local names, among them the one the hoisted value would bind"),
            )
        })
    }

    /// The loop statement's iterable (`for p in <region>:`), whatever blocks it spans: it runs
    /// after a statement hoisted before the loop (`None`: a `while` loop, whose test is part of
    /// the loop).
    fn hoist_region(&self, lp: &NaturalLoop) -> Option<Span> {
        let first = self.f().block(lp.header).insts.first()?;
        let InstKind::IterNext { iter, .. } = first.kind else {
            return None;
        };
        self.cx().shape.inst(iter).map(|make_iter| make_iter.span)
    }

    /// Line start and indentation of the `for` statement of `lp`. A comprehension's `for`
    /// clause is not a statement: a generator expression, a lambda, and (before 3.12) a
    /// comprehension are scopes named `<...>`, and an inlined comprehension's iterable is
    /// followed by `if`, `for`, or a closing bracket where a statement's header ends with `:`.
    fn for_stmt(&self, lp: &NaturalLoop) -> Option<(u32, &'a str)> {
        if !is_identifier(&self.f().name) {
            return None;
        }
        let first = self.f().block(lp.header).insts.first()?;
        let InstKind::IterNext { iter, .. } = first.kind else {
            return None;
        };
        let make_iter = self.cx().shape.inst(iter)?;
        if !header_colon_follows(self.m.source, make_iter.span.end) {
            return None;
        }
        let ls = line_start(self.m.source, first.span.start);
        let head = slice(self.m.source, ls, first.span.start)?;
        let words: Vec<&str> = head.split_whitespace().collect();
        if words != ["for"] && words != ["async", "for"] {
            return None;
        }
        Some((ls, indentation(self.m.source, ls)))
    }

    /// Hoist `<name> = <expr>` before the loop and replace `replace`, the source of
    /// `replaced`, with `<name>`. The name is fresh (`base`, or `base_1`, ...): `None` when the
    /// loop is no `for` statement, or when `replaced` is the middle operand of a chained
    /// comparison, which is also the next comparison's operand (replacing its text would
    /// change that one too).
    fn hoist_edits(
        &self,
        lp: &NaturalLoop,
        base: &str,
        expr: &str,
        replace: Span,
        replaced: VarId,
    ) -> Option<(String, Vec<TextEdit>)> {
        if self.f().is_shared_chain_operand(replaced) {
            return None;
        }
        let (ls, indent) = self.for_stmt(lp)?;
        let name = self.hoisted_name(base);
        let edits = vec![
            TextEdit {
                span: Span { start: ls, end: ls },
                replacement: text![
                    self.m.copied(indent),
                    format!("{name} = "),
                    self.m.copied(expr),
                    heki_ast::line_break(self.m.source)
                ],
            },
            TextEdit {
                span: replace,
                replacement: name.as_str().into(),
            },
        ];
        Some((name, edits))
    }

    /// `e in <name>` with `<name>` as the last token of the compare (each comparison of a
    /// chain spans its own operands): its span.
    fn container_name_span(&self, cmp: Span, name: &str) -> Option<Span> {
        let text = self.m.text(cmp)?;
        let head = text.strip_suffix(name)?;
        let head = head.trim_end();
        (head.ends_with(" in") || head.ends_with(" not in") || head.ends_with(")in")).then_some(
            Span {
                start: cmp.end - name.len() as u32,
                end: cmp.end,
            },
        )
    }

    /// `v` is small for its whole life (`heki_ir::FnIndex::container_bound`): why a
    /// size-dependent rewrite does not pay off.
    fn small_note(&self, name: &str, v: VarId) -> Option<String> {
        self.ix
            .container_bound(v)
            .map(|n| format!("`{name}` holds at most {n} item(s) whatever the input"))
    }

    // ------------------------------------------------------------------------ OPT110

    fn membership(&self, at: (BlockId, usize), probe: VarId, lst: VarId) -> Option<OptCandidate> {
        let f = self.f();
        let st = self.state(at)?;
        if st
            .exact_type(lst)
            .is_some_and(|k| !matches!(k, List | Tuple))
        {
            // Sets / dicts already hash; `str` / `bytes` membership is a substring test.
            return None;
        }
        let lp = self.cx().shape.innermost(at.0)?;
        let cmp = inst_at(f, at);
        let name = self.var(lst);
        let kind = st.exact_type(lst).map_or("list", BuiltinKind::name);
        let mut obs = self.base();
        obs.push(self.ck.exact_type(&name, &st, lst, &[List, Tuple]));
        obs.push(
            self.ck
                .value_loop_invariant(&name, &st, lst, lp, self.hoist_region(lp)),
        );
        obs.push(self.ck.zero_trip_safe(&name, &st, lst));
        obs.push(self.ck.hash_consistent_probe(&self.var(probe), &st, probe));
        obs.extend(self.set_not_builtin());
        obs.extend(self.hoisted_name_listed());
        // A set cannot hold dicts, lists, or sets: the advice has nothing to build.
        let unhashable = KindMask::of(List)
            .union(KindMask::of(Dict))
            .union(KindMask::of(Set));
        let not_profitable = self
            .small_note(&name, lst)
            .or_else(|| {
                self.cx()
                    .elems_of(&st, lst)
                    .filter(|m| *m != KindMask::EMPTY && m.is_subset_of(unhashable))
                    .map(|m| {
                        format!(
                            "its elements are unhashable ({}): no `set` can hold them",
                            crate::obligations::describe_mask(m)
                        )
                    })
            })
            .or_else(|| loop_bound_note(lp));
        let mut edits = Vec::new();
        if self.proven(&obs)
            && f.var_name(lst).is_some_and(is_identifier)
            && let Some(rspan) = self.container_name_span(cmp.span, &name)
            && let Some((_, e)) = self.hoist_edits(
                lp,
                &format!("{name}_set"),
                &format!("set({name})"),
                rspan,
                lst,
            )
        {
            edits = e;
        }
        let mut c = self.candidate(
            OptRule::Opt110,
            Some(lp),
            cmp.span,
            name.clone(),
            format!("`... in {name}` scans the {kind} each time it runs in the loop"),
            format!("build `set({name})` once before the loop"),
            obs,
            not_profitable,
            self.exact_evidence(&st, lst, &[List, Tuple]),
            edits,
        );
        c.unhashed_elements = self
            .cx()
            .elems_of(&st, lst)
            .is_none()
            .then_some((f.id, lst));
        Some(c)
    }

    // ------------------------------------------------------------------------ OPT130

    fn rebuild(
        &self,
        at: (BlockId, usize),
        call_at: (BlockId, usize),
        rebuilt: VarId,
        callee: &str,
        args: &[VarId],
    ) -> Option<OptCandidate> {
        let f = self.f();
        let st = self.state(at)?;
        let lp = self.cx().shape.innermost(at.0)?;
        let cmp = inst_at(f, at);
        let call = inst_at(f, call_at);
        let target = format!("{callee}(...)");
        let mut obs = self.base();
        obs.push(
            self.ck
                .exact_type(&target, &st, rebuilt, &[Set, List, Tuple, Dict]),
        );
        let (impure, free) = self.call_expression_steps(call, call_at);
        obs.push(self.ck.ob(
            K::SideEffectFree,
            &target,
            match &impure {
                Some(why) => blocked(why.clone()),
                None => established("only builtin constructors and reads of loop-invariant values"),
            },
        ));
        let region = self.hoist_region(lp);
        for &v in &free {
            obs.push(
                self.ck
                    .value_loop_invariant(&self.var(v), &st, v, lp, region),
            );
        }
        // A hoisted container is one object shared by every iteration: no use but the test
        // may see it (`(tmp := list(keys))` then `tmp.clear()`).
        obs.push(self.ck.ob(
            K::ValueLoopInvariant,
            &target,
            match self.cx().uses(rebuilt) {
                [UseSite::Inst(b, i)] if (*b, *i) == at => {
                    established("only the membership test reads the built container")
                }
                _ => blocked(
                    "the built container is also bound or used: the hoisted one would be shared by every iteration",
                ),
            },
        ));
        let unpacked = call
            .kind
            .dst()
            .is_some_and(|d| (0..args.len()).any(|i| f.is_starred(d, i)));
        let raises = match (callee, args) {
            _ if unpacked => Some(
                "`*` passes the elements of the argument to the constructor: hoisting could raise or consume an iterator even when the loop runs zero times",
            ),
            ("list" | "tuple", []) | ("set" | "frozenset" | "dict", []) => None,
            // Iterating a builtin container runs no user code (a number is not iterable).
            ("list" | "tuple", [a])
                if matches!(
                    st.exact_type(*a),
                    Some(List | Tuple | Set | Dict | Str | Bytes)
                ) =>
            {
                None
            }
            // Building a set or dict from a dict compares keys with equal hashes: a key's own
            // `__eq__` would run (or raise) even when the loop runs zero times.
            ("set" | "frozenset" | "dict", [a]) if st.exact_type(*a) == Some(Dict) => Some(
                "its keys may run their own `__eq__` while the copy is built, even when the loop runs zero times",
            ),
            ("set" | "frozenset", [a]) if matches!(st.exact_type(*a), Some(Set | Str | Bytes)) => {
                None
            }
            ("set" | "frozenset", [a]) => match self.cx().elems_of(&st, *a) {
                Some(m) if m.is_subset_of(KindMask::hash_consistent()) => None,
                _ => Some(
                    "its elements may be unhashable: hoisting raises `TypeError` even when the loop runs zero times",
                ),
            },
            _ => Some(
                "the argument may not be a builtin container: hoisting could raise even when the loop runs zero times",
            ),
        };
        obs.push(self.ck.ob(
            K::ZeroTripExceptionSafe,
            &target,
            match raises {
                Some(why) => blocked(why),
                None => established("the constructor cannot raise for these arguments"),
            },
        ));
        obs.extend(self.hoisted_name_listed());
        // These constructors take at most one argument (more always raise, blocked above).
        let not_profitable = match (callee, args.first()) {
            ("tuple", Some(a)) if st.exact_type(*a) == Some(Tuple) => Some(format!(
                "`tuple({})` returns the tuple itself: nothing is rebuilt",
                self.var(*a)
            )),
            (_, Some(a)) => self.small_note(&self.var(*a), *a),
            (_, None) => Some("the container is empty".into()),
        }
        .or_else(|| loop_bound_note(lp));
        let mut edits = Vec::new();
        let base = match args {
            [a] => format!("{}_{callee}", self.var(*a)),
            _ => format!("hoisted_{callee}"),
        };
        if self.proven(&obs)
            && let Some(text) = self.m.text(call.span)
            && let Some((_, e)) = self.hoist_edits(lp, &base, text, call.span, rebuilt)
        {
            edits = e;
        }
        Some(self.candidate(
            OptRule::Opt130,
            Some(lp),
            cmp.span,
            target,
            format!("`{callee}(...)` builds a new container for the membership test each time it runs in the loop"),
            "build it once before the loop".to_owned(),
            obs,
            not_profitable,
            Some(format!(
                "`{callee}(...)` builds a new container each time it runs"
            )),
            edits,
        ))
    }

    /// Whether every instruction of the call expression at `call_at` is a pure builtin step in
    /// one block (`Some(why)` for the first that is not), and the values the expression reads
    /// from outside itself.
    fn call_expression_steps(
        &self,
        call: &Inst,
        call_at: (BlockId, usize),
    ) -> (Option<Text>, Vec<VarId>) {
        let f = self.f();
        let mut impure: Option<Text> = None;
        let mut free: Vec<VarId> = Vec::new();
        let mut inside: FxHashSet<VarId> = FxHashSet::default();
        for bb in &f.blocks {
            for (i, inst) in bb.insts.iter().enumerate() {
                if inst.span.start < call.span.start || inst.span.end > call.span.end {
                    continue;
                }
                if bb.id != call_at.0 {
                    impure.get_or_insert_with(|| "the expression contains control flow".into());
                    continue;
                }
                if let Some(d) = inst.kind.dst() {
                    inside.insert(d);
                }
                let pre = self.state((bb.id, i));
                let outer = (bb.id, i) == call_at;
                if let Some(why) = pre.as_ref().and_then(|p| self.impure_step(p, inst, outer)) {
                    impure.get_or_insert(why);
                }
                free.extend(inst.kind.operands());
            }
        }
        free.retain(|v| !inside.contains(v));
        free.sort_unstable();
        free.dedup();
        (impure, free)
    }

    /// Why one instruction of a hoisted expression is not a pure builtin step (`outer`: it is
    /// the rebuilding constructor call itself).
    fn impure_step(&self, st: &FrameState, inst: &Inst, outer: bool) -> Option<Text> {
        let cx = self.cx();
        match &inst.kind {
            InstKind::Const { .. } | InstKind::Copy { .. } => None,
            InstKind::LoadGlobal {
                name,
                is_lazy_import: false,
                ..
            } if self.m.builtins.resolves(name) => None,
            InstKind::Call { kwargs, .. } if outer && !kwargs.is_empty() => {
                Some("keyword arguments are not modelled".into())
            }
            InstKind::Call {
                callee_var, callee, ..
            } if outer => {
                let reads = cx
                    .builtin_callee(*callee_var, callee)
                    .and_then(|n| cx.kb.lookup(&format!("builtins.{n}")))
                    .is_some_and(|e| e.param_effects.iter().all(reads_only));
                (!reads).then(|| format!("`{callee}(...)` may have side effects").into())
            }
            // Even a builtin may raise for its argument (`int("x")`, `range(0.5)`) or run user
            // code through it (`map(repr, objs)`), which hoisting would do although the loop
            // runs zero times.
            InstKind::Call { callee, .. } => Some(
                format!("`{callee}(...)` inside it may raise or run user code before the loop")
                    .into(),
            ),
            // A list or set method that only reads its receiver (`.copy()`, which takes no
            // argument); not a dict's (copying a dict may compare its keys, running their
            // `__eq__`, like `dict(d)`).
            InstKind::MethodCall {
                recv,
                method,
                args,
                kwargs,
                ..
            } if args.is_empty() && kwargs.is_empty() => match st
                .exact_type(*recv)
                .filter(|k| *k != Dict)
                .and_then(|k| cx.kb.lookup(&format!("builtins.{}.{method}", k.name())))
            {
                Some(e) if e.param_effects.iter().all(reads_only) => None,
                _ => Some(format!("`.{method}()` may have side effects").into()),
            },
            _ => Some(text![
                "the expression evaluates more than builtin calls (line ",
                self.line(inst.span.start),
                ")"
            ]),
        }
    }

    // ------------------------------------------------------------------------ OPT111

    fn dedup(
        &self,
        at: (BlockId, usize),
        probe: VarId,
        seen: VarId,
        append: (BlockId, usize),
    ) -> Option<OptCandidate> {
        let f = self.f();
        let st = self.state(at)?;
        if st.exact_type(seen).is_some_and(|k| k != List) {
            return None;
        }
        let lp = self.cx().shape.innermost(at.0)?;
        let cmp = inst_at(f, at);
        let app = inst_at(f, append);
        let name = self.var(seen);
        let region = self.hoist_region(lp);
        let mut obs = self.base();
        obs.push(self.ck.exact_type(&name, &st, seen, &[List]));
        obs.push(self.ck.unique(&name, &st, seen));
        let rebound = self.ck.rebinding(seen, lp, region);
        let allocs = st.allocs_of(seen);
        let other = self.ck.first_mutation_in(&allocs, |b, i| {
            (b, i) != append && self.ck.in_loop_or(lp, region, b, i)
        });
        obs.push(self.ck.ob(
            K::OnlyPairedAppends,
            &name,
            if let Some(wh) = rebound {
                disproved(format!("`{name}` is rebound {wh}"))
            } else if let Some((_, _, s)) = other {
                disproved(text![
                    format!("`{name}` is also changed at line "),
                    self.line(s.start),
                    ": the auxiliary set would go stale"
                ])
            } else {
                established("the paired append is the only change inside the loop")
            },
        ));
        let mut eaaw = self
            .ck
            .exclusive_access(&name, &st, seen, append, &[], false);
        if let ObligationStatus::Disproved { counterexample } = &eaaw.status {
            eaaw.status = blocked(text![
                counterexample.clone(),
                "; it could change the list behind the auxiliary set"
            ]);
        }
        obs.push(eaaw);
        obs.push(self.ck.zero_trip_safe(&name, &st, seen));
        obs.push(self.ck.hash_consistent_probe(&self.var(probe), &st, probe));
        obs.extend(self.set_not_builtin());
        obs.extend(self.hoisted_name_listed());
        let mut edits = Vec::new();
        let probe_name = f.var_name(probe).filter(|n| is_identifier(n));
        if let (Some(pn), Some(rspan)) = (probe_name, self.container_name_span(cmp.span, &name))
            && self.proven(&obs)
            && f.var_name(seen).is_some_and(is_identifier)
            && self.cx().uses(app.kind.dst()?).is_empty()
            && ends_statement(self.m.source, app.span.end)
            && self
                .m
                .text(app.span)
                .is_some_and(|t| squash(t) == format!("{name}.append({pn})"))
            && let Some((h, mut e)) = self.hoist_edits(
                lp,
                &format!("{name}_set"),
                &format!("set({name})"),
                rspan,
                seen,
            )
        {
            e.push(TextEdit {
                span: Span {
                    start: app.span.end,
                    end: app.span.end,
                },
                replacement: format!("; {h}.add({pn})").into(),
            });
            edits = e;
        }
        let mut c = self.candidate(
            OptRule::Opt111,
            Some(lp),
            cmp.span,
            name.clone(),
            format!("`if ... not in {name}: {name}.append(...)` scans the list each time it runs in the loop"),
            format!("keep a `set` of the items next to `{name}` and test membership in it"),
            obs,
            loop_bound_note(lp),
            self.exact_evidence(&st, seen, &[List]),
            edits,
        );
        c.unhashed_elements = self
            .cx()
            .elems_of(&st, seen)
            .is_none()
            .then_some((f.id, seen));
        Some(c)
    }

    // ----------------------------------------------------------------- OPT120 / OPT121

    /// Every variable that may refer to `q`'s objects anywhere in the function.
    fn alias_closure(&self, st: &FrameState, q: VarId) -> FxHashSet<VarId> {
        let allocs = st.allocs_of(q);
        let mut set: FxHashSet<VarId> = FxHashSet::default();
        set.insert(q);
        for s in self
            .an()
            .block_in
            .iter()
            .flatten()
            .chain(std::iter::once(st))
        {
            for a in &allocs {
                set.extend(s.alias_sets.get(a).into_iter().flatten().copied());
            }
        }
        // Later copies, phis, and in-place updates propagate the reference.
        loop {
            let mut grew = false;
            for bb in &self.f().blocks {
                for phi in &bb.phis {
                    if phi.incoming.iter().any(|(_, v)| set.contains(v)) {
                        grew |= set.insert(phi.dst);
                    }
                }
                for inst in &bb.insts {
                    match &inst.kind {
                        InstKind::Copy { dst, src } if set.contains(src) => {
                            grew |= set.insert(*dst)
                        }
                        InstKind::BinOp {
                            dst,
                            lhs,
                            in_place: true,
                            ..
                        } if set.contains(lhs) => grew |= set.insert(*dst),
                        _ => {}
                    }
                }
            }
            if !grew {
                break;
            }
        }
        set
    }

    /// Why one use of an alias of `q` has no `deque` equivalent (`None`: it has one).
    fn non_deque_use(&self, u: VarId, site: UseSite, rewritten: (BlockId, usize)) -> Option<Text> {
        let f = self.f();
        let cx = self.cx();
        let idx_ok = |v: VarId| matches!(cx.shape.int_const(v), Some(0 | -1));
        match site {
            UseSite::Phi { .. } => None,
            UseSite::Term(b) => match &f.block(b).terminator {
                Terminator::Branch { .. } => None,
                _ => Some("it is returned or raised (callers would receive a `deque`)".into()),
            },
            UseSite::Inst(b, i) => {
                if (b, i) == rewritten {
                    return None;
                }
                let inst = &f.block(b).insts[i];
                let off = inst.span.start;
                match &inst.kind {
                    InstKind::Copy { .. } | InstKind::MakeIter { .. } => None,
                    InstKind::UnaryOp {
                        op: heki_ir::UnaryOpKind::Not,
                        ..
                    } => None,
                    // A `deque` matches a sequence pattern as a list does, with the same length,
                    // and neither is a mapping; `isinstance` tells the two apart.
                    InstKind::Const { dst, .. } => match f.pattern_test(*dst) {
                        Some(PatternTest::Shape { .. }) => None,
                        _ => Some(text![
                            "it is the subject of a class pattern (line ",
                            self.line(off),
                            "): `isinstance` tells a `deque` from a `list`"
                        ]),
                    },
                    InstKind::Compare {
                        op: CompareOpKind::In | CompareOpKind::NotIn,
                        rhs,
                        lhs,
                        ..
                    } if *rhs == u && *lhs != u => None,
                    InstKind::MethodCall {
                        recv,
                        method,
                        args,
                        kwargs,
                        star_from,
                        ..
                    } if *recv == u && kwargs.is_empty() && !args.contains(&u) => {
                        // `deque.pop()` takes no index: another `q.pop(0)` stays a `TypeError`
                        // unless its own fix is applied, which overlaps this one's.
                        let ok = match (method.as_str(), args.as_slice()) {
                            ("extend", [x]) if star_from.is_none() => {
                                return self.length_request_observed((b, i), *x, ".extend(...)");
                            }
                            ("append" | "count" | "index" | "remove", [_, ..]) => true,
                            ("clear" | "reverse", []) => true,
                            ("pop", []) => true,
                            ("insert", [c, _]) => cx.shape.int_const(*c) == Some(0),
                            _ => false,
                        };
                        (!ok).then(|| {
                            text![
                                format!("`.{method}(...)` has no `deque` equivalent here (line "),
                                self.line(off),
                                ")"
                            ]
                        })
                    }
                    InstKind::Call {
                        callee_var,
                        callee,
                        args,
                        kwargs,
                        ..
                    } if kwargs.is_empty() => {
                        let entry = cx
                            .builtin_callee(*callee_var, callee)
                            .and_then(|n| cx.kb.lookup(&format!("builtins.{n}")));
                        let ok = entry.is_some_and(|e| {
                            args.iter()
                                .enumerate()
                                .filter(|(_, a)| **a == u)
                                .all(|(k, _)| {
                                    e.param_effects
                                        .get(k)
                                        .or(e.param_effects.last())
                                        .is_some_and(reads_only)
                                })
                                && matches!(
                                    callee.as_str(),
                                    "len"
                                        | "list"
                                        | "tuple"
                                        | "set"
                                        | "iter"
                                        | "enumerate"
                                        | "reversed"
                                        | "bool"
                                )
                        });
                        (!ok).then(|| {
                            text![
                                format!("it is passed to `{callee}(...)` (line "),
                                self.line(off),
                                ")"
                            ]
                        })
                    }
                    InstKind::SubscriptLoad {
                        obj,
                        index,
                        is_slice: false,
                        ..
                    } if *obj == u && idx_ok(*index) => None,
                    InstKind::SubscriptStore {
                        obj, index, value, ..
                    } if *obj == u && *value != u && idx_ok(*index) => None,
                    InstKind::SubscriptDelete { obj, index, .. } if *obj == u && idx_ok(*index) => {
                        None
                    }
                    InstKind::BinOp {
                        op: BinOpKind::Add,
                        lhs,
                        rhs,
                        in_place: true,
                        ..
                    } if *lhs == u && *rhs != u => self.length_request_observed((b, i), *rhs, "+="),
                    InstKind::Convert { .. } | InstKind::Format { .. } => Some(text![
                        "it is formatted (line ",
                        self.line(off),
                        "): a `deque`'s text differs"
                    ]),
                    _ => Some(text![
                        "this use has no `deque` equivalent (line ",
                        self.line(off),
                        ")"
                    ]),
                }
            }
        }
    }

    /// `list(v)`, `lst.extend(v)`, and `lst += v` at `at` ask `v` for its length (`__len__`,
    /// else `__length_hint__`) before drawing its first item, and the `deque` forms never do:
    /// the request runs no user code only for a builtin container, a string, or a `range`.
    fn asks_length_quietly(&self, at: (BlockId, usize), v: VarId) -> bool {
        self.state(at)
            .is_some_and(|st| self.cx().iterates_without_user_code(&st, v))
    }

    /// Why the length request `op` at `at` makes of `x` can be observed (`None`: it cannot).
    fn length_request_observed(&self, at: (BlockId, usize), x: VarId, op: &str) -> Option<Text> {
        (!self.asks_length_quietly(at, x)).then(|| {
            text![format!("`{op}` asks {} for its length, which a `deque` does not: only a builtin container, string, or `range` answers without running code (line ", self.ck.name(x)), self.line(inst_at(self.f(), at).span.start), ")"]
        })
    }

    /// A derived reference (a `for` loop's iterator, `iter(q)`, ...) of `allocs` that is still
    /// live after one of their changes: a deque's iterators raise `RuntimeError` once it
    /// changes, a list's keep going.
    fn iterated_while_changed(&self, allocs: &[crate::AllocId]) -> Option<Text> {
        let f = self.f();
        let mut changes: Vec<(BlockId, usize)> = self
            .ck
            .mutations
            .iter()
            .filter(|(_, m)| m.iter().any(|a| allocs.contains(a)))
            .map(|(&at, _)| at)
            .collect();
        changes.sort_unstable();
        changes.into_iter().find_map(|(b, i)| {
            let st = self.state((b, i))?;
            let live = self.ck.live.live_after(f, b, i);
            // An iterator the change itself consumes (`q.extend(reversed(q))`) runs during it.
            let operands = f.block(b).insts[i].kind.operands();
            let d = allocs
                .iter()
                .flat_map(|a| st.derived_refs.get(a).into_iter().flatten())
                .find(|d| live.contains(**d) || operands.contains(d))?;
            Some(text![
                format!(
                    "{} still iterates it when it changes at line ",
                    self.ck.name(*d)
                ),
                self.line(f.block(b).insts[i].span.start),
                " (a `deque` raises `RuntimeError` there)"
            ])
        })
    }

    /// An iterator (or view) of `allocs` used for more than drawing its elements: a `deque`'s
    /// iterators have other types and `__reduce__` results than a list's.
    fn iterator_used_otherwise(&self, st: &FrameState, allocs: &[crate::AllocId]) -> Option<Text> {
        let f = self.f();
        let cx = self.cx();
        // Every state of the function: a derived reference made and used inside one block is
        // in no block's entry state.
        let mut derived: FxHashSet<VarId> = FxHashSet::default();
        let mut collect = |s: &FrameState| {
            for a in allocs {
                derived.extend(s.derived_refs.get(a).into_iter().flatten().copied());
            }
        };
        collect(st);
        for (b, entry) in cx.entered_blocks(self.an()) {
            let (out, _) = cx.transfer_block(b, entry, &mut collect, |_, _| {});
            collect(&out);
        }
        // A phi passes it on (the phi's own uses are checked too); a terminator returns,
        // raises, or tests it.
        let consumes = |d: VarId, site: &UseSite| match *site {
            UseSite::Phi { .. } | UseSite::Term(_) => matches!(site, UseSite::Phi { .. }),
            UseSite::Inst(b, i) => match &f.block(b).insts[i].kind {
                InstKind::IterNext { .. } | InstKind::MakeIter { .. } | InstKind::Copy { .. } => {
                    true
                }
                InstKind::Call {
                    dst,
                    callee_var,
                    callee,
                    args,
                    kwargs,
                    ..
                } => {
                    kwargs.iter().all(|(_, v)| *v != d)
                        && !(0..args.len()).any(|k| f.is_starred(*dst, k))
                        && cx.builtin_callee(*callee_var, callee).is_some_and(|n| {
                            matches!(
                                n,
                                "list"
                                    | "tuple"
                                    | "set"
                                    | "iter"
                                    | "enumerate"
                                    | "zip"
                                    | "map"
                                    | "filter"
                            )
                        })
                }
                _ => false,
            },
        };
        let mut sorted: Vec<VarId> = derived.into_iter().collect();
        sorted.sort_unstable();
        sorted.into_iter().find_map(|d| {
            cx.uses(d).iter().find(|u| !consumes(d, u))?;
            let made_at = cx.shape.inst(d).map_or(f.span, |i| i.span);
            Some(text![
                format!("{} (line ", self.ck.name(d)),
                self.line(made_at.start),
                ") is used for more than its elements: a `deque` iterator is another type"
            ])
        })
    }

    /// `q` is a non-empty list at `at`: `at` is in the body of a `while q:` loop that tests this
    /// very `q`, and nothing before `at` in that block changes it.
    fn non_empty_at(&self, at: (BlockId, usize), q: VarId, allocs: &[crate::AllocId]) -> bool {
        let f = self.f();
        let tested = self.cx().shape.innermost(at.0).is_some_and(|lp| {
            matches!(&f.block(lp.header).terminator,
                Terminator::Branch { cond, then_bb, .. } if *cond == q && *then_bb == at.0)
        });
        tested
            && !self
                .ck
                .mutations
                .iter()
                .any(|(&(b, i), m)| b == at.0 && i < at.1 && m.iter().any(|a| allocs.contains(a)))
    }

    /// `EvalOrderPreserved(release)`: when it is cleared or freed, a `list` releases the items
    /// it still holds from the last to the first and a `collections.deque` from the first to
    /// the last, so a finalizer or a weak-reference callback of an item sees the other order.
    /// An item enters the queue where it is created or through an instruction that uses one of
    /// `aliases`, and element kinds only grow until the queue is created again, so the kinds
    /// right after every such instruction cover every item the queue holds when it releases
    /// them.
    fn release_order(&self, name: &str, aliases: &FxHashSet<VarId>) -> ProofObligation {
        let cx = self.cx();
        let items = aliases
            .iter()
            .flat_map(|&u| cx.uses(u).iter().map(move |&site| (u, site)))
            .filter_map(|(u, site)| match site {
                UseSite::Inst(b, i) => Some((u, (b, i + 1))),
                UseSite::Term(_) | UseSite::Phi { .. } => None,
            })
            .try_fold(KindMask::EMPTY, |kinds, (u, after)| {
                let st = self.state(after)?;
                Some(kinds.union(cx.elems_of(&st, u)?))
            });
        let status = if only_scalars(items) {
            established(
                "every item is an `int` / `str` / `bytes` / `bool` / `float`: releasing one runs no finalizer",
            )
        } else {
            blocked(format!(
                "a `list` releases the items it still holds from the last to the first and a `collections.deque` from the first to the last, and an item of `{name}` that is not an `int` / `str` / `bytes` / `bool` / `float` may run a finalizer"
            ))
        };
        self.ck.ob(K::EvalOrderPreserved, "release", status)
    }

    fn front(
        &self,
        rule: OptRule,
        at: (BlockId, usize),
        q: VarId,
        form: Option<FrontForm>,
    ) -> Option<OptCandidate> {
        let f = self.f();
        let st = self.state(at)?;
        if st.exact_type(q).is_some_and(|k| k != List) {
            return None;
        }
        let lp = self.cx().shape.innermost(at.0)?;
        let inst = inst_at(f, at);
        let name = self.var(q);
        // The IR keeps the slice's bounds only when they are constants, and not its step:
        // `q[1:n]` and `q[1::2]` look like `q[1:]` there.
        if let Some(FrontForm::SliceRebind { .. }) = form
            && self
                .m
                .text(inst.span)
                .is_none_or(|t| !squash(t).ends_with("[1:]"))
        {
            return None;
        }
        let mut obs = self.base();
        obs.push(self.ck.exact_type(&name, &st, q, &[List]));
        obs.push(self.ck.unique(&name, &st, q));
        let allocs = st.allocs_of(q);
        let (init_sites, bad_alloc) = self.deque_init_sites(&allocs, at, lp, form);
        let aliases = self.alias_closure(&st, q);
        let mut bad_use = bad_alloc.clone();
        if bad_use.is_none() {
            'outer: for &u in &aliases {
                for &site in self.cx().uses(u) {
                    let rewritten_copy = match form {
                        Some(FrontForm::SliceRebind { copy }) => {
                            UseSite::Inst(copy.0, copy.1) == site
                        }
                        _ => false,
                    };
                    if rewritten_copy {
                        continue;
                    }
                    if let Some(why) = self.non_deque_use(u, site, at) {
                        bad_use = Some(text![format!("{} : ", self.ck.name(u)), why]);
                        break 'outer;
                    }
                }
            }
        }
        if bad_use.is_none() {
            bad_use = self
                .iterated_while_changed(&allocs)
                .or_else(|| self.iterator_used_otherwise(&st, &allocs));
        }
        // A type checker must accept every variable the deque reaches: its `list` annotations
        // become `deque` ones, and one that cannot be rewritten, or a binding of the variable
        // to another object, blocks the fix.
        let mut type_edits = Vec::new();
        if bad_use.is_none() {
            let slice = matches!(form, Some(FrontForm::SliceRebind { .. })).then_some(at);
            match self.declared_type_edits(&init_sites, slice, &aliases) {
                Ok(edits) => type_edits = edits,
                Err(why) => bad_use = Some(why),
            }
        }
        if bad_use.is_none()
            && matches!(form, Some(FrontForm::SliceRebind { .. }))
            && !self.non_empty_at(at, q, &allocs)
        {
            bad_use = Some(format!(
                "`{name}[1:]` of an empty list is `[]`, but `{name}.popleft()` raises `IndexError`: only `while {name}:` right before it proves `{name}` non-empty"
            ).into());
        }
        obs.push(self.ck.ob(
            K::DequeEquivalentOps,
            &name,
            match &bad_use {
                Some(why) => blocked(why.clone()),
                None => established("every use has a `collections.deque` equivalent"),
            },
        ));
        obs.push(self.release_order(&name, &aliases));
        if let Some(FrontForm::SliceRebind { .. }) = form {
            let dst = inst.kind.dst()?;
            obs.push(self.ck.exclusive_access(&name, &st, q, at, &[dst], true));
            obs.push(
                self.ck
                    .exception_state_safe(&name, &st, q, at.0, &name, &[dst]),
            );
        }
        let edits = self
            .front_edits(at, &name, form, &init_sites, type_edits)
            .unwrap_or_default();
        let popleft = || format!("use `collections.deque` and `{name}.popleft()`");
        let (msg, help, span) = match form {
            Some(FrontForm::SliceRebind { copy }) => (
                format!(
                    "`{name} = {name}[1:]` copies the rest of the list each time it runs in the loop"
                ),
                popleft(),
                self.assignment_span(copy, inst.span).unwrap_or(inst.span),
            ),
            Some(FrontForm::DelIndex) => (
                format!(
                    "`del {name}[0]` moves every remaining element each time it runs in the loop"
                ),
                popleft(),
                inst.span,
            ),
            Some(FrontForm::PopCall) => (
                format!(
                    "`{name}.pop(0)` moves every remaining element each time it runs in the loop"
                ),
                popleft(),
                inst.span,
            ),
            None => (
                format!(
                    "`{name}.insert(0, ...)` moves every element each time it runs in the loop"
                ),
                format!("use `collections.deque` and `{name}.appendleft(...)`"),
                inst.span,
            ),
        };
        let evidence = self.exact_evidence(&st, q, &[List]);
        // A list rebuilt in every iteration pays for its front operations once per build; a
        // small display that the loop only drains never holds more than its items.
        let not_profitable = self
            .small_note(&name, q)
            .or_else(|| {
                (!self.ix.lives_across(lp, q))
                    .then(|| format!("`{name}` is rebuilt in every iteration of the loop"))
            })
            .or_else(|| loop_bound_note(lp));
        Some(self.candidate(
            rule,
            Some(lp),
            span,
            name.clone(),
            msg,
            help,
            obs,
            not_profitable,
            evidence,
            edits,
        ))
    }

    /// Every allocation of `q` (`allocs`) must be a display / `list(...)` outside the loop
    /// (rewritten to a deque) or the slice this candidate replaces: the displays and calls to
    /// rewrite, and why an allocation is neither (the last such one).
    fn deque_init_sites(
        &self,
        allocs: &[crate::AllocId],
        at: (BlockId, usize),
        lp: &NaturalLoop,
        form: Option<FrontForm>,
    ) -> (Vec<(BlockId, usize)>, Option<Text>) {
        let f = self.f();
        let mut init_sites = Vec::new();
        let mut bad_alloc = None;
        for a in allocs {
            let loc = self.cx().site_location(*a);
            let ai = inst_at(f, loc);
            let rewritten_slice = matches!(form, Some(FrontForm::SliceRebind { .. })) && loc == at;
            let (init, unpacks) = match &ai.kind {
                // A display or a comprehension. A starred target or pattern (`first, *rest =
                // xs`) makes a list too, with no expression to turn into a deque.
                InstKind::AllocBuiltin { kind: List, .. } => (
                    true,
                    self.m.text(ai.span).is_none_or(|t| !t.starts_with('[')),
                ),
                InstKind::Call {
                    dst,
                    callee_var,
                    callee,
                    args,
                    kwargs,
                    ..
                } => (
                    self.cx().builtin_callee(*callee_var, callee) == Some("list"),
                    !kwargs.is_empty() || (0..args.len()).any(|i| f.is_starred(*dst, i)),
                ),
                _ => (false, false),
            };
            if init && !unpacks && !self.cx().shape.in_body(lp, loc.0) {
                init_sites.push(loc);
            } else if init && unpacks {
                bad_alloc = Some(match ai.kind {
                    InstKind::AllocBuiltin { .. } => text![
                        "the list is made by unpacking (line ",
                        self.line(ai.span.start),
                        "): there is no display to turn into a `deque`"
                    ],
                    _ => text![
                        "`list(...)` with `*` / `**` arguments (line ",
                        self.line(ai.span.start),
                        ") has no `deque` equivalent: `deque` reads a second argument as `maxlen`"
                    ],
                });
            } else if !rewritten_slice {
                bad_alloc = Some(text![
                    "it is also created at line ",
                    self.line(ai.span.start)
                ]);
            }
        }
        (init_sites, bad_alloc)
    }

    /// The edits turning the annotations of the deque's variables into `deque` ones: the
    /// annotation of an initializing assignment (`q: list[int] = []`) is rewritten; one that is
    /// not `list` / `list[...]` / `List[...]`, another annotated declaration of a variable
    /// that may hold the deque (a parameter, a bare `q: list[int]`), or a binding of such a
    /// variable to another object ([`Self::binding_to_other_object`]) blocks the fix.
    fn declared_type_edits(
        &self,
        init_sites: &[(BlockId, usize)],
        slice: Option<(BlockId, usize)>,
        aliases: &FxHashSet<VarId>,
    ) -> Result<Vec<TextEdit>, Text> {
        let f = self.f();
        let spelling = self
            .m
            .deque
            .as_ref()
            .map_or("collections.deque", |d| d.spelling.as_str());
        let mut edits = Vec::new();
        let mut handled: Vec<u32> = Vec::new();
        // Every init site is a display or a `list(...)` call (`front`): it defines a value.
        let inits = init_sites
            .iter()
            .filter_map(|&s| Some((inst_at(f, s), inst_at(f, s).kind.dst()?)));
        for (init, value) in inits {
            // The assignment binding it (`q: list[int] = []`), not a phi of a conditional.
            let binding = self
                .cx()
                .uses(value)
                .iter()
                .find_map(|u| match *u {
                    UseSite::Inst(b, i) => Some(&f.block(b).insts[i]),
                    _ => None,
                })
                .filter(|inst| {
                    matches!(&inst.kind, InstKind::Copy { dst, src }
                        if *src == value && f.var_name(*dst).is_some_and(is_identifier))
                });
            let Some(target) = binding.map(|inst| inst.span) else {
                continue;
            };
            let between = self
                .m
                .text(Span {
                    start: target.end,
                    end: init.span.start,
                })
                .unwrap_or_default();
            let trimmed = between.trim();
            let Some(inner) = trimmed.strip_prefix(':').and_then(|t| t.strip_suffix('=')) else {
                continue;
            };
            let ann = inner.trim();
            let ann_start = target.end + between.find(ann).unwrap_or(0) as u32;
            let Some(rewritten) = deque_annotation(ann, spelling, &|part| self.m.copied(part))
            else {
                return Err(text![
                    "its annotation `",
                    self.m.copied(ann),
                    "` (line ",
                    self.line(ann_start),
                    ") would not accept a `collections.deque`; rewrite it by hand"
                ]);
            };
            handled.push(target.start);
            edits.push(TextEdit {
                span: Span {
                    start: ann_start,
                    end: ann_start + ann.len() as u32,
                },
                replacement: rewritten,
            });
        }
        let mut names: Vec<&str> = aliases
            .iter()
            .filter_map(|v| f.var_name(*v))
            .filter(|n| is_identifier(n))
            .collect();
        names.sort_unstable();
        names.dedup();
        let text = self.m.text(f.span).unwrap_or_default();
        for &name in &names {
            if let Some(off) = annotated_declarations(text, name)
                .map(|o| f.span.start + o)
                .find(|o| !handled.contains(o))
            {
                return Err(text![
                    format!("`{name}` is declared with an annotation at line "),
                    self.line(off),
                    "; rewrite it by hand"
                ]);
            }
        }
        match self.binding_to_other_object(&names, init_sites, slice) {
            Some(why) => Err(why),
            None => Ok(edits),
        }
    }

    /// Why a variable named in `names` is also bound to an object the rewrite leaves alone: a
    /// parameter, or an assignment of another value (`s = [...]` next to `s = q`). A type
    /// checker gives an unannotated variable one type from its bindings (mypy from the first
    /// one), which the deque and the other object need not share.
    ///
    /// Every object such a variable may hold must be made at one of `init_sites`, or be the
    /// `q[1:]` at `slice`, which the fix replaces by keeping the deque (`q.popleft()`).
    fn binding_to_other_object(
        &self,
        names: &[&'a str],
        init_sites: &[(BlockId, usize)],
        slice: Option<(BlockId, usize)>,
    ) -> Option<Text> {
        let deque = |o: &Origin| match *o {
            Origin::Made(b, i) => init_sites.contains(&(b, i)) || slice == Some((b, i)),
            Origin::Param(_) => false,
        };
        names.iter().find_map(|&name| {
            self.origins_of_name(name)
                .map(|origins| {
                    let (&origin, &Min(value)) = origins.iter().find(|(o, _)| !deque(o))?;
                    Some(self.other_object(name, origin, value))
                })
                // A walk past its budget establishes nothing.
                .open_means(Some(BINDINGS_PAST_BUDGET.into()))
        })
    }

    /// Why `name` may not hold the deque: its value `value` may hold an object `origin` makes.
    fn other_object(&self, name: &str, origin: Origin, value: VarId) -> Text {
        let f = self.f();
        match origin {
            Origin::Param(p) if f.var_name(p) == Some(name) => text![
                format!("`{name}` is a parameter (line "),
                self.line(f.span.start),
                format!(
                    "): a type checker gives `{name}` its parameter type, which the `collections.deque` may not match; rewrite it by hand"
                )
            ],
            _ => {
                // The statement binding `value`, or where the object is made when a phi binds it.
                let made = match origin {
                    Origin::Made(b, i) => inst_at(f, (b, i)).span,
                    Origin::Param(_) => f.span,
                };
                let at = self.cx().shape.inst(value).map_or(made, |i| i.span);
                text![
                    format!("`{name}` is also bound to another object at line "),
                    self.line(at.start),
                    format!(
                        ": a type checker gives `{name}` one type, which the `collections.deque` may not match; rewrite it by hand"
                    )
                ]
            }
        }
    }

    /// Each origin of the objects the variable `name` may hold, with the first of its values
    /// that may hold one ([`BindingOrigins`]).
    fn origins_of_name(&self, name: &'a str) -> Answer<Rc<JoinMap<Origin, Min<VarId>>>> {
        let f = self.f();
        let shape = &self.cx().shape;
        let b = &self.bindings;
        let budget = b
            .budget
            .get_or_init(|| Budget::of_function("OPT120/OPT121 deque bindings", f));
        let values = b.values.get_or_init(|| {
            let mut values: FxHashMap<&'a str, Vec<VarId>> = FxHashMap::default();
            for (i, n) in f.var_names.iter().enumerate() {
                if let Some(n) = n {
                    values.entry(n.as_str()).or_default().push(VarId(i as u32));
                }
            }
            values
        });
        let own = |v: VarId| match shape.def(v) {
            // `LoadName` is the name before its first binding, or after `del`: no object.
            Def::Inst(b, i) => {
                let inst = &f.block(b).insts[i as usize];
                let holds_made =
                    passed_on(inst).is_none() && !matches!(inst.kind, InstKind::LoadName { .. });
                holds_made
                    .then_some(Origin::Made(b, i as usize))
                    .into_iter()
                    .collect()
            }
            Def::Param => KeySet::from_iter([Origin::Param(v)]),
            // A phi holds what its inputs hold; a phi the builder found trivial is read nowhere.
            Def::Phi(..) | Def::None => KeySet::new(),
        };
        let next = |v: VarId, out: &mut Vec<VarId>| match shape.def(v) {
            Def::Phi(b, i) => {
                let phi = &f.block(b).phis[i as usize];
                out.extend(phi.incoming.iter().map(|(_, src)| *src));
            }
            _ => out.extend(shape.inst(v).and_then(passed_on)),
        };
        b.of_name.ask(budget, name, || {
            let mut origins = JoinMap::new();
            for &v in values.get(name).into_iter().flatten() {
                // Past the budget the memo answers open, whatever this joins, so an open answer
                // for one value adds no origin.
                let of_value = b
                    .of_value
                    .ask(budget, v, own, next)
                    .open_means(Rc::default());
                for &o in of_value.iter() {
                    origins.insert(o, Min(v));
                }
            }
            Rc::new(origins)
        })
    }

    fn front_edits(
        &self,
        at: (BlockId, usize),
        name: &str,
        form: Option<FrontForm>,
        init_sites: &[(BlockId, usize)],
        type_edits: Vec<TextEdit>,
    ) -> Option<Vec<TextEdit>> {
        let f = self.f();
        let deque = self.m.deque.as_ref()?;
        // The spelling must reach the module's import from inside this function.
        if self
            .m
            .binds_locally(f, deque.spelling.split('.').next().unwrap_or_default())
        {
            return None;
        }
        // A `list(...)` call is an init site only when `list` is the real builtin (`front`).
        let inst = inst_at(f, at);
        let mut edits = Vec::new();
        if let Some((span, text)) = &deque.import {
            edits.push(TextEdit {
                span: *span,
                replacement: text.as_str().into(),
            });
        }
        for &s in init_sites {
            let ii = inst_at(f, s);
            let text = self.m.text(ii.span)?;
            // An argument whose length request can be observed keeps its `list(...)`.
            let wrapped = match &ii.kind {
                InstKind::Call { args, .. } if args.is_empty() => {
                    format!("{}()", deque.spelling).into()
                }
                InstKind::Call { args, .. }
                    if args.iter().all(|a| self.asks_length_quietly(s, *a)) =>
                {
                    let inner = text.trim_start().strip_prefix("list")?.trim_start();
                    text![&deque.spelling, self.m.copied(inner)]
                }
                _ => text![format!("{}(", deque.spelling), self.m.copied(text), ")"],
            };
            edits.push(TextEdit {
                span: ii.span,
                replacement: wrapped,
            });
        }
        let text = self.m.text(inst.span)?;
        let site_edit = match form {
            Some(FrontForm::PopCall) => {
                (squash(text) == format!("{name}.pop(0)")).then(|| TextEdit {
                    span: inst.span,
                    replacement: format!("{name}.popleft()").into(),
                })?
            }
            Some(FrontForm::DelIndex) => {
                let ls = line_start(self.m.source, inst.span.start);
                let head = slice(self.m.source, ls, inst.span.start)?;
                let del_at = head.rfind("del")? as u32 + ls;
                let between = slice(self.m.source, del_at + 3, inst.span.start)?;
                (squash(text) == format!("{name}[0]")
                    && between.trim().is_empty()
                    && starts_statement(self.m.source, del_at)
                    && ends_statement(self.m.source, inst.span.end))
                .then(|| TextEdit {
                    span: Span {
                        start: del_at,
                        end: inst.span.end,
                    },
                    replacement: format!("{name}.popleft()").into(),
                })?
            }
            Some(FrontForm::SliceRebind { copy }) => {
                let stmt = self.assignment_span(copy, inst.span)?;
                (squash(text) == format!("{name}[1:]")).then(|| TextEdit {
                    span: stmt,
                    replacement: format!("{name}.popleft()").into(),
                })?
            }
            None => {
                let rest = squash(text);
                let prefix = format!("{name}.insert(0,");
                if !rest.starts_with(&prefix) {
                    return None;
                }
                let open = text.find('(')?;
                let after_paren = &text[open + 1..text.len().checked_sub(1)?];
                let value = strip_token(strip_token(after_paren, "0")?, ",")?;
                TextEdit {
                    span: inst.span,
                    replacement: text![
                        format!("{name}.appendleft("),
                        self.m.copied(trim_element(value)),
                        ")"
                    ],
                }
            }
        };
        edits.push(site_edit);
        edits.extend(type_edits);
        Some(edits)
    }
}

/// The variable a chain of copies of `v` starts from (`out = self` gives `self`), through the
/// `Copy` definitions of `copies`.
fn copy_root(copies: &rustc_hash::FxHashMap<VarId, VarId>, mut v: VarId) -> VarId {
    for _ in 0..copies.len() {
        match copies.get(&v) {
            Some(&src) => v = src,
            None => break,
        }
    }
    v
}

fn copies_of(f: &IrFunction) -> rustc_hash::FxHashMap<VarId, VarId> {
    f.blocks
        .iter()
        .flat_map(|b| &b.insts)
        .filter_map(|i| match i.kind {
            InstKind::Copy { dst, src } => Some((dst, src)),
            _ => None,
        })
        .collect()
}

/// `(attribute, kind)` of every `<receiver>.attribute = value` in `f` on a copy of `receiver`:
/// the exact `str` / `bytes` / `tuple` of a literal value, `None` for any other value. The
/// update `<receiver>.attribute += ...` itself is skipped.
fn attribute_stores(
    f: &IrFunction,
    receiver: VarId,
) -> impl Iterator<Item = (&str, Option<BuiltinKind>)> {
    let copies = copies_of(f);
    let defs: rustc_hash::FxHashMap<VarId, &Inst> = f
        .blocks
        .iter()
        .flat_map(|b| &b.insts)
        .filter_map(|i| Some((i.kind.dst()?, i)))
        .collect();
    let def = move |v: VarId| defs.get(&v).copied();
    f.blocks
        .iter()
        .flat_map(|b| &b.insts)
        .filter_map(move |i| match &i.kind {
            InstKind::AttrStore { obj, attr, value } if copy_root(&copies, *obj) == receiver => {
                let kind = match def(*value).map(|d| &d.kind) {
                    Some(InstKind::BinOp {
                        in_place: true,
                        lhs,
                        ..
                    }) if def(*lhs).is_some_and(
                        |l| matches!(&l.kind, InstKind::AttrLoad { attr: a, .. } if a == attr),
                    ) =>
                    {
                        return None;
                    }
                    Some(InstKind::Const {
                        literal: heki_ir::ConstLiteral::Str(_),
                        ..
                    }) => Some(Str),
                    Some(InstKind::Const {
                        literal: heki_ir::ConstLiteral::Bytes,
                        ..
                    }) => Some(Bytes),
                    Some(InstKind::AllocBuiltin { kind: Tuple, .. }) => Some(Tuple),
                    _ => None,
                };
                Some((attr.as_str(), kind))
            }
            _ => None,
        })
}

/// The kind all of `kinds` are, when there is at least one and they agree.
fn same_kind(mut kinds: impl Iterator<Item = Option<BuiltinKind>>) -> Option<BuiltinKind> {
    let first = kinds.next()??;
    kinds.all(|k| k == Some(first)).then_some(first)
}

/// `list[T]` / `list` / `List[T]` / `typing.List[T]` (also quoted) spelled with `spelling`
/// (`collections.deque[T]`), the parts it keeps copied by `copied`; `None` for any other
/// annotation (a union, `Sequence[T]`, ...).
fn deque_annotation(ann: &str, spelling: &str, copied: &dyn Fn(&str) -> Piece) -> Option<Text> {
    let t = ann.trim();
    for q in ['"', '\''] {
        if let Some(inner) = t.strip_prefix(q).and_then(|i| i.strip_suffix(q)) {
            let (open, close) = (&t[..q.len_utf8()], &t[t.len() - q.len_utf8()..]);
            return deque_annotation(inner, spelling, copied).map(|d| {
                let mut text = Text::from(copied(open));
                text.append(d);
                text.push(copied(close));
                text
            });
        }
    }
    let (head, args) = match t.find('[') {
        Some(i) => (t[..i].trim_end(), Some(&t[i..])),
        None => (t, None),
    };
    let is_list = head == "list" || head == "List" || head.ends_with(".List");
    if !is_list {
        return None;
    }
    match args {
        None => Some(spelling.into()),
        Some(a) if a.ends_with(']') && closes_at_end(a) => Some(text![spelling, copied(a)]),
        Some(_) => None,
    }
}

/// `[...]` whose first bracket closes at its last character.
fn closes_at_end(text: &str) -> bool {
    let mut depth = 0i32;
    let close = text.char_indices().find_map(|(i, c)| {
        depth += i32::from(c == '[') - i32::from(c == ']');
        (depth == 0).then_some(i + c.len_utf8())
    });
    close == Some(text.len())
}

/// Offsets (in `text`) of annotated declarations of `name`: `name:` (not `name :=`) where a
/// statement or a parameter can start: after indentation, `;`, `(`, `,`, or `*`.
fn annotated_declarations<'t>(text: &'t str, name: &'t str) -> impl Iterator<Item = u32> + 't {
    text.match_indices(name).filter_map(move |(i, _)| {
        let before = text[..i].trim_end_matches([' ', '\t']);
        let starts = before.is_empty() || before.ends_with(['\n', '\r', ';', '(', ',', '*']);
        let word_start = text[..i]
            .chars()
            .next_back()
            .is_none_or(|c| !(c.is_alphanumeric() || c == '_'));
        let after = text[i + name.len()..].trim_start_matches([' ', '\t']);
        (starts && word_start && after.starts_with(':') && !after.starts_with(":="))
            .then_some(i as u32)
    })
}
