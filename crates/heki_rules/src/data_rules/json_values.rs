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
use heki_effect::data_values::{
    DataEnd, DataFlow, DataSource, DataValueFacts, Live, SiteKind, resolve,
};
use heki_effect::{EffectSummary, FuncKey};
use rustc_hash::{FxHashMap, FxHashSet};
use std::cell::RefCell;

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
    // The child scopes with a summary of their own: those sharing a qualname share one.
    let mut defined: FxHashMap<FuncKey, (bool, usize)> = FxHashMap::default();
    for f in &unit.input.ir.functions {
        let seen = defined.entry(CheckContext::key(unit, f)).or_default();
        *seen = (f.passed_from.is_some(), seen.1 + 1);
    }
    let children: FxHashSet<FuncKey> = (defined.into_iter())
        .filter(|(_, seen)| *seen == (true, 1))
        .map(|(key, _)| key)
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
                let rule = Rule {
                    summary_of: &summary_of,
                    children: &children,
                    live,
                    names: RefCell::default(),
                    handing: RefCell::default(),
                };
                let mut found = Vec::new();
                rule.found_in(facts, live, None, &mut found);
                report_each(cx, unit, &key, code, found.into_iter(), out);
            }
        }
    }
}

/// One rule's reading of the facts: `Live::Own` for `DATA102`, which takes the sites but
/// truthiness, `Live::Loaded` for `DATA103`, which takes those. `children` are the module's
/// child scopes receiving the iterable their creator hands them as their parameter 0 (a
/// generator expression, a comprehension before 3.12) and holding a summary of their own:
/// Python runs their code where it is written, so their sites are found in place, as they are
/// for a comprehension Python 3.12 runs in the creator's frame.
struct Rule<'a> {
    summary_of: &'a dyn Fn(&FuncKey) -> Option<&'a EffectSummary>,
    children: &'a FxHashSet<FuncKey>,
    live: Live,
    /// The source `named` gives the result of each comprehension call, by the facts holding the
    /// call and its span: a chain of comprehensions is walked once.
    names: RefCell<FxHashMap<(*const DataValueFacts, Span), &'a DataSource>>,
    /// The flows a function's facts hand each comprehension, by the call's span.
    handing: RefCell<FxHashMap<*const DataValueFacts, Handing<'a>>>,
}

type Handing<'a> = FxHashMap<(Span, &'a FuncKey), Vec<&'a DataFlow>>;

impl<'a> Rule<'a> {
    fn facts(&self, k: &FuncKey) -> Option<&'a DataValueFacts> {
        (self.summary_of)(k).and_then(|s| s.data_values.as_deref())
    }

    /// What the flows of `facts` give the rule once the sources `live` admits hold data values:
    /// its sites, and the project calls handing a value to a parameter that reaches one. In a
    /// child scope, each takes the source of the value its creator handed it (`handed`); a site
    /// the child's own values reach is the child's to report.
    fn found_in(
        &self,
        facts: &'a DataValueFacts,
        live: Live,
        handed: Option<(&'a DataSource, bool)>,
        out: &mut Vec<Found<'a>>,
    ) {
        let r = resolve(self.summary_of, facts, live);
        let truth = self.live == Live::Loaded;
        let from = |source: &'a DataSource, opened: bool| match handed {
            Some((handed, open)) => (handed, open || opened),
            None => (self.named(facts, source), opened),
        };
        for (source, _, site) in
            (r.sites.iter()).filter(|(_, _, s)| (s.kind == SiteKind::Truth) == truth)
        {
            let (source, opened) = from(source, site.value.opened);
            out.push(Found {
                span: site.span,
                how: How::Site(site.kind),
                source,
                opened,
            });
        }
        for a in (r.args.iter()).filter(|a| !(if truth { &a.truth } else { &a.hashed }).is_empty())
        {
            let (source, opened) = from(a.source, a.passed.opened);
            let child = (self.children.contains(a.callee))
                .then(|| self.facts(a.callee))
                .flatten();
            let Some(child) = child else {
                out.push(Found {
                    span: a.site,
                    how: How::Passed(a.callee),
                    source,
                    opened,
                });
                continue;
            };
            let mut own = Vec::new();
            self.found_in(child, self.live, None, &mut own);
            let own: FxHashSet<Span> = own.iter().map(|f| f.span).collect();
            // The child's sites take what it is handed as the creator hands it: the index of
            // `enumerate()` it unpacks is no data value.
            let mut found = Vec::new();
            let handed = Live::Param(0, a.passed);
            self.found_in(child, handed, Some((source, opened)), &mut found);
            out.extend(found.into_iter().filter(|f| !own.contains(&f.span)));
        }
    }

    /// The source a report names for a value of `source`, a source of `facts`: for what a
    /// comprehension returns that runs in a scope of its own (before 3.12), the value handed to
    /// it to iterate, or else the one its own code returns, as the comprehension Python 3.12 runs
    /// in place names it.
    fn named(&self, facts: &'a DataValueFacts, source: &'a DataSource) -> &'a DataSource {
        let (mut facts, mut source) = (facts, source);
        let mut walked = Vec::new();
        while let DataSource::Result { span, callees } = source
            && let [child] = callees.as_slice()
            && self.children.contains(child)
        {
            let key = (std::ptr::from_ref(facts), *span);
            // A name found before ends the walk, and so does a loop handing a comprehension
            // what it returned before, or a comprehension handed no value of a source: until
            // the walk ends, a result names itself.
            if let Some(&named) = self.names.borrow().get(&key) {
                source = named;
                break;
            }
            self.names.borrow_mut().insert(key, source);
            walked.push(key);
            (facts, source) = self
                .handed_to(facts, *span, child)
                .unwrap_or((facts, source));
        }
        let mut names = self.names.borrow_mut();
        for key in walked {
            names.insert(key, source);
        }
        source
    }

    /// The value a function (`facts`) hands the comprehension `child` it calls at `span`, or
    /// else the one the comprehension's own code returns, with the facts holding its flow: a
    /// value of a source the rule takes first, never a parameter's.
    fn handed_to(
        &self,
        facts: &'a DataValueFacts,
        span: Span,
        child: &'a FuncKey,
    ) -> Option<(&'a DataValueFacts, &'a DataSource)> {
        let admits = |f: &DataFlow| match self.live {
            Live::Loaded => f.source.is_loaded(),
            _ => f.source.is_own(),
        };
        let handing: Vec<&'a DataFlow> = {
            let mut by_facts = self.handing.borrow_mut();
            let by_call = by_facts
                .entry(std::ptr::from_ref(facts))
                .or_insert_with(|| {
                    let mut by_call: Handing<'a> = FxHashMap::default();
                    for f in &facts.flows {
                        for e in &f.ends {
                            if let DataEnd::Arg { site, callee, .. } = e
                                && self.children.contains(callee)
                            {
                                by_call.entry((*site, callee)).or_default().push(f);
                            }
                        }
                    }
                    by_call
                });
            by_call.get(&(span, child)).cloned().unwrap_or_default()
        };
        let own = self.facts(child).into_iter().flat_map(|c| {
            (c.flows.iter())
                .filter(|f| f.ends.iter().any(|e| matches!(e, DataEnd::Return(_))))
                .map(move |f| (c, f))
        });
        (handing.into_iter().map(|f| (facts, f)).chain(own))
            .filter(|(_, f)| !matches!(f.source, DataSource::Param(_)))
            .min_by_key(|(_, f)| !admits(f))
            .map(|(facts, f)| (facts, &f.source))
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
