//! `MUT209` (`walk-mirror-misses-place`): a mirror of a `walk-mirrors` contract does not read a
//! place of the document that the contract's home walk reaches.
//!
//! The walks come from the summaries ([`heki_effect::walks`]). The home's places are those it
//! hands to the functions of `ends-at`, the places its recursive calls go on at, and each `$ref`
//! it reads on the way to one of them; without `ends-at`, every place it reads. A mirror reaches
//! a place when it reads it or one standing for it (`*` for any key), or calls itself again at a
//! place above it. Each place a mirror misses is reported once, at the first of its keys the
//! mirror does not read, where the mirror reads the place above it.
//!
//! The home's filters on the way to its places are compared too: the tests deciding which keys
//! or items of a `*` step the walk goes on with. A mirror reading the keys or items there makes
//! the same test, at the same place below them, or is reported where it reads them. A test of
//! membership the mirror makes with fewer members is reported with the members it lacks. No
//! filter is compared at or below a place the mirror misses.

use super::{FunctionMatcher, Overrides};
use crate::{CheckContext, RuleConfigError};
use heki_ast::Span;
use heki_diagnostics::Diagnostic;
use heki_effect::walks::{FilterTest, Step, WalkSite, WalkStart, Walked, Walks};
use heki_effect::walks::{argument_fact, place_text};
use heki_effect::{FuncKey, ProjectDecls, ProjectIndex};
use heki_env::{HekiConfig, WalkEntry, WalkMirrorRule};
use heki_kb::{ArgFact, LiteralValue};
use std::collections::{BTreeMap, BTreeSet};

/// What comparing a contract's mirrors with its home finds.
pub struct WalkComparison {
    /// The functions the home names.
    pub home: Vec<FuncKey>,
    /// The places the contract compares, each with where the home reaches it. None when the
    /// home's walk is open.
    pub places: BTreeMap<Vec<Step>, WalkSite>,
    /// The filters the contract compares (the place each tests, and its test), each with where
    /// the home makes it.
    pub filters: BTreeMap<(Vec<Step>, FilterTest), WalkSite>,
    pub mirrors: Vec<MirrorComparison>,
    /// The home's walk is not known (a function past what heki follows): nothing is compared.
    pub open: bool,
}

/// One mirror's result.
pub struct MirrorComparison {
    pub func: FuncKey,
    /// Each place the mirror misses: the first of its keys it does not read. None when the
    /// mirror's walk is open.
    pub missing: Vec<MissingPlace>,
    /// Each filter of the home the mirror does not apply.
    pub unfiltered: Vec<MissingFilter>,
    /// Where the mirror reads nothing heki knows (a function past what heki follows): nothing
    /// is reported for it.
    pub open: bool,
    /// Where the mirror's function is named in its `def`.
    pub name: Option<Span>,
}

pub struct MissingPlace {
    pub place: Vec<Step>,
    /// Where the home reaches the place.
    pub home_at: WalkSite,
    /// Where the mirror reads the place above it, when it does.
    pub mirror_at: Option<WalkSite>,
}

/// A filter of the home that a mirror does not apply where it reads the keys or items the filter
/// decides on.
pub struct MissingFilter {
    /// The place the filter tests.
    pub tested: Vec<Step>,
    pub test: FilterTest,
    /// Where the home makes the test.
    pub home_at: WalkSite,
    /// Where the mirror reads the keys or items the filter decides on.
    pub mirror_at: Option<WalkSite>,
    /// The mirror tests the place for membership in a set without some of the members the
    /// home's test has: its test, and the members it lacks.
    pub fewer: Option<(WalkSite, Vec<LiteralValue>)>,
}

/// The place of the keys or items a test of `tested` decides on: `tested` up to its last `*`,
/// and the steps below it.
fn anchor_of(tested: &[Step]) -> Option<(&[Step], &[Step])> {
    let last = tested.iter().rposition(|s| *s == Step::Any)?;
    Some(tested.split_at(last + 1))
}

