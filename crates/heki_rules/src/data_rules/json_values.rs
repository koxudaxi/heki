//! `DATA102` (`merged-json-kinds`) and `DATA103` (`json-falsy-as-absent`), opt-in: a JSON value
//! whose `true` merges with `1` under hashing or equality, and one whose `false`, `0`, or `""`
//! reads as absent under a truthiness test.
//!
//! The facts are `heki_effect::data_values`'s: the sources rows declare (`data-value`), the
//! sites each reaches, and what project calls return and hand on. A site in the function is
//! reported there, also one in a child scope it hands a value to iterate (a generator
//! expression, a comprehension before 3.12); a parameter of a callee reaching one is reported
//! where a data value is handed to it. The claim's premises (`crate::premises::of_rule`) are decided in the facts; a value out
//! of a call heki cannot resolve leaves "JSON value" open (`unresolved-call`).

use crate::premises::{self, UNRESOLVED_CALL};
use crate::{CheckContext, ModuleUnit};
use heki_ast::Span;
use heki_diagnostics::{Diagnostic, OpenRecord};
use heki_effect::data_values::{DataSource, Live, Resolved, SiteKind, resolve};
use heki_effect::{EffectSummary, FuncKey};
use rustc_hash::FxHashSet;

/// What one report says: the site, how the value meets it, where the value comes from, and
/// whether a call heki cannot resolve stands on the way.
struct Found<'a> {
    span: Span,
    how: How<'a>,
    source: &'a DataSource,
    opened: bool,
}

enum How<'a> {
    Site(SiteKind),
    /// Handed to a project function whose parameter reaches a site.
    Passed(&'a FuncKey),
}

pub(crate) fn run(cx: &CheckContext<'_>, unit: &ModuleUnit<'_>, out: &mut Vec<Diagnostic>) {
    let merged = cx.enabled("DATA102", unit);
    let falsy = cx.enabled("DATA103", unit);
    if !merged && !falsy {
        return;
    }
    let summary_of = |k: &FuncKey| cx.index.summary(k);
    let children: FxHashSet<FuncKey> = (unit.input.ir.functions.iter())
        .filter(|f| f.passed_from.is_some())
        .map(|f| CheckContext::key(unit, f))
        .collect();
    for f in &unit.input.ir.functions {
        let key = CheckContext::key(unit, f);
        let Some(facts) = cx
            .index
            .summary(&key)
            .and_then(|s| s.data_values.as_deref())
        else {
            continue;
        };
        for (on, code, live) in [
            (merged, "DATA102", Live::Own),
            (falsy, "DATA103", Live::Loaded),
        ] {
            if on {
                let mut found = Vec::new();
                let r = resolve(&summary_of, facts, live);
                found_in(&summary_of, &children, &r, live, None, &mut found);
                report_each(cx, unit, &key, code, found.into_iter(), out);
            }
        }
    }
}

/// What a resolution of a function's flows gives one rule (`live`: `Live::Own` for `DATA102`,
/// which takes the sites but truthiness, `Live::Loaded` for `DATA103`, which takes those): its
/// sites, and the project calls handing a value to a parameter that reaches one. A child scope
/// of the function (`children`: a generator expression, a comprehension before 3.12) receives
/// the iterable the function hands it as its parameter 0 and runs where it is written, so its
/// sites are found in place, each with the source of what was handed (`handed`), as they are
/// for a comprehension Python 3.12 runs in the function's own frame. A site its own values
/// reach is the child's to report.
fn found_in<'a>(
    summary_of: &'a dyn Fn(&FuncKey) -> Option<&'a EffectSummary>,
    children: &FxHashSet<FuncKey>,
    r: &Resolved<'a>,
    live: Live,
    handed: Option<(&'a DataSource, bool)>,
    out: &mut Vec<Found<'a>>,
) {
    let truth = live == Live::Loaded;
    let from = |source: &'a DataSource, opened: bool| match handed {
        Some((handed, open)) => (handed, open || opened),
        None => (source, opened),
    };
    for (source, _, site) in r
        .sites
        .iter()
        .filter(|(_, _, s)| (s.kind == SiteKind::Truth) == truth)
    {
        let (source, opened) = from(source, site.opened);
        out.push(Found {
            span: site.span,
            how: How::Site(site.kind),
            source,
            opened,
        });
    }
    for a in r
        .args
        .iter()
        .filter(|a| if truth { a.truth } else { a.hashed })
    {
        let (source, opened) = from(a.source, a.opened);
        let child = (children.contains(a.callee))
            .then(|| summary_of(a.callee).and_then(|s| s.data_values.as_deref()))
            .flatten();
        let Some(facts) = child else {
            out.push(Found {
                span: a.site,
                how: How::Passed(a.callee),
                source,
                opened,
            });
            continue;
        };
        let mut own = Vec::new();
        found_in(
            summary_of,
            children,
            &resolve(summary_of, facts, live),
            live,
            None,
            &mut own,
        );
        let own: FxHashSet<Span> = own.iter().map(|f| f.span).collect();
        let mut handed = Vec::new();
        let r = resolve(summary_of, facts, Live::Param(0));
        found_in(
            summary_of,
            children,
            &r,
            live,
            Some((source, opened)),
            &mut handed,
        );
        out.extend(handed.into_iter().filter(|f| !own.contains(&f.span)));
    }
}

