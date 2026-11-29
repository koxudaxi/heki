//! `EFF202` (`path-boundary-violation`, contract, experimental): a function of a
//! `path-boundaries` contract's scopes reads, copies, or lists (`forbid`) a file or directory
//! whose path is built from a constant path below one of the contract's `roots`.
//!
//! The calls are the catalogued ones with a `path_access` (the operation and the argument naming
//! the path); `open` and `Path.open` read only in a mode that reads. The path is the argument's
//! symbolic path ([`heki_effect::resolver::SymPaths`]), placed relative to the project root: a
//! module's `__file__` is its file, a module constant has the path its module built
//! (`ModuleDecls::path_constants`, through imports). A path at or below a root is reported, the
//! result of a `sanitizers` function only when it is listed, and a path heki cannot place (a
//! parameter, another call's result, a path relative to the working directory, an unknown segment
//! before the root is reached) only under `unresolved = "report"`. A segment heki does not know
//! after the root (`EXPECTED / name`) is taken as a relative name: the report is heuristic.

use super::names_function;
use crate::mut_rules::{CallInst, Overrides, contract_places, reports_unresolved};
use crate::{CheckContext, ModuleUnit, RuleConfigError, eff_rules::scope_entries};
use heki_diagnostics::Diagnostic;
use heki_effect::resolver::{PathBase, PathReads, PathSegment, SymPath, SymPaths};
use heki_effect::{Callee, FuncKey, TypeCtx, Val};
use heki_env::PathBoundaryRule;
use heki_ir::walk::{Budget, FnShape};
use heki_ir::{ConstLiteral, InstKind, IrFunction, VarId};
use heki_kb::{ArgSlot, PathOp};
use rustc_hash::FxHashMap;

const CODE: &str = "EFF202";

/// The `forbid` tokens.
pub(crate) const PATH_OPERATIONS: &[&str] = &["read", "copy", "list"];

/// One parsed `[[tool.heki.path-boundaries]]` contract.
struct Boundary<'r> {
    index: usize,
    rule: &'r PathBoundaryRule,
    /// Each root's names, relative to the project root.
    roots: Vec<Vec<String>>,
    scopes: Vec<crate::mut_rules::FunctionMatcher>,
    exempt_scopes: Vec<crate::mut_rules::FunctionMatcher>,
    sanitizers: Vec<crate::mut_rules::FunctionMatcher>,
    forbid: Vec<PathOp>,
    report_unresolved: bool,
}

/// The declared path boundaries, parsed once for the run.
pub(crate) struct PathBoundaries<'r> {
    boundaries: Vec<Boundary<'r>>,
}

impl<'r> PathBoundaries<'r> {
    pub(crate) fn new(cx: &CheckContext<'r>) -> Result<Self, RuleConfigError> {
        let mut boundaries = Vec::new();
        if !cx.selection.is_enabled(CODE) {
            return Ok(Self { boundaries });
        }
        for (index, rule) in cx.config.path_boundaries.iter().enumerate() {
            let entry_error = |key, value: &str, expected| RuleConfigError::PathBoundaryEntry {
                contract: rule.name.clone(),
                key,
                value: value.to_owned(),
                expected,
            };
            let forbid = (rule.forbid.iter())
                .map(|t| match t.as_str() {
                    "read" => Ok(PathOp::Read),
                    "copy" => Ok(PathOp::Copy),
                    "list" => Ok(PathOp::List),
                    _ => Err(entry_error("forbid", t, "`read`, `copy`, or `list`")),
                })
                .collect::<Result<Vec<_>, _>>()?;
            let roots = (rule.roots.iter())
                .map(|r| {
                    root_names(r).ok_or_else(|| {
                        entry_error("roots", r, "a directory relative to the project root")
                    })
                })
                .collect::<Result<Vec<_>, _>>()?;
            let places = |texts: &[String], context| scope_entries(texts, context, Overrides::Off);
            boundaries.push(Boundary {
                index,
                rule,
                roots,
                scopes: places(&rule.scopes, "path-boundaries.scopes")?,
                exempt_scopes: places(&rule.exempt_scopes, "path-boundaries.exempt-scopes")?,
                sanitizers: places(&rule.sanitizers, "path-boundaries.sanitizers")?,
                forbid,
                report_unresolved: reports_unresolved(
                    rule.unresolved.as_deref(),
                    "path-boundaries",
                    &rule.name,
                )?,
            });
        }
        Ok(Self { boundaries })
    }
}

