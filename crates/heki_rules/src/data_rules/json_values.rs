//! `DATA102` (`merged-json-kinds`) and `DATA103` (`json-falsy-as-absent`), opt-in: a JSON value
//! whose `true` merges with `1` under hashing or equality, and one whose `false`, `0`, or `""`
//! reads as absent under a truthiness test.
//!
//! The facts are `heki_effect::data_values`'s: the sources rows declare (`data-value`), the
//! sites each reaches, and what project calls return and hand on. A site in the function is
//! reported there; a parameter of a callee reaching one is reported where a data value is handed
//! to it. The claim's premises (`crate::premises::of_rule`) are decided in the facts; a value out
//! of a call heki cannot resolve leaves "JSON value" open (`unresolved-call`).

use crate::premises::{self, UNRESOLVED_CALL};
use crate::{CheckContext, ModuleUnit};
use heki_ast::Span;
use heki_diagnostics::{Diagnostic, OpenRecord};
use heki_effect::FuncKey;
use heki_effect::data_values::{DataSource, Live, SiteKind, resolve};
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
    for f in &unit.input.ir.functions {
        let key = CheckContext::key(unit, f);
        let Some(facts) = cx
            .index
            .summary(&key)
            .and_then(|s| s.data_values.as_deref())
        else {
            continue;
        };
        if merged {
            let r = resolve(&summary_of, facts, Live::Own);
            let sites = (r.sites.iter())
                .filter(|(_, _, site)| site.kind != SiteKind::Truth)
                .map(|(source, _, site)| Found {
                    span: site.span,
                    how: How::Site(site.kind),
                    source,
                    opened: site.opened,
                });
            let args = (r.args.iter().filter(|a| a.hashed)).map(|a| Found {
                span: a.site,
                how: How::Passed(a.callee),
                source: a.source,
                opened: a.opened,
            });
            report_each(cx, unit, &key, "DATA102", sites.chain(args), out);
        }
        if falsy {
            let r = resolve(&summary_of, facts, Live::Loaded);
            let sites = (r.sites.iter())
                .filter(|(_, _, site)| site.kind == SiteKind::Truth)
                .map(|(source, _, site)| Found {
                    span: site.span,
                    how: How::Site(site.kind),
                    source,
                    opened: site.opened,
                });
            let args = (r.args.iter().filter(|a| a.truth)).map(|a| Found {
                span: a.site,
                how: How::Passed(a.callee),
                source: a.source,
                opened: a.opened,
            });
            report_each(cx, unit, &key, "DATA103", sites.chain(args), out);
        }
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
