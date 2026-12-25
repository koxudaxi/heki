//! `EFF125` (`path-changed-while-open`, opt-in): a path renamed, replaced or deleted while a
//! handle the same function opened holds it, or a path below it, open. Windows refuses the
//! change with `PermissionError`, where POSIX allows it.
//!
//! A handle is held from a `with` over a call the catalog marks `holds_path` to the exit of that
//! statement, on every path ([`held::at_entry_by_edges`]), until it is closed, handed to a call
//! (which may close it), a loop over a listing runs out of items, or the name its path is reached
//! by is bound again ([`HandleSteps::of`]). A change
//! is a call the catalog marks `changes_paths`, or a call whose every implementation changes the
//! path whenever it returns, in the caller's names through the arguments of each call
//! ([`heki_effect::ProjectIndex::site_path_changes`]). The two sides name the same path, or the
//! change names a directory above the held path ([`ChangeKind::takes`]). A change no
//! run on Windows reaches (a test of `sys.platform`, `os.name` or `platform.system()`) and a
//! change a retry loop runs again after a clause taking `PermissionError` are not reported.

use crate::{CheckContext, ModuleUnit, SitesBySpan};
use heki_ast::Span;
use heki_ast::text;
use heki_diagnostics::{Diagnostic, RelatedLocation};
use heki_effect::fs_paths::{self, ChangeKind, HandleSteps, Held, PathBase, PathCx, PathTerm};
use heki_effect::held::{self, Change};
use heki_effect::locks::{self, ObjRef};
use heki_effect::ownership;
use heki_effect::{CallHop, FuncKey, anchors_call_site};
use heki_ir::walk::{Budget, FnShape};
use heki_ir::{BlockId, Inst, InstKind, VarId};
use rustc_hash::{FxHashMap, FxHashSet};

const CODE: &str = "EFF125";

/// A change of a held path at an instruction of the holder.
struct Finding {
    block: BlockId,
    span: Span,
    /// The handle held.
    held: usize,
    /// The path changed, in the holder's names.
    changed: PathTerm,
    kind: ChangeKind,
    symbol: String,
    /// The calls from the holder to the change: empty for its own call.
    chain: Vec<CallHop>,
}

pub(crate) fn run(cx: &CheckContext<'_>, unit: &crate::UnitRun<'_, '_>, out: &mut Vec<Diagnostic>) {
    if !cx.enabled(CODE, unit) {
        return;
    }
    debug_assert!(
        cx.index.opt_in_facts().path_changes,
        "`opt_in_facts` decides for EFF125"
    );
    let tcx = unit.type_ctx(cx);
    let mut sites = None;
    for f in unit.input.ir.functions.iter().filter(|f| !f.is_class_body) {
        // Only a function entering a `with` can hold a handle.
        let enters = (f.blocks.iter().flat_map(|b| &b.insts))
            .any(|i| matches!(i.kind, InstKind::EnterWith { .. }));
        if !enters {
            continue;
        }
        let key = CheckContext::key(unit, f);
        let sites = sites.get_or_insert_with(|| cx.sites_by_span(unit));
        let shape = FnShape::new(f);
        let types = tcx.infer(f);
        let px = PathCx::new(&tcx, &shape, &key, &types);
        let defs: FxHashMap<VarId, &Inst> = (f.blocks.iter().flat_map(|b| &b.insts))
            .filter_map(|i| Some((i.kind.dst()?, i)))
            .collect();
        let live = ownership::Live::of(f, &defs);
        let def = |v: VarId| defs.get(&v).copied();
        let rebound = |inst: &Inst| -> Vec<ObjRef> {
            let own = locks::rebound_name(&tcx, f, &key, &types, &def, &inst.kind);
            let mut names: Vec<ObjRef> = own.into_iter().collect();
            if anchors_call_site(&inst.kind) {
                let here = sites.at(&key.qualname, inst.span);
                names.extend(here.iter().flat_map(|site| cx.index.site_rebinds(site)));
            }
            names
        };
        let steps = HandleSteps::of(&px, &live, &rebound);
        if steps.taken.is_empty() {
            continue;
        }
        let found = findings(cx, unit, sites, &px, &live, &steps);
        if found.is_empty() {
            continue;
        }
        let budget = Budget::of_function("heki_rules::eff_rules::path_held::run", f);
        let spans: FxHashSet<Span> = found.iter().map(|x| x.span).collect();
        // Past the budget, a change counts as one no run on Windows reaches, or one retried.
        let windows = px.windows_blocks(&budget).open_means(FxHashSet::default());
        let retried = px.retried(&budget, &spans).open_means(spans.clone());
        let mut reported: FxHashSet<Span> = FxHashSet::default();
        for x in found {
            if windows.contains(&x.block) && !retried.contains(&x.span) && reported.insert(x.span) {
                report(cx, unit, &shape, &key, steps.taken.item(x.held), x, out);
            }
        }
    }
}