/// The project functions a walk entry names.
fn functions_named(
    index: &ProjectIndex,
    entry: &WalkEntry,
) -> Result<Vec<FuncKey>, RuleConfigError> {
    let matcher = FunctionMatcher::place(entry.function(), "walk-mirrors")?;
    let found: BTreeSet<&FuncKey> = (index.files.values())
        .flat_map(|f| f.functions.keys())
        .filter(|k| matcher.matches(k))
        .collect();
    Ok(found.into_iter().cloned().collect())
}

/// Where a walk of `entry` starts in the function `func`: the parameter `document` names (the
/// first one after `self` by default) holding the place `at`, and the constants of `arguments`.
fn start_of(
    decls: &ProjectDecls,
    rule: &str,
    entry: &WalkEntry,
    func: &FuncKey,
) -> Result<Option<WalkStart>, RuleConfigError> {
    decls
        .function_decl(func)
        .map(|decl| start_in(decl, rule, entry, func))
        .transpose()
}

/// [`start_of`] in the function `func` declared as `decl`.
fn start_in(
    decl: &heki_effect::FunctionDecl,
    rule: &str,
    entry: &WalkEntry,
    func: &FuncKey,
) -> Result<WalkStart, RuleConfigError> {
    let param = |name: &str| {
        (decl.param_names.iter().position(|p| p == name))
            .and_then(|p| u8::try_from(p).ok())
            .ok_or_else(|| RuleConfigError::WalkParameter {
                contract: rule.to_owned(),
                function: func.fqn(),
                parameter: name.to_owned(),
            })
    };
    let first = u8::from(decl.is_method && !decl.is_staticmethod);
    let table = entry.table();
    let document = match table.document.as_deref() {
        Some(name) => param(name)?,
        None if usize::from(first) < decl.param_names.len() => first,
        None => {
            return Err(RuleConfigError::WalkDocument {
                contract: rule.to_owned(),
                function: func.fqn(),
            });
        }
    };
    let at = table.at.iter().map(|k| step_of(k)).collect();
    let mut arguments = Vec::new();
    for (name, value) in &table.arguments {
        arguments.push((param(name)?, argument_fact(value)));
    }
    Ok(WalkStart {
        func: func.clone(),
        document,
        at,
        arguments,
    })
}

/// What the walks of `entry` reach together.
fn walk_entry(
    walks: &Walks<'_>,
    decls: &ProjectDecls,
    rule: &str,
    entry: &WalkEntry,
    funcs: &[FuncKey],
) -> Result<Walked, RuleConfigError> {
    let mut walked = Walked::default();
    for func in funcs {
        if let Some(start) = start_of(decls, rule, entry, func)? {
            heki_ir::walk::Join::join(&mut walked, &walks.walk_from(&start));
        }
    }
    Ok(walked)
}

/// The step a key of the configuration names: `*` any key or item.
fn step_of(key: &str) -> Step {
    match key {
        "*" => Step::Any,
        k => Step::Key(k.to_owned()),
    }
}

/// The places a mirror reaches, as a tree of their keys: a place of the home is looked up along
/// its own keys, so the comparison costs the home's places times their keys, not times the
/// mirror's places too. A mirror's `*` stands for any key, a home's `*` only for a mirror's `*`.
struct Reached<'w> {
    nodes: Vec<ReachedNode<'w>>,
}

#[derive(Default)]
struct ReachedNode<'w> {
    next: BTreeMap<&'w Step, usize>,
    /// The mirror reads the place ending here, or is handed it.
    read: bool,
    /// The first read of the place ending here.
    site: Option<&'w WalkSite>,
    /// A recursive call of the mirror goes on at the place ending here.
    deep: bool,
    /// The tests the mirror makes of the keys or items ending here, or of a place below them
    /// (the steps below, the test, and where it makes it).
    tests: Vec<(&'w [Step], &'w FilterTest, &'w WalkSite)>,
}

impl<'w> Reached<'w> {
    fn new(mirror: &'w Walked, handed: &'w [Vec<Step>]) -> Self {
        let mut tree = Reached {
            nodes: vec![ReachedNode::default()],
        };
        for (place, site) in &mirror.reads {
            let n = tree.insert(place);
            tree.nodes[n].read = true;
            tree.nodes[n].site = Some(site);
        }
        for place in handed {
            let n = tree.insert(place);
            tree.nodes[n].read = true;
        }
        for place in mirror.recursive.keys() {
            let n = tree.insert(place);
            tree.nodes[n].deep = true;
        }
        for ((tested, test), site) in &mirror.filters {
            if let Some((anchor, below)) = anchor_of(tested) {
                let n = tree.insert(anchor);
                tree.nodes[n].tests.push((below, test, site));
            }
        }
        tree
    }