/// The names of a root (`tests/data/expected`), or `None` for one that is not a directory below
/// the project root.
fn root_names(root: &str) -> Option<Vec<String>> {
    let names: Vec<String> = (root.split('/'))
        .filter(|n| !n.is_empty() && *n != ".")
        .map(str::to_owned)
        .collect();
    let valid = !root.starts_with('/')
        && !names.is_empty()
        && names.iter().all(|n| n != ".." && !n.contains('\\'));
    valid.then_some(names)
}

impl Boundary<'_> {
    fn in_scope(&self, key: &FuncKey) -> bool {
        let named = |entries: &[crate::mut_rules::FunctionMatcher]| {
            if key.qualname == "<module>" {
                let fqn = key.fqn();
                entries.iter().any(|p| {
                    p.whole().names_module_bodies() && p.whole().names_within(&fqn, &key.qualname)
                })
            } else {
                names_function(entries, key)
            }
        };
        named(&self.scopes) && !named(&self.exempt_scopes)
    }
}

/// Where a path lies, relative to the project root.
enum Place {
    /// At or below the root (by its place in `roots`).
    Below(usize),
    /// A sanitizer's result.
    Sanitized,
    /// Outside every root.
    Outside,
    /// heki cannot tell.
    Unknown,
}

pub(super) fn run(
    cx: &CheckContext<'_>,
    paths: &PathBoundaries<'_>,
    unit: &ModuleUnit<'_>,
    out: &mut Vec<Diagnostic>,
) {
    if paths.boundaries.is_empty() || !cx.enabled(CODE, unit) {
        return;
    }
    let tcx = TypeCtx::new(&unit.input, cx.decls, cx.kb);
    for f in &unit.input.ir.functions {
        if f.is_class_body {
            continue;
        }
        let key = CheckContext::key(unit, f);
        let boundaries: Vec<&Boundary<'_>> = (paths.boundaries.iter())
            .filter(|b| b.in_scope(&key))
            .collect();
        if !boundaries.is_empty() {
            check_function(cx, &tcx, unit, f, &key, &boundaries, out);
        }
    }
}

