//! `EFF112` (`set-order-output`, opt-in): the order of a set whose elements' hashes change
//! between runs (`str`, `bytes`, tuples of them) reaches an output in that order: a function
//! writes a value it builds in a set's order, returns it and its caller writes it, hands it to a
//! call that writes it, or stores it in an attribute of an object that another function reads
//! and writes.
//!
//! The facts are `heki_effect::order_flow`'s: the report is decided from the summaries of the
//! function and of its callees, at the function where the ordered value meets the output. An
//! attribute keeps the order of every value stored in it, for every reader of the attribute on
//! an instance of the class or of a class derived from it or from which it derives: the rule
//! judges the whole index at once ([`crate::ProjectRun::Shared`]).

use crate::{CheckContext, RuleConfigError};
use heki_ast::Span;
use heki_diagnostics::Diagnostic;
use heki_effect::order_flow::{
    AttrRef, Carried, OrderEnd, OrderOrigin, OrderSource, Resolver, TakeKind, is_builtin_exception,
    warns,
};
use heki_effect::{EffectSummary, FuncKey, SharedChain};
use rustc_hash::FxHashMap;
use std::path::Path;
use std::sync::Arc;

/// Where an attribute's order comes from: the first origin stored in it, with the function
/// storing it and the place (the store, or the call storing it).
type Kept = (Arc<OrderOrigin>, FuncKey, std::path::PathBuf, Span);

pub(crate) fn run(cx: &CheckContext<'_>, out: &mut Vec<Diagnostic>) -> Result<(), RuleConfigError> {
    if !cx.selection.is_enabled("EFF112") {
        return Ok(());
    }
    // The message of a raised exception: of a builtin class, or of a project class reaching one
    // (the order flow keeps only those as outputs).
    let raised = |symbol: &str| is_builtin_exception(symbol) || cx.decls.is_project_class(symbol);
    let warnings = cx.config.lint.set_order_output_warnings == Some(true);
    let summary_of = |k: &FuncKey| cx.index.summary(k);
    let resolver = Resolver::new(&summary_of);
    let mut paths: Vec<&Path> = cx.index.files.keys().map(|p| p.as_path()).collect();
    paths.sort_unstable();
    let mut functions: Vec<(&Path, &FuncKey, &EffectSummary)> = Vec::new();
    for path in paths {
        let file = &cx.index.files[path];
        let mut own: Vec<(&FuncKey, &EffectSummary)> = (file.functions.iter())
            .chain(&file.local_functions)
            .filter(|(_, s)| s.set_order.is_some())
            .map(|(k, s)| (k, &**s))
            .collect();
        own.sort_unstable_by(|a, b| a.0.cmp(b.0));
        functions.extend(own.into_iter().map(|(k, s)| (path, k, s)));
    }
    let carried: Vec<Vec<Carried>> = (functions.iter())
        .map(|(path, key, s)| {
            let facts = s.set_order.as_deref().expect("filtered above");
            resolver.carried(key, path, facts)
        })
        .collect();
    // What each attribute holds in a set's order: the first origin stored in it.
    let mut kept: FxHashMap<&AttrRef, Kept> = FxHashMap::default();
    let mut stored_flows = Vec::new();
    for ((path, key, s), carried) in functions.iter().zip(&carried) {
        let facts = s.set_order.as_deref().expect("filtered above");
        for (flow, carries) in facts.flows.iter().zip(carried) {
            // An attribute keeps an order taken where the value stored is built: a pick, or what
            // a call returns (which may be one element of the set, the first a loop finds), is
            // not kept.
            let Some(origin) = (carries.origin.as_ref())
                .filter(|o| o.via.is_empty() && o.take.how != TakeKind::Picked)
            else {
                continue;
            };
            for end in &flow.ends {
                let at = match end {
                    OrderEnd::Stored { span, .. } => *span,
                    OrderEnd::Arg { site, .. } => *site,
                    _ => continue,
                };
                stored_flows.push((resolver.stored_attrs(end), origin, *key, *path, at));
            }
        }
    }
    for (attrs, origin, key, path, at) in &stored_flows {
        for attr in attrs {
            let candidate = (Arc::clone(origin), (*key).clone(), path.to_path_buf(), *at);
            match kept.get(attr) {
                Some(k) if (&k.0, &k.1, &k.3) <= (&candidate.0, &candidate.1, &candidate.3) => {}
                _ => {
                    kept.insert(attr, candidate);
                }
            }
        }
    }
    // The attribute `read` holds the order stored in `stored`: the same attribute of the same
    // class, of one derived from it, or of one it derives from.
    let holds = |read: &AttrRef, stored: &AttrRef| {
        read.attr == stored.attr
            && (cx.decls.derives_from(&read.class, &stored.class)
                || cx.decls.derives_from(&stored.class, &read.class))
    };
    let kept_in = |attrs: &std::collections::BTreeSet<AttrRef>| {
        (attrs.iter())
            .flat_map(|read| {
                (kept.iter())
                    .filter(move |(stored, _)| holds(read, stored))
                    .map(move |(stored, k)| (k, *stored))
            })
            .min_by(|(a, x), (b, y)| (&a.0, &a.1, &a.3, *x).cmp(&(&b.0, &b.1, &b.3, *y)))
    };
    for ((path, key, s), carried) in functions.iter().zip(&carried) {
        let facts = s.set_order.as_deref().expect("filtered above");
        for (flow, carries) in facts.flows.iter().zip(carried) {
            // A value taken here crosses a boundary only into a call that writes it, and is
            // written in this function when it reaches an output call here. One that came back
            // from a call, or out of an attribute, crosses one wherever it is written. A
            // parameter's order is its callers'.
            let at = match &flow.source {
                OrderSource::Take(take) => take.span,
                OrderSource::Result { span, .. } | OrderSource::Attr { span, .. } => *span,
                OrderSource::Param(_) => continue,
            };
            let (origin, store) = match &carries.origin {
                Some(origin) => (Arc::clone(origin), None),
                None => match kept_in(&carries.attrs) {
                    Some((k, attr)) => (Arc::clone(&k.0), Some((k, attr))),
                    None => continue,
                },
            };
            // A message of an exception raised (or a warning given) in the function taking the
            // order is left out (`raise ValueError(f"expected one of {choices}")`): it shows
            // only when the error happens, and every such message would be reported.
            let taken_here = matches!(flow.source, OrderSource::Take(_));
            // A progress line, one per element the loop works on, is left out for an order
            // taken in the same function and for a directory listing: it logs the work, it is
            // not a listing of the collection.
            let progress_quiet = taken_here || origin.take.how == TakeKind::Listed;
            let chain = (flow.ends.iter())
                .filter(|end| {
                    !taken_here
                        || !matches!(end, OrderEnd::Output { symbol, .. } if raised(symbol) || symbol == "warnings.warn")
                })
                .filter(|end| !progress_quiet || !matches!(end, OrderEnd::Progress { .. }))
                .filter_map(|end| resolver.output_chain(key, path, end))
                .filter(|chain| warnings || !warns(chain))
                .min_by_key(Vec::len);
            if let Some(chain) = chain {
                let found = Found {
                    key,
                    path,
                    at,
                    origin: &origin,
                    store,
                    chain: &chain,
                };
                report(cx, &found, out);
            }
        }
    }
    Ok(())
}