    /// The nodes standing for `place`, key by key.
    fn along(&self, place: &[Step]) -> Vec<usize> {
        let mut nodes = vec![0];
        for step in place {
            nodes = self.below(&nodes, step);
        }
        nodes
    }

    fn insert(&mut self, place: &'w [Step]) -> usize {
        let mut n = 0;
        for step in place {
            let fresh = self.nodes.len();
            n = *self.nodes[n].next.entry(step).or_insert(fresh);
            if n == fresh {
                self.nodes.push(ReachedNode::default());
            }
        }
        n
    }

    /// The nodes one `step` below the nodes `from`.
    fn below(&self, from: &[usize], step: &Step) -> Vec<usize> {
        let keys: &[&Step] = match step {
            Step::Key(_) => &[step, &Step::Any],
            Step::Any => &[&Step::Any],
        };
        let next = move |n: usize| keys.iter().filter_map(move |k| self.nodes[n].next.get(*k));
        from.iter().flat_map(|&n| next(n)).copied().collect()
    }
}

/// Whether an `ignore` entry covers `place` or a place above it.
fn ignored(place: &[Step], ignore: &[Vec<String>]) -> bool {
    ignore.iter().any(|keys| {
        keys.len() <= place.len()
            && keys.iter().zip(place).all(|(k, p)| match p {
                Step::Key(p) => k == "*" || k == p,
                Step::Any => k == "*",
            })
    })
}

/// The size of the walk facts of the index: the budget of its walks.
fn walk_units(index: &ProjectIndex) -> usize {
    let facts = (index.files.values())
        .flat_map(|f| f.functions.values())
        .filter_map(|s| s.walks.as_deref());
    facts
        .map(|w| 1 + w.reads.len() + w.calls.len() + w.filters.len())
        .sum()
}

/// The members of the set a test of membership names: its literals, or those of the module's
/// constant it names. `None` for another test, and for a constant whose members heki does not
/// know.
fn members_of(index: &ProjectIndex, test: &FilterTest) -> Option<Vec<LiteralValue>> {
    match test {
        FilterTest::OneOf(items) => Some(items.clone()),
        FilterTest::InConstant(fqn) => {
            let (module, name) = fqn.rsplit_once('.')?;
            let body = FuncKey {
                module: module.to_owned(),
                qualname: "<module>".to_owned(),
            };
            let facts = index.summary(&body)?.walks.as_deref()?;
            let at = (facts.constants)
                .binary_search_by(|(n, _)| n.as_str().cmp(name))
                .ok()?;
            Some(facts.constants[at].1.clone())
        }
        _ => None,
    }
}

/// Whether the constants a mirror hands a predicate may be those the home hands it: each
/// parameter both name holds a literal both share, or a value neither knows the literal of.
fn constants_match(home: &[(u8, ArgFact)], mirror: &[(u8, ArgFact)]) -> bool {
    home.iter().all(|(p, h)| {
        let m = mirror.iter().find(|(q, _)| q == p).map(|(_, m)| m);
        match (h.literal.as_ref(), m.and_then(|m| m.literal.as_ref())) {
            (Some(h), Some(m)) => h == m,
            _ => true,
        }
    })
}

