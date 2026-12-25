//! `EFF126` (`relation-query-per-row`, opt-in): a loop over the rows of a query that reads
//! relations of each row which the query did not load, so that each read runs a query of its own.

use crate::opt_rules::{Creators, Sizes};
use crate::sites::SitesBySpan;
use crate::{CheckContext, Diagnostic};
use heki_ast::Span;
use heki_effect::FuncKey;
use heki_effect::relation_reads::{Each, Held, Relation};
use heki_ir::walk::FnShape;
use heki_ir::{InstKind, IrFunction};
use rustc_hash::FxHashMap;
use std::cell::OnceCell;
use std::collections::BTreeMap;

const CODE: &str = "EFF126";

pub(crate) fn run(cx: &CheckContext<'_>, unit: &crate::UnitRun<'_, '_>, out: &mut Vec<Diagnostic>) {
    let file = cx.index.files.get(&unit.input.path);
    let Some(tables) = file.and_then(|f| f.opt_in_tables.as_ref()) else {
        return;
    };
    let local = &tables.relation_reads.local;
    if local.is_empty() || !cx.enabled(CODE, unit) {
        return;
    }
    let sites = OnceCell::new();
    let loops_of = |f: &IrFunction| {
        let key = CheckContext::key(unit, f);
        let facts = local.get(&key).filter(|facts| facts.function == f.id)?;
        let own = || {
            let sites: &SitesBySpan<'_> = sites.get_or_init(|| cx.sites_by_span(unit));
            sites.of(&key.qualname).all().collect()
        };
        let loops = (cx.index.resolve_reads(&key, facts, &|_| false, own)).loops;
        (!loops.is_empty()).then_some((key, facts, loops))
    };
    let found = unit.input.ir.functions.iter();
    let found: Vec<_> = (found.filter_map(|f| Some((f, loops_of(f)?)))).collect();
    if found.is_empty() {
        return;
    }
    let tcx = unit.type_ctx(cx);
    let no_types = FxHashMap::default();
    let constants = cx.fixed_constants(unit);
    let creators = Creators::new(cx, &tcx, &no_types, unit, &constants);
    for (f, (key, facts, loops)) in found {
        let sizes = Sizes::new(cx, &tcx, &no_types, FnShape::new(f), unit, &constants);
        for rows in loops.into_values() {
            let mut placed: Vec<((Span, &str), Relation, &FuncKey)> = Vec::new();
            let place = |each| match each {
                Each::Loop(i) => Some((loop_span(f, i as usize)?, "This loop")),
                Each::Call(k) => {
                    let call = &facts.calls[k as usize];
                    let own = call.callees().any(|callee| reader(callee) == reader(&key));
                    Some((call.span, if own { "This loop" } else { "This call" }))
                }
            };
            for read in &rows {
                let Held {
                    class, path, each, ..
                } = &read.held;
                let sized = each.is_some_and(|each| match each {
                    Each::Loop(i) => sizes.data_sized(&f.loops[i as usize], &creators),
                    Each::Call(_) => true,
                });
                let relation = class
                    .as_ref()
                    .and_then(|class| tcx.relation_at(class, path));
                if let Some(relation) = relation.filter(|r| sized && (read.all || !r.manager)) {
                    placed.extend(each.and_then(place).map(|at| (at, relation, &read.by)));
                }
            }
            placed.sort_by_key(|((span, _), ..)| span.start);
            let first = placed.first().map(|(at, ..)| *at);
            // The function that reads each relation first.
            let mut reads: BTreeMap<Relation, &FuncKey> = BTreeMap::new();
            for (_, relation, by) in placed {
                reads.entry(relation).or_insert(by);
            }
            // One query per row for a single object is often answered by the session, which has
            // the object from an earlier row.
            let (Some((span, runs)), true) =
                (first, reads.len() > 1 || reads.keys().any(|r| r.many))
            else {
                continue;
            };
            // A read of a single object runs no query for a null key, or an object at hand.
            let but = if reads.keys().any(|r| !r.many) {
                ", except for a single object whose key is null or that is loaded already"
            } else {
                ""
            };
            let named: Vec<String> = (reads.into_iter())
                .map(|(relation, by)| {
                    let class = relation.class.rsplit('.').next().unwrap_or_default();
                    let name = format!("`{class}.{}`", relation.attr);
                    if by.module == key.module && reader(by) == reader(&key) {
                        name
                    } else {
                        format!("{name} (in `{}.{}`)", by.module, reader(by))
                    }
                })
                .collect();
            let named = named.join(", ");
            cx.emit(
                out,
                CODE,
                unit,
                span,
                &key.qualname,
                named.clone(),
                format!("{runs} reads {named}, which the query of its rows does not load: each read runs a query of its own{but}"),
                Some("load the relations with the query that gives the rows (`selectinload` or `joinedload`, `prefetch_related` or `select_related`)".to_owned()),
                &[],
            );
        }
    }
}

/// The function a reader knows the code of `func` by: a generator expression stands in another.
fn reader(func: &FuncKey) -> &str {
    let name = &func.qualname;
    name.split(".<locals>.<").next().unwrap_or(name)
}

/// Where the loop `index` of `f` goes on to its next item.
fn loop_span(f: &IrFunction, index: usize) -> Option<Span> {
    let header = f.block(f.loops[index].header);
    let next = |i: &&heki_ir::Inst| matches!(i.kind, InstKind::IterNext { .. });
    header.insts.iter().find(next).map(|i| i.span)
}