fn check_function(
    cx: &CheckContext<'_>,
    tcx: &TypeCtx<'_>,
    unit: &ModuleUnit<'_>,
    f: &IrFunction,
    key: &FuncKey,
    boundaries: &[&Boundary<'_>],
    out: &mut Vec<Diagnostic>,
) {
    let shape = FnShape::new(f);
    let types = tcx.infer(f);
    let phis: FxHashMap<VarId, Vec<VarId>> = (f.blocks.iter())
        .flat_map(|b| &b.phis)
        .map(|p| (p.dst, p.incoming.iter().map(|(_, v)| *v).collect()))
        .collect();
    let name_of = |v: VarId| match types.get(&v)? {
        Val::Ref(fqn) => Some(fqn.clone()),
        _ => None,
    };
    let def = |v| shape.inst(v);
    let constant = |inst: &heki_ir::Inst| tcx.read_path_constant(inst, &name_of);
    let text = |inst: &heki_ir::Inst| tcx.text_constant(inst, &name_of);
    let phi_inputs = |v: VarId, next: &mut Vec<VarId>| match phis.get(&v) {
        Some(inputs) => {
            next.extend(inputs);
            true
        }
        None => false,
    };
    let reads = PathReads {
        module: &unit.input.module_name,
        constant: &constant,
        text: &text,
        phi_inputs: &phi_inputs,
    };
    let budget = Budget::of_function("EFF202 path boundaries", f);
    let paths = SymPaths::new(&def, &name_of, &reads, &budget);
    let mut found = Vec::new();
    for inst in f.blocks.iter().flat_map(|b| &b.insts) {
        let Some(call) = CallInst::of(&inst.kind) else {
            continue;
        };
        let Callee::External(symbol) = call.callee(tcx, &types) else {
            continue;
        };
        let Some(entry) = cx.kb.lookup(&symbol) else {
            continue;
        };
        let Some(access) = entry.path_access.as_deref() else {
            continue;
        };
        let at = |slot: &ArgSlot| argument(&call, slot);
        let path_var = if access.path == ArgSlot::default() {
            call.recv.map(|(r, _)| r)
        } else {
            at(&access.path)
        };
        let Some(path_var) = path_var else { continue };
        let reads_file = match &entry.file_object {
            Some(file) => mode_reads(&def, at(&file.mode)),
            None => Some(true),
        };
        if reads_file == Some(false) {
            continue;
        }
        // Open only past the budget, whose function gets no finding (below).
        let path = paths.of(path_var).open_means(SymPath::UNKNOWN);
        for b in boundaries.iter().filter(|b| b.forbid.contains(&access.op)) {
            // An `open` below a root in a mode heki cannot read may read it.
            let place = match (reads_file, place(cx, b, &path)) {
                (None, Place::Below(_)) => Place::Unknown,
                (_, placed) => placed,
            };
            let api = entry.api.clone().unwrap_or_else(|| symbol.clone());
            report(
                cx,
                unit,
                key,
                (inst.span, api, access.op),
                b,
                &path,
                &place,
                &mut found,
            );
        }
    }
    if !budget.spent() {
        out.append(&mut found);
    }
}

/// The argument a call passes for `slot`: at its position, or by its keyword.
fn argument(call: &CallInst<'_>, slot: &ArgSlot) -> Option<VarId> {
    let keyword = slot.param.as_deref().and_then(|p| {
        (call.kwargs.iter())
            .find(|(k, _)| k.as_deref() == Some(p))
            .map(|(_, v)| *v)
    });
    keyword.or_else(|| call.args.get(usize::from(slot.arg?)).copied())
}

/// Whether an `open` of the mode `mode` reads: its default `r`, or a mode with `r` or `+`;
/// `None` for a mode heki does not know.
fn mode_reads<'i>(
    def: &impl Fn(VarId) -> Option<&'i heki_ir::Inst>,
    mode: Option<VarId>,
) -> Option<bool> {
    let Some(mode) = mode else { return Some(true) };
    match &def(mode)?.kind {
        InstKind::Const {
            literal: ConstLiteral::Str(text),
            ..
        } => Some(text.contains('r') || text.contains('+')),
        _ => None,
    }
}

/// Where `path` lies for the boundary `b`.
fn place(cx: &CheckContext<'_>, b: &Boundary<'_>, path: &SymPath) -> Place {
    let start: Vec<Option<String>> = match &path.base {
        PathBase::ModuleFile(module) => {
            let module_body = FuncKey {
                module: module.clone(),
                qualname: "<module>".to_owned(),
            };
            // A module whose file heki does not find is one name it does not know: no root is
            // placed against it.
            let file = cx.index.file_of(&module_body).map(|f| cx.rel_path(f));
            let names = file.as_deref().unwrap_or_default().split('/');
            (names.map(|n| file.is_some().then(|| n.to_owned()))).collect()
        }
        PathBase::Result(fqn) if sanitizes(cx, b, fqn) => return Place::Sanitized,
        // A path from the file system's root is not placed against the project's.
        PathBase::Absolute => return Place::Outside,
        _ => return Place::Unknown,
    };
    let mut names = start;
    for segment in &path.segments {
        match segment {
            PathSegment::Name(n) => names.push(Some(n.clone())),
            PathSegment::Unknown => names.push(None),
            PathSegment::Parent => match names.pop() {
                Some(Some(_)) => {}
                // The parent of an unknown segment, or of the project root.
                Some(None) => return Place::Unknown,
                None => return Place::Outside,
            },
        }
    }
    let mut unknown = false;
    for (i, root) in b.roots.iter().enumerate() {
        let mut matched = true;
        for (k, name) in root.iter().enumerate() {
            match names.get(k) {
                Some(Some(n)) if n == name => {}
                Some(None) => {
                    unknown = true;
                    matched = false;
                    break;
                }
                _ => {
                    matched = false;
                    break;
                }
            }
        }
        if matched {
            return Place::Below(i);
        }
    }
    if unknown {
        Place::Unknown
    } else {
        Place::Outside
    }
}