/// Compare the mirrors of `rule` with its home.
pub fn compare(
    index: &ProjectIndex,
    decls: &ProjectDecls,
    rule: &WalkMirrorRule,
) -> Result<WalkComparison, RuleConfigError> {
    let missing = |key| RuleConfigError::WalkKey {
        contract: rule.name.clone(),
        key,
    };
    let Some(home_entry) = &rule.home else {
        return Err(missing("home"));
    };
    if rule.mirrors.is_empty() {
        return Err(missing("mirrors"));
    }
    let summary_of = |k: &FuncKey| index.summary(k);
    let ends = (rule.ends_at.iter())
        .map(|e| FunctionMatcher::entry(e, "walk-mirrors.ends-at", Overrides::ByBases, false))
        .collect::<Result<Vec<_>, _>>()?;
    let is_end = |k: &FuncKey| {
        ends.iter()
            .any(|m| m.matches(k) || m.overrides_in(decls, k))
    };
    let no_end = |_: &FuncKey| false;
    let units = walk_units(index);
    let home_walks = Walks::new(&summary_of, &is_end, units);
    let mirror_walks = Walks::new(&summary_of, &no_end, units);
    let home = functions_named(index, home_entry)?;
    let home_walked = walk_entry(&home_walks, decls, &rule.name, home_entry, &home)?;
    let mut places = if rule.ends_at.is_empty() {
        home_walked.reads.clone()
    } else {
        let mut places = home_walked.ends.clone();
        let mut to_an_end: BTreeMap<&FuncKey, bool> = BTreeMap::new();
        for (place, (site, func)) in &home_walked.recursive {
            if *(to_an_end.entry(func)).or_insert_with(|| home_walks.walks_to_an_end(func)) {
                places.entry(place.clone()).or_insert_with(|| site.clone());
            }
        }
        places
    };
    // A `$ref` the home reads on the way to a place is part of the walk.
    let reference = Step::Key("$ref".to_owned());
    let on_the_way: BTreeSet<Vec<Step>> = (places.keys())
        .flat_map(|p| (0..=p.len()).map(move |i| p[..i].to_vec()))
        .collect();
    for prefix in on_the_way {
        let mut place = prefix;
        place.push(reference.clone());
        if let Some(site) = home_walked.reads.get(&place) {
            places.entry(place).or_insert_with(|| site.clone());
        }
    }
    places.retain(|p, _| !p.is_empty() && !ignored(p, &rule.ignore));
    if home_walked.open {
        places.clear();
    }
    // The filters on the way to a place: of the keys or items of a place above one or at one.
    let on_the_way: BTreeSet<&[Step]> = (places.keys())
        .flat_map(|p| (1..=p.len()).map(move |i| &p[..i]))
        .collect();
    let filters: BTreeMap<(Vec<Step>, FilterTest), WalkSite> = (home_walked.filters.iter())
        .filter(|((tested, _), _)| {
            anchor_of(tested).is_some_and(|(anchor, _)| on_the_way.contains(anchor))
                && !tested.contains(&reference)
                && !ignored(tested, &rule.ignore)
        })
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let members = |test: &FilterTest| members_of(index, test);
    let mut mirrors = Vec::new();
    for entry in &rule.mirrors {
        for func in functions_named(index, entry)? {
            let walked = walk_entry(
                &mirror_walks,
                decls,
                &rule.name,
                entry,
                std::slice::from_ref(&func),
            )?;
            let name = (index.summary(&func))
                .and_then(|s| s.walks.as_deref())
                .map(|w| w.name);
            // The mirror is handed the place it starts at: the keys on the way are reached.
            let at = entry.table().at;
            let handed: Vec<Vec<Step>> = (1..=at.len())
                .map(|i| at[..i].iter().map(|k| step_of(k)).collect())
                .collect();
            let tree = Reached::new(&walked, &handed);
            let (missing, unfiltered) = if walked.open {
                (Vec::new(), Vec::new())
            } else {
                let missing = missing_places(&places, &home_walked, &tree);
                let unfiltered = missing_filters(&filters, &missing, &tree, &members);
                (missing, unfiltered)
            };
            mirrors.push(MirrorComparison {
                missing,
                unfiltered,
                open: walked.open,
                func,
                name,
            });
        }
    }
    Ok(WalkComparison {
        home,
        places,
        filters,
        mirrors,
        open: home_walked.open,
    })
}

/// The tests a mirror makes where it reads the keys or items of one anchor, each with its
/// members, and where it reads them first: `None` where it reads none.
type MirrorTests<'t> = Option<(
    Option<&'t WalkSite>,
    BTreeSet<&'t FilterTest>,
    Vec<(&'t FilterTest, &'t WalkSite, Option<Vec<LiteralValue>>)>,
)>;