/// The changes of the paths `steps`'s handles hold, at the instructions where a handle is held:
/// the function's own calls of the catalog, and the calls of project functions that change a path
/// whenever they return. Each names the outermost handle it takes away.
fn findings(
    cx: &CheckContext<'_>,
    unit: &ModuleUnit<'_>,
    sites: &SitesBySpan<'_>,
    px: &PathCx<'_, '_, '_>,
    live: &ownership::Live,
    steps: &HandleSteps,
) -> Vec<Finding> {
    let f = px.shape.f;
    let entry = held::at_entry_by_edges(
        px.shape,
        held::HeldSet::first(0, steps.taken.len()),
        |b, i| steps.changes.get(&(b, i)),
        |from, to| steps.exhausted.get(&(from, to)),
    );
    let reached = (entry.into_iter().enumerate())
        .filter_map(|(b, state)| Some((BlockId(b as u32), state?)))
        .filter(|(bb, _)| live.block(*bb));
    let mut out = Vec::new();
    for (bb, mut state) in reached {
        for (i, inst) in f.block(bb).insts.iter().enumerate() {
            if !state.is_empty() {
                let mut changes: Vec<(PathTerm, ChangeKind, String, Vec<CallHop>)> = (px
                    .changed_paths(inst))
                .into_iter()
                .map(|c| (c.term, c.kind, c.symbol, Vec::new()))
                .collect();
                if anchors_call_site(&inst.kind) {
                    for site in sites.at(&px.key.qualname, inst.span) {
                        let in_caller =
                            |bc: &heki_effect::BoundCallee, name: &fs_paths::PathName| {
                                px.site_change_term(inst, site, bc, name)
                            };
                        for change in cx
                            .index
                            .site_path_changes(&unit.input.path, site, in_caller)
                        {
                            let chain = heki_effect::owned_chain(&change.chain);
                            changes.push((
                                change.name,
                                change.kind,
                                change.symbol.to_owned(),
                                chain,
                            ));
                        }
                    }
                }
                // A call handed the handle, or binding the name of its path, may close it or
                // bind the name before it makes its change.
                let mut before_change = state.clone();
                if let Some(given @ Change::Give(_)) = steps.changes.get(&(bb, i)) {
                    before_change.apply(Some(given));
                }
                for (changed, kind, symbol, chain) in changes {
                    let held = (before_change.ones())
                        .filter(|k| kind.takes(&changed, &steps.taken.item(*k).term))
                        .min_by_key(|k| steps.taken.span(*k).start);
                    if let Some(held) = held {
                        out.push(Finding {
                            block: bb,
                            span: inst.span,
                            held,
                            changed,
                            kind,
                            symbol,
                            chain,
                        });
                    }
                }
            }
            state.apply(steps.changes.get(&(bb, i)));
        }
    }
    out
}