/// One report: the function and the place where the ordered value meets the output, where the
/// order is taken, the attribute it was kept in on the way, and the calls down to the output.
struct Found<'a> {
    key: &'a FuncKey,
    path: &'a Path,
    at: Span,
    origin: &'a OrderOrigin,
    store: Option<(&'a Kept, &'a AttrRef)>,
    chain: &'a SharedChain,
}

fn report(cx: &CheckContext<'_>, found: &Found<'_>, out: &mut Vec<Diagnostic>) {
    let Found {
        key,
        path,
        at,
        origin,
        store,
        chain,
    } = *found;
    let output = chain
        .last()
        .expect("an output chain ends at the output call");
    let origin_path = cx
        .index
        .file_of(&origin.function)
        .unwrap_or(path)
        .to_path_buf();
    let origin_line = cx
        .related_at(&origin_path, origin.take.span, String::new())
        .line;
    let output_line = cx.related_at(&output.path, output.span, String::new()).line;
    let written = match output.callee.strip_prefix("builtins.") {
        Some(class) if is_builtin_exception(&output.callee) => {
            format!("the message of a raised `{class}`")
        }
        _ if cx.decls.is_project_class(&output.callee) => {
            let class = output.callee.rsplit('.').next().unwrap_or(&output.callee);
            format!("the message of a raised `{class}`")
        }
        _ => format!("`{}`", output.callee),
    };
    let through = match chain.as_slice() {
        [first, _, ..] => format!(" through `{}`", first.callee),
        _ => String::new(),
    };
    // A sort on the way whose key may tie two elements keeps the order of the ties.
    let why = match origin.take.ties.as_deref() {
        Some(key) => format!(
            "ties of {} keep {}, and {}",
            if key.is_empty() {
                "the sort's key".to_owned()
            } else {
                format!("`{key}`")
            },
            origin.take.how.owner(),
            origin.take.how.varies()
        ),
        None => origin.take.how.varies().to_owned(),
    };
    let kept = store.map_or(",".to_owned(), |(_, attr)| {
        format!(", kept in `{}`,", attr.shown())
    });
    let Some(d) = cx.emit_in(
            out,
            "EFF112",
            path,
            at,
            &key.qualname,
            format!(
                "{}:{}->{}",
                origin.function.qualname, origin_line, output.callee
            ),
            format!(
                "the order of {}, taken by {} at line {origin_line} in `{}`{kept} reaches {written} (line {output_line}){through}: {why}",
                origin.take.how.subject(),
                origin.take.how.describe(),
                origin.function.qualname,
            ),
            Some(
                "sort the elements before they reach the output, with no key or a key that tells every pair apart (`sorted(names, key=lambda n: (n.lower(), n))`), or have the writer sort them (`sort_keys=True`)".to_owned(),
            ),
            &[],
        )
    else {
        return;
    };
    let mut related = vec![cx.related_at(
        &origin_path,
        origin.take.span,
        format!(
            "`{}` takes the order of {} here",
            origin.function.qualname,
            match origin.take.how {
                TakeKind::Listed => "a directory listing",
                _ => "a set",
            }
        ),
    )];
    related.extend(origin.via.iter().map(|hop| {
        let message = format!(
            "`{}` calls `{}`, which returns it",
            hop.caller.qualname, hop.callee
        );
        cx.related_at(&hop.path, hop.span, message)
    }));
    if let Some(((_, storing, store_path, store_span), attr)) = store {
        let message = format!("`{}` stores it in `{}`", storing.qualname, attr.shown());
        related.push(cx.related_at(store_path, *store_span, message));
    }
    let (last, calls) = chain.split_last().expect("checked above");
    related.extend(calls.iter().map(|hop| {
        let message = format!("`{}` calls `{}`", hop.caller.qualname, hop.callee);
        cx.related_at(&hop.path, hop.span, message)
    }));
    related.push(cx.related_at(
        &last.path,
        last.span,
        format!(
            "`{}` writes it with `{}`",
            last.caller.qualname, last.callee
        ),
    ));
    d.related = related;
}