/// The filters of `filters` the mirror does not apply where it reads the keys or items they
/// decide on, none at or below a place it misses. The mirror's tests at an anchor are found
/// once for all the home's tests there.
fn missing_filters<'t>(
    filters: &BTreeMap<(Vec<Step>, FilterTest), WalkSite>,
    missing: &[MissingPlace],
    tree: &Reached<'t>,
    members: &dyn Fn(&FilterTest) -> Option<Vec<LiteralValue>>,
) -> Vec<MissingFilter> {
    let missed: BTreeSet<&[Step]> = missing.iter().map(|m| m.place.as_slice()).collect();
    let mut at_anchor: BTreeMap<(&[Step], &[Step]), MirrorTests<'t>> = BTreeMap::new();
    let mut out = Vec::new();
    for ((tested, test), home_at) in filters {
        let Some((anchor, below)) = anchor_of(tested) else {
            continue;
        };
        if (1..=anchor.len()).any(|i| missed.contains(&anchor[..i])) {
            continue;
        }
        let found = at_anchor.entry((anchor, below)).or_insert_with(|| {
            let nodes = tree.along(anchor);
            let read = nodes.iter().any(|&n| tree.nodes[n].read);
            read.then(|| {
                let first = nodes.iter().filter_map(|&n| tree.nodes[n].site).min();
                let tests: Vec<_> = (nodes.iter())
                    .flat_map(|&n| &tree.nodes[n].tests)
                    .filter(|(at, ..)| *at == below)
                    .map(|(_, t, site)| (*t, *site, members(t)))
                    .collect();
                (first, tests.iter().map(|(t, ..)| *t).collect(), tests)
            })
        });
        let Some((mirror_at, same, tests)) = &*found else {
            continue;
        };
        let home = members(test);
        let made = |(t, _, m): &(&FilterTest, &WalkSite, Option<Vec<LiteralValue>>)| {
            same_test((test, home.as_deref()), (t, m.as_deref()))
        };
        if same.contains(test) || tests.iter().any(made) {
            continue;
        }
        // The mirror's test of membership lacking the fewest of the home's members.
        let fewer = home.and_then(|home| {
            (tests.iter())
                .filter_map(|(_, site, mirror)| {
                    let mirror = mirror.as_ref()?;
                    let lacking: Vec<LiteralValue> = (home.iter())
                        .filter(|m| !mirror.contains(m))
                        .cloned()
                        .collect();
                    Some(((*site).clone(), lacking))
                })
                .min_by_key(|(site, lacking)| (lacking.len(), site.clone()))
        });
        out.push(MissingFilter {
            tested: tested.clone(),
            test: test.clone(),
            home_at: home_at.clone(),
            mirror_at: mirror_at.cloned(),
            fewer,
        });
    }
    out
}

/// Whether the mirror's test `mirror` makes the home's test `home`, each with its members: the
/// same literals at least (a prefix, a suffix, a member), a predicate called with the same
/// constants, or the same constant set. A set whose members heki does not know makes any other
/// test of membership.
fn same_test(
    (home, home_members): (&FilterTest, Option<&[LiteralValue]>),
    (mirror, mirror_members): (&FilterTest, Option<&[LiteralValue]>),
) -> bool {
    match (home, mirror) {
        (FilterTest::Prefix(h), FilterTest::Prefix(m))
        | (FilterTest::Suffix(h), FilterTest::Suffix(m)) => h.iter().all(|t| m.contains(t)),
        (
            FilterTest::Call {
                callee: h,
                constants: hc,
            },
            FilterTest::Call {
                callee: m,
                constants: mc,
            },
        ) => h == m && constants_match(hc, mc),
        (
            FilterTest::OneOf(_) | FilterTest::InConstant(_),
            FilterTest::OneOf(_) | FilterTest::InConstant(_),
        ) => match (home_members, mirror_members) {
            (Some(h), Some(m)) => h.iter().all(|t| m.contains(t)),
            _ => true,
        },
        _ => false,
    }
}