/// One report per site: an exact path to it wins over one through a call heki cannot resolve.
fn report_each<'a>(
    cx: &CheckContext<'_>,
    unit: &ModuleUnit<'_>,
    key: &FuncKey,
    code: &'static str,
    found: impl Iterator<Item = Found<'a>>,
    out: &mut Vec<Diagnostic>,
) {
    let mut found: Vec<Found<'a>> = found.collect();
    found.sort_by_key(|f| (f.span.start, f.span.end, f.opened));
    let mut seen: FxHashSet<Span> = FxHashSet::default();
    for f in found {
        if seen.insert(f.span) {
            report(cx, unit, key, code, &f, out);
        }
    }
}

fn report(
    cx: &CheckContext<'_>,
    unit: &ModuleUnit<'_>,
    key: &FuncKey,
    code: &'static str,
    found: &Found<'_>,
    out: &mut Vec<Diagnostic>,
) {
    let (value, target) = describe(found.source);
    let (message, help) = if code == "DATA102" {
        let meets = match found.how {
            How::Site(SiteKind::Hashed) => {
                "is hashed here (a set member, a dict key, or a cache key)".to_owned()
            }
            How::Site(SiteKind::Compared { literal: true }) => {
                "is compared here with `0`, `1`, or a boolean".to_owned()
            }
            How::Site(_) => "is compared here with `==`, `!=`, or `in`".to_owned(),
            How::Passed(callee) => format!(
                "is passed to `{}`, which hashes or compares it",
                callee.qualname
            ),
        };
        (
            format!(
                "{value} {meets}: JSON keeps `true` and `1` apart, Python merges them (`True == 1`, `hash(True) == hash(1)`), and `false` with `0`"
            ),
            "key the value with its kind (a declared `data-key` function such as `(type(v).__name__, v)`), or test `isinstance(v, bool)` first",
        )
    } else {
        let tested = match found.how {
            How::Passed(callee) => format!(
                "is passed to `{}`, which tests its truthiness",
                callee.qualname
            ),
            How::Site(_) => "is tested for truthiness here".to_owned(),
        };
        (
            format!("{value} {tested}: a JSON `false`, `0`, or `\"\"` reads as an absent value"),
            "test `is None`, or `in` the mapping, to tell an absent value from `false`, 0 or an empty string",
        )
    };
    let d = cx
        .emit(
            out,
            code,
            unit,
            found.span,
            &key.qualname,
            target,
            message,
            Some(help.to_owned()),
            &[],
        )
        .expect("`run` checked that the rule runs on the unit");
    d.certainty = premises::tier(code, !found.opened).at_most(d.certainty);
    if cx.open_premises && found.opened {
        d.open_records = vec![OpenRecord::from(UNRESOLVED_CALL.open_at(None, None))];
    }
}

/// How a report names the value, and the target it is suppressed and baselined by.
fn describe(source: &DataSource) -> (String, String) {
    match source {
        DataSource::Load { symbol, .. } => {
            (format!("a JSON value from `{symbol}`"), symbol.clone())
        }
        DataSource::Typed { .. } => (
            "a value of a declared union of `bool` and a number".to_owned(),
            "bool-number-union".to_owned(),
        ),
        DataSource::Result { .. } | DataSource::Param(_) => {
            let name = (source.callees().first()).map_or("a call", |k| k.qualname.as_str());
            (
                format!("a JSON value returned by `{name}`"),
                name.to_owned(),
            )
        }
    }
}