/// How the code of `shape`'s function names the path `term`: `path`, `self.path`, `tmp.name`,
/// `base / "x"`.
fn term_text(shape: &FnShape<'_>, term: &PathTerm) -> String {
    let f = shape.f;
    let base = match &term.base {
        PathBase::Obj(obj) => obj.name_in(f),
        PathBase::Value(v) => named(shape, *v).unwrap_or("a path").to_owned(),
        // The handle's call has no name: the `with` binds what it enters.
        PathBase::Handle(call) => {
            let entered = (f.blocks.iter().flat_map(|b| &b.insts)).find_map(|i| match &i.kind {
                InstKind::EnterWith { dst, mgr, .. } if shape.copy_root(*mgr) == *call => {
                    Some(*dst)
                }
                _ => None,
            });
            let name = entered
                .and_then(|e| named(shape, e))
                .unwrap_or("the handle");
            format!("{name}.name")
        }
    };
    let mut out = base;
    for part in &term.below {
        out.push_str(&format!(" / \"{part}\""));
    }
    out
}

/// The name of a variable holding `v` (a root of copies): `v`'s own, or a copy's.
fn named<'f>(shape: &FnShape<'f>, v: VarId) -> Option<&'f str> {
    let f = shape.f;
    (0..f.var_names.len())
        .map(|i| VarId(i as u32))
        .filter(|w| shape.copy_root(*w) == v)
        .find_map(|w| f.var_name(w))
}

/// What a change of `kind` by the catalog call `symbol` does, as a verb.
fn verb(kind: ChangeKind, symbol: &str) -> &'static str {
    let name = symbol.rsplit('.').next().unwrap_or(symbol);
    match (kind, name) {
        (ChangeKind::Replaces, _) => "replaces",
        (ChangeKind::Removes, "replace" | "rename" | "move") => "moves",
        (ChangeKind::Removes, _) => "deletes",
    }
}

fn report(
    cx: &CheckContext<'_>,
    unit: &ModuleUnit<'_>,
    shape: &FnShape<'_>,
    key: &FuncKey,
    held: &Held,
    x: Finding,
    out: &mut Vec<Diagnostic>,
) {
    let path = &unit.input.path;
    let changed = term_text(shape, &x.changed);
    let held_text = term_text(shape, &held.term);
    let line = cx.line(path, held.opened_at);
    let verb = verb(x.kind, &x.symbol);
    let what = if x.changed == held.term {
        "holds it open".to_owned()
    } else {
        format!("holds `{held_text}` below it open")
    };
    let symbol = &x.symbol;
    let opener = &held.opener;
    let qualname = &key.qualname;
    let message = match x.chain.first() {
        None => text![
            format!(
                "`{qualname}` {verb} `{changed}` (`{symbol}`) while the handle from `{opener}` (line "
            ),
            line,
            format!(
                ") {what}: Windows refuses to rename, replace or delete an open file or a directory above one (`PermissionError`)"
            )
        ],
        Some(first) => text![
            format!(
                "`{qualname}` calls `{}`, which {verb} `{changed}` (`{symbol}`), while the handle from `{opener}` (line ",
                first.callee
            ),
            line,
            format!(
                ") {what}: Windows refuses to rename, replace or delete an open file or a directory above one (`PermissionError`)"
            )
        ],
    };
    let target = match x.chain.first() {
        None => format!("{held_text}->{symbol}"),
        Some(first) => format!("{held_text}->{}", first.callee),
    };
    let help = "close the handle before the change: end the `with` first, or call `close()` on it";
    let d = cx
        .emit(
            out,
            CODE,
            unit,
            x.span,
            qualname,
            target,
            message,
            Some(help.to_owned()),
            &[],
        )
        .expect("`run` checked that EFF125 runs on the unit");
    let mut related: Vec<RelatedLocation> = vec![cx.related_at(
        path,
        held.opened_at,
        format!("`{qualname}` opens the handle here"),
    )];
    if let Some((last, calls)) = x.chain.split_last() {
        for hop in calls {
            related.push(cx.related_at(
                &hop.path,
                hop.span,
                format!("`{}` calls `{}`", hop.caller.qualname, hop.callee),
            ));
        }
        related.push(cx.related_at(
            &last.path,
            last.span,
            format!("`{}` {verb} the path here", last.caller.qualname),
        ));
    }
    d.related = related;
    d.certainty = crate::premises::tier(CODE, true).at_most(d.certainty);
}