/// The places of `places` the mirror's walk misses, each at the first of its keys the mirror
/// does not read, a place below one already missing left out.
fn missing_places(
    places: &BTreeMap<Vec<Step>, WalkSite>,
    home: &Walked,
    tree: &Reached<'_>,
) -> Vec<MissingPlace> {
    let mut ordered: Vec<(&Vec<Step>, &WalkSite)> = places.iter().collect();
    ordered.sort_by(|a, b| (a.0.len(), a.0).cmp(&(b.0.len(), b.0)));
    let mut out: Vec<MissingPlace> = Vec::new();
    let mut missed: BTreeSet<&[Step]> = BTreeSet::new();
    for (place, site) in ordered {
        // The mirror's nodes standing for the place's first keys, key by key: the first key no
        // read stands for is missing, unless a recursive call goes on above it.
        let mut nodes = vec![0];
        let mut deep = tree.nodes[0].deep;
        let mut first = None;
        for (i, step) in place.iter().enumerate() {
            let below = tree.below(&nodes, step);
            deep |= below.iter().any(|&n| tree.nodes[n].deep);
            if first.is_none() && !below.iter().any(|&n| tree.nodes[n].read) {
                first = Some((i + 1, nodes));
            }
            nodes = below;
        }
        // A place the mirror reads is reached, though no read stands for a place above it (a
        // helper's result read on, when the helper reads nothing there itself).
        let read = nodes.iter().any(|&n| tree.nodes[n].read);
        let Some((first, above)) = first.filter(|_| !deep && !read) else {
            continue;
        };
        let missing = &place[..first];
        if (1..=first).any(|i| missed.contains(&place[..i])) {
            continue;
        }
        missed.insert(missing);
        let mirror_at = (above.iter())
            .filter_map(|&n| tree.nodes[n].site)
            .min()
            .cloned();
        let home_at = (home.reads.get(missing))
            .or_else(|| home.ends.get(missing))
            .unwrap_or(site)
            .clone();
        out.push(MissingPlace {
            place: missing.to_vec(),
            home_at,
            mirror_at,
        });
    }
    out
}

/// The function's name in reports: its qualname.
fn shown(func: &FuncKey) -> &str {
    &func.qualname
}

pub(crate) fn run(cx: &CheckContext<'_>, out: &mut Vec<Diagnostic>) -> Result<(), RuleConfigError> {
    let enabled = cx.selection.is_enabled("MUT209");
    for (c, rule) in (cx.config.walk_mirrors.iter().enumerate()).filter(|_| enabled) {
        let compared = compare(cx.index, cx.decls, rule)?;
        for mirror in &compared.mirrors {
            for missing in &mirror.missing {
                _ = report(cx, (c, rule), &compared.home, mirror, missing, out);
            }
            for unfiltered in &mirror.unfiltered {
                _ = report_filter(cx, (c, rule), &compared.home, mirror, unfiltered, out);
            }
        }
    }
    Ok(())
}

/// Report `missing` at the mirror's read of the place above it, else at the mirror's name.
fn report(
    cx: &CheckContext<'_>,
    (c, rule): (usize, &WalkMirrorRule),
    homes: &[FuncKey],
    mirror: &MirrorComparison,
    missing: &MissingPlace,
    out: &mut Vec<Diagnostic>,
) -> Option<()> {
    let home = homes.first()?;
    let (last, parent) = missing.place.split_last()?;
    let (func, span) = (missing.mirror_at.as_ref())
        .map(|site| (site.func.clone(), site.span))
        .or_else(|| Some((mirror.func.clone(), mirror.name?)))?;
    let path = cx.index.file_of(&func)?;
    let home_path = cx.index.file_of(&missing.home_at.func)?;
    let of = if parent.is_empty() {
        "the document".to_owned()
    } else {
        format!("`{}`", place_text(parent))
    };
    let what = match last {
        Step::Key(k) => format!("`{k}` of {of}"),
        Step::Any => format!("the keys or items of {of}"),
    };
    let message = heki_ast::text![
        format!(
            "`{}` does not read {what}, which `{}` reads ({}:",
            shown(&mirror.func),
            shown(home),
            cx.rel_path(home_path),
        ),
        cx.line(home_path, missing.home_at.span),
        format!(") (contract {})", heki_env::contract_label(&rule.name)),
    ];
    let target = format!("{}:{}", rule.name, place_text(&missing.place));
    let related = cx.related_at(
        home_path,
        missing.home_at.span,
        format!(
            "`{}` reads `{}` here",
            shown(home),
            place_text(&missing.place)
        ),
    );
    let d = cx.emit_in(
        out,
        "MUT209",
        path,
        span,
        &func.qualname,
        target,
        message,
        rule.message.clone(),
        &[],
    )?;
    d.contracts = vec![u32::try_from(c).unwrap_or(u32::MAX)];
    d.related.push(related);
    Some(())
}