/// Whether a `sanitizers` entry names the project function `fqn`.
fn sanitizes(cx: &CheckContext<'_>, b: &Boundary<'_>, fqn: &str) -> bool {
    let mut cut = fqn.len();
    while let Some(dot) = fqn[..cut].rfind('.') {
        let (module, qualname) = (&fqn[..dot], &fqn[dot + 1..]);
        if cx.index.module_decls(module).is_some() {
            let key = FuncKey {
                module: module.to_owned(),
                qualname: qualname.to_owned(),
            };
            return names_function(&b.sanitizers, &key);
        }
        cut = dot;
    }
    false
}

/// The text of a path for a report: its names relative to its base, `*` for one heki does not
/// know.
fn shown(path: &SymPath) -> String {
    let base = match &path.base {
        PathBase::ModuleFile(m) => format!("the file of `{m}`"),
        PathBase::Result(f) => format!("the result of `{f}`"),
        _ => "a path heki cannot place".to_owned(),
    };
    let names: Vec<&str> = (path.segments.iter())
        .map(|s| match s {
            PathSegment::Name(n) => n.as_str(),
            PathSegment::Parent => "..",
            PathSegment::Unknown => "*",
        })
        .collect();
    if names.is_empty() {
        base
    } else {
        format!("{base} / `{}`", names.join("/"))
    }
}

#[allow(clippy::too_many_arguments)]
fn report(
    cx: &CheckContext<'_>,
    unit: &ModuleUnit<'_>,
    key: &FuncKey,
    (span, api, op): (heki_ast::Span, String, PathOp),
    b: &Boundary<'_>,
    path: &SymPath,
    place: &Place,
    out: &mut Vec<Diagnostic>,
) {
    let verb = match op {
        PathOp::Read => "reads",
        PathOp::Copy => "copies",
        PathOp::List => "lists",
    };
    let label = heki_env::contract_label("path-boundaries", b.index, &b.rule.name);
    let (message, help) = match place {
        Place::Below(i) => (
            format!(
                "`{api}` {verb} a path below the root `{}` of the path boundary {label} ({})",
                b.rule.roots[*i],
                shown(path)
            ),
            "the boundary forbids this operation below its roots: use a function its `sanitizers` \
             names, or move the call out of its scopes",
        ),
        Place::Sanitized if op == PathOp::List => (
            format!(
                "`{api}` lists the result of a sanitizer of the path boundary {label} ({}): a \
                 sanitizer's result may be read or copied, not listed",
                shown(path)
            ),
            "name each file the code needs through the sanitizer instead of listing its result",
        ),
        Place::Unknown if b.report_unresolved => (
            format!(
                "`{api}` {verb} a path heki cannot place against the roots of the path boundary \
                 {label} ({})",
                shown(path)
            ),
            "build the path from a module constant, or name it through a sanitizer, so heki can \
             tell whether it is below a root",
        ),
        _ => return,
    };
    let help = b.rule.message.clone().unwrap_or_else(|| help.to_owned());
    if let Some(d) = cx.emit(
        out,
        CODE,
        unit,
        span,
        &key.qualname,
        api,
        message,
        Some(help),
        &[],
    ) {
        d.contracts = contract_places([b.index]);
    }
}