/// Report `unfiltered` at the mirror's test of fewer members, else at its read of the keys or
/// items the filter decides on.
fn report_filter(
    cx: &CheckContext<'_>,
    (c, rule): (usize, &WalkMirrorRule),
    homes: &[FuncKey],
    mirror: &MirrorComparison,
    unfiltered: &MissingFilter,
    out: &mut Vec<Diagnostic>,
) -> Option<()> {
    let home = homes.first()?;
    let at = (unfiltered.fewer.as_ref().map(|(site, _)| site))
        .or(unfiltered.mirror_at.as_ref())
        .cloned()
        .or_else(|| {
            Some(WalkSite {
                func: mirror.func.clone(),
                span: mirror.name?,
            })
        })?;
    let path = cx.index.file_of(&at.func)?;
    let home_path = cx.index.file_of(&unfiltered.home_at.func)?;
    let home_test = cx.excerpt(home_path, unfiltered.home_at.span);
    let tested = place_text(&unfiltered.tested);
    let message = match &unfiltered.fewer {
        Some((site, lacking)) => {
            let lacking: Vec<String> = lacking
                .iter()
                .map(|m| format!("`{}`", literal_text(m)))
                .collect();
            let verb = if lacking.len() == 1 { "is" } else { "are" };
            heki_ast::text![
                format!("`{}` tests `{tested}` with `", shown(&mirror.func)),
                cx.excerpt(path, site.span),
                format!("`, `{}` with `", shown(home)),
                home_test.clone(),
                format!("` ({}:", cx.rel_path(home_path)),
                cx.line(home_path, unfiltered.home_at.span),
                format!(
                    "): {} {verb} missing (contract {})",
                    lacking.join(", "),
                    heki_env::contract_label(&rule.name)
                ),
            ]
        }
        None => {
            let (anchor, _) = anchor_of(&unfiltered.tested)?;
            let parent = &anchor[..anchor.len() - 1];
            let of = if parent.is_empty() {
                "the document".to_owned()
            } else {
                format!("`{}`", place_text(parent))
            };
            heki_ast::text![
                format!(
                    "`{}` iterates {of} without the filter `{}` applies there: `",
                    shown(&mirror.func),
                    shown(home)
                ),
                home_test.clone(),
                format!("` ({}:", cx.rel_path(home_path)),
                cx.line(home_path, unfiltered.home_at.span),
                format!(") (contract {})", heki_env::contract_label(&rule.name)),
            ]
        }
    };
    let mut target = heki_ast::text::KeyText::from(format!("{}:{tested}:", rule.name));
    target.append(home_test);
    let related = cx.related_at(
        home_path,
        unfiltered.home_at.span,
        format!("`{}` tests `{tested}` here", shown(home)),
    );
    let d = cx.emit_in(
        out,
        "MUT209",
        path,
        at.span,
        &at.func.qualname,
        target,
        message,
        rule.message.clone(),
        &[],
    )?;
    d.contracts = vec![u32::try_from(c).unwrap_or(u32::MAX)];
    d.related.push(related);
    Some(())
}

/// A literal as a report shows it: a string as its text.
fn literal_text(literal: &LiteralValue) -> String {
    match literal {
        LiteralValue::Str(s) => s.clone(),
        LiteralValue::Int(n) => n.to_string(),
        LiteralValue::Float(f) => f.to_string(),
        LiteralValue::Bool(true) => "True".to_owned(),
        LiteralValue::Bool(false) => "False".to_owned(),
    }
}

/// [`compare`] of the contract `name` of `config`, for `heki inspect --walk`.
pub fn comparison_of(
    config: &HekiConfig,
    index: &ProjectIndex,
    decls: &ProjectDecls,
    name: &str,
) -> Option<Result<WalkComparison, RuleConfigError>> {
    let rule = config.walk_mirrors.iter().find(|r| r.name == name)?;
    Some(compare(index, decls, rule))
}
