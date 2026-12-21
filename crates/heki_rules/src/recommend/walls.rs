//! `effect-boundaries` candidate generation: zero-violation walls around event-loop and
//! environment-free scopes, plus token-concentrated walls (`blocking-db`, `blocking-net`,
//! `blocking-fs`) where >= 90% of a package's sites live in a small owner set with 0–3 outliers.

use super::contracts::{
    Candidate, Entry, MIN_SCOPE_FUNCTIONS, Seen, defined_functions, is_synthetic,
};
use super::scopes::{
    self, body_reaches_no_blocking_call, body_reads_no_environment, is_module_body,
};
use crate::CheckContext;
use crate::census::ModuleUse;
use crate::contracts::{Declared, Wall};
use crate::mut_rules::{FunctionMatcher, Overrides};
use crate::names_module_literally;
use crate::selection::RuleSelection;
use heki_effect::{FuncKey, ProjectIndex};
use heki_env::{EffectBoundaryRule, FunctionEntry, HekiConfig, ScopeEntry, with_defaults};
use heki_kb::ExecEffectKind;
use rustc_hash::{FxHashMap, FxHashSet};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// The most outlier functions a token-concentrated effect boundary may exclude and surface.
pub(super) const MAX_CONCENTRATED_OUTLIERS: usize = 3;

/// The most owner buckets (subpackages/modules) a concentrated wall may carve out of a package.
const MAX_OWNER_BUCKETS: usize = 3;

/// The execution-effect tokens considered for concentration-based boundaries.
pub(super) const CONCENTRATED_WALLS: [(Wall, ExecEffectKind); 3] = [
    (Wall::BlockingDb, ExecEffectKind::BlockingDb),
    (Wall::BlockingNet, ExecEffectKind::BlockingNet),
    (Wall::BlockingFs, ExecEffectKind::BlockingFs),
];

/// What the `effect-boundaries` candidates are drawn from: the modules of the program's code
/// (`modules`, without the modules holding test code, `test_modules`), the calls between them,
/// and the boundaries the configuration declares.
pub(super) struct Walls<'a> {
    pub(super) cx: &'a CheckContext<'a>,
    pub(super) index: &'a ProjectIndex,
    pub(super) cfg: &'a HekiConfig,
    pub(super) modules: &'a [&'a ModuleUse<'a>],
    pub(super) test_modules: &'a FxHashSet<&'a str>,
    pub(super) declared: &'a Declared,
    pub(super) selection: &'a RuleSelection,
    pub(super) root: &'a Path,
}

impl Wall {
    /// The family a boundary's `forbid` is of.
    pub(super) fn of(boundary: &EffectBoundaryRule) -> Option<Self> {
        (Self::ALL.into_iter()).find(|w| boundary.forbid.iter().any(|t| t == w.forbid()))
    }

    /// What a boundary of the family keeps out, as its name says it.
    pub(super) fn without(self) -> &'static str {
        match self {
            Self::Blocking => "blocking calls",
            Self::BlockingDb => "blocking database calls",
            Self::BlockingNet => "blocking network calls",
            Self::BlockingFs => "blocking filesystem calls",
            Self::Environment => "environment reads",
        }
    }

    /// What a boundary of the family keeps, and how a change crossing it keeps it instead, as
    /// the start of its `message`.
    pub(super) fn message(self) -> &'static str {
        match self {
            Self::Blocking => {
                "no function here reaches a blocking call: await an async client or move the call \
                 out of these modules"
            }
            Self::BlockingDb => {
                "no function here reaches a blocking database call: move database access into the \
                 excluded database modules"
            }
            Self::BlockingNet => {
                "no function here reaches a blocking network call: move network calls into the \
                 excluded network modules"
            }
            Self::BlockingFs => {
                "no function here reaches a blocking filesystem call: move filesystem access into \
                 the excluded I/O modules"
            }
            Self::Environment => {
                "no function here reads the environment it runs in: pass the value in as an \
                 argument"
            }
        }
    }
}

/// What a boundary keeps out, as its name says it.
pub(super) fn without(boundary: &EffectBoundaryRule) -> &'static str {
    Wall::of(boundary).map_or("", Wall::without)
}

/// What a boundary block keeps out of its scopes, as one access, from its entry as the report
/// holds it: the noun, and the noun with its article.
pub(super) fn kept_out(
    entry: &serde_json::Map<String, serde_json::Value>,
) -> (&'static str, &'static str) {
    let has = |token: &str| {
        (entry.get("forbid").and_then(|v| v.as_array()))
            .is_some_and(|f| f.iter().any(|t| t == token))
    };
    if has(Wall::Environment.forbid()) {
        ("environment read", "an environment read")
    } else if has(Wall::BlockingDb.forbid()) {
        ("blocking database call", "a blocking database call")
    } else if has(Wall::BlockingNet.forbid()) {
        ("blocking network call", "a blocking network call")
    } else if has(Wall::BlockingFs.forbid()) {
        ("blocking filesystem call", "a blocking filesystem call")
    } else {
        ("blocking call", "a blocking call")
    }
}

impl<'a> Walls<'a> {
    /// The candidates forbidding every blocking effect ([`Self::scopes`]), none for a scope no
    /// function of which runs on an event loop (`on_event_loop`): a wall against blocking calls
    /// guards an event loop. With them, how many modules those scopes held and every function
    /// covered by the kept blocking scopes.
    pub(super) fn blocking(
        &self,
        on_event_loop: &FxHashSet<FuncKey>,
    ) -> (Vec<Candidate>, usize, FxHashSet<&'a FuncKey>) {
        let mut scopes = self.scopes(Wall::Blocking, |m| m.blocking.is_empty());
        let mut off_loop = 0;
        scopes.retain(|_, members| {
            let on_loop =
                (members.iter().flat_map(|m| &m.functions)).any(|f| on_event_loop.contains(*f));
            if !on_loop {
                off_loop += members.len();
            }
            on_loop
        });
        let covered: FxHashSet<&'a FuncKey> = scopes
            .values()
            .flat_map(|members| members.iter().flat_map(|m| m.functions.iter().copied()))
            .collect();
        (self.candidates(Wall::Blocking, scopes), off_loop, covered)
    }

    /// The candidates forbidding `reads-environment` ([`Self::scopes`]), around modules none of
    /// whose functions reaches a read of the environment, with the bodies of those whose body
    /// reaches none. None when no module of the program's code reaches one: such a wall would
    /// keep nothing apart. With them, the functions reaching one, module bodies included, and the
    /// modules defining them.
    pub(super) fn environment(&self) -> (Vec<Candidate>, (usize, usize)) {
        let readers: Vec<&ModuleUse<'_>> = (self.modules.iter().copied())
            .filter(|m| !m.environment.is_empty())
            .collect();
        let functions = (readers.iter().flat_map(|m| &m.environment))
            .filter(|f| is_module_body(f) || !is_synthetic(f))
            .count();
        if readers.is_empty() {
            return (Vec::new(), (0, 0));
        }
        let scopes = self.scopes(Wall::Environment, |m| {
            m.environment.iter().all(|f| is_module_body(f))
        });
        (
            self.candidates(Wall::Environment, scopes),
            (functions, readers.len()),
        )
    }

    /// Token-concentrated boundaries for `wall` (`blocking-db`, `blocking-net`, `blocking-fs`):
    /// within each top-level package that uses the effect, if >= 90% of functions reaching it live
    /// in a small minority of buckets (subpackages/modules) with 0–3 outlier functions elsewhere,
    /// propose a package-wide wall excluding the owner buckets (and any 1–3 outliers). Skips
    /// packages whose guarded functions are already covered by `blocking_covered` or declared
    /// contracts.
    pub(super) fn concentrated(
        &self,
        wall: Wall,
        effect: ExecEffectKind,
        blocking_covered: &FxHashSet<&'a FuncKey>,
    ) -> Vec<Candidate> {
        let mut unsafe_prefixes: FxHashSet<&'a str> = FxHashSet::default();
        let mut mark_unsafe = |name: &'a str| {
            unsafe_prefixes.insert(name);
            for (dot, _) in name.match_indices('.') {
                unsafe_prefixes.insert(&name[..dot]);
            }
        };
        for &t in self.test_modules {
            mark_unsafe(t);
        }
        let mut by_root: BTreeMap<&'a str, Vec<&'a ModuleUse<'a>>> = BTreeMap::new();
        for &m in self.modules {
            if names_module_literally(m.module) {
                by_root.entry(top_package(m.module)).or_default().push(m);
            } else {
                mark_unsafe(m.module);
            }
        }
        let mut built: Vec<(Candidate, Vec<&'a FuncKey>)> = Vec::new();
        for (root, members) in by_root {
            if members.len() < 2 {
                continue;
            }
            if let Some(pair) = self.concentrated_package(
                wall,
                effect,
                root,
                &members,
                blocking_covered,
                &unsafe_prefixes,
            ) {
                built.push(pair);
            }
        }
        if built.is_empty() {
            return Vec::new();
        }
        // Populate `audience` across all concentrated candidates in a single pass over project
        // call sites, avoiding quadratic rescanning on monorepos with many packages.
        let mut scope_of: FxHashMap<&FuncKey, usize> = FxHashMap::default();
        for (idx, (_, fns)) in built.iter().enumerate() {
            for &f in fns {
                scope_of.insert(f, idx);
            }
        }
        for file in self.index.files.values() {
            for site in &file.call_sites {
                let from = scope_of.get(&site.caller).copied();
                for callee in site.project_callees() {
                    if let Some(&idx) = scope_of.get(&callee.callee)
                        && from != Some(idx)
                    {
                        built[idx]
                            .0
                            .seen
                            .audience
                            .insert(site.caller.module.clone());
                    }
                }
            }
        }
        built.into_iter().map(|(c, _)| c).collect()
    }

    fn concentrated_package(
        &self,
        wall: Wall,
        effect: ExecEffectKind,
        root: &'a str,
        members: &[&'a ModuleUse<'a>],
        blocking_covered: &FxHashSet<&'a FuncKey>,
        unsafe_prefixes: &FxHashSet<&'a str>,
    ) -> Option<(Candidate, Vec<&'a FuncKey>)> {
        let mut buckets: BTreeMap<&'a str, Vec<&'a ModuleUse<'a>>> = BTreeMap::new();
        for &m in members {
            buckets.entry(second_level(m.module)).or_default().push(m);
        }
        if buckets.len() < 2 {
            return None;
        }
        let mut bucket_counts: Vec<(&'a str, usize)> = Vec::new();
        let mut total_effects = 0usize;
        for (&bucket, mods) in &buckets {
            let count: usize = mods
                .iter()
                .map(|m| effect_functions(m, effect).count())
                .sum();
            total_effects += count;
            if count > 0 {
                bucket_counts.push((bucket, count));
            }
        }
        if total_effects == 0 {
            return None;
        }
        bucket_counts.sort_by(|a, b| (Reverse(a.1), a.0).cmp(&(Reverse(b.1), b.0)));
        let max_owners = (buckets.len() / 2).clamp(1, MAX_OWNER_BUCKETS);
        let mut owners: BTreeSet<&'a str> = BTreeSet::new();
        let mut owner_effects = 0usize;
        let mut found = false;
        for &(bucket, count) in bucket_counts.iter().take(max_owners) {
            owners.insert(bucket);
            owner_effects += count;
            let remaining = total_effects - owner_effects;
            if owner_effects * 10 >= total_effects * 9 && remaining <= MAX_CONCENTRATED_OUTLIERS {
                found = true;
                break;
            }
        }
        if !found {
            return None;
        }
        let guarded_modules: Vec<&'a ModuleUse<'a>> = buckets
            .iter()
            .filter(|(b, _)| !owners.contains(*b))
            .flat_map(|(_, mods)| mods.iter().copied())
            .collect();
        let mut outlier_keys: Vec<&'a FuncKey> = guarded_modules
            .iter()
            .flat_map(|m| effect_functions(m, effect))
            .collect();
        outlier_keys.sort_unstable();
        outlier_keys.dedup();
        let outlier_set: FxHashSet<&'a FuncKey> = outlier_keys.iter().copied().collect();
        let guarded_fns: Vec<&'a FuncKey> = defined_functions(&guarded_modules)
            .into_iter()
            .filter(|f| !outlier_set.contains(f))
            .collect();
        if guarded_fns.len() < MIN_SCOPE_FUNCTIONS {
            return None;
        }
        let newly_guarded = guarded_fns
            .iter()
            .filter(|f| !blocking_covered.contains(*f) && !self.declared.bounds(wall, f))
            .count();
        if newly_guarded < MIN_SCOPE_FUNCTIONS {
            return None;
        }
        // Require at least one seen function in the guarded modules so the claim is grounded.
        let any_seen = guarded_modules.iter().any(|m| {
            m.functions
                .iter()
                .any(|f| !outlier_set.contains(f) && m.unseen.binary_search(f).is_err())
        });
        if !any_seen {
            return None;
        }
        // Use a package wildcard only when no test/apart or unspellable module sits below `root`;
        // otherwise emit positive scopes per non-owner bucket so test modules neither trigger
        // unused-allowance failures nor leak into a wildcard when unspellable.
        let (scopes, mut exclude): (Vec<String>, Vec<String>) = if unsafe_prefixes.contains(root) {
            let mut positive = Vec::new();
            for (&bucket, mods) in &buckets {
                if owners.contains(bucket) {
                    continue;
                }
                let has_sub = mods.iter().any(|m| m.module != bucket);
                if bucket != root && has_sub && !unsafe_prefixes.contains(bucket) {
                    positive.push(format!("{bucket}.*"));
                } else {
                    for m in mods {
                        if matches!(
                            m.path.file_name().and_then(|f| f.to_str()),
                            Some("__init__.py" | "__init__.pyi")
                        ) && self
                            .index
                            .files
                            .get(m.path)
                            .is_some_and(crate::unmatched::holds_no_code)
                        {
                            continue;
                        }
                        positive.push(m.module.to_owned());
                    }
                }
            }
            (positive, Vec::new())
        } else {
            let mut excl = Vec::new();
            for &owner in &owners {
                let has_sub = buckets[owner].iter().any(|m| m.module != owner);
                if owner != root && has_sub {
                    excl.push(format!("{owner}.*"));
                } else {
                    excl.push(owner.to_owned());
                }
            }
            (vec![format!("{root}.*")], excl)
        };
        let mut outliers: Vec<String> = Vec::new();
        for f in &outlier_keys {
            let fqn = f.fqn();
            exclude.push(fqn.clone());
            outliers.push(fqn);
        }
        let rule = EffectBoundaryRule {
            scopes: scopes
                .into_iter()
                .map(|s| ScopeEntry::Code(FunctionEntry::from(s)))
                .collect(),
            exclude: exclude.into_iter().map(FunctionEntry::from).collect(),
            forbid: vec![wall.forbid().to_owned()],
            ..EffectBoundaryRule::default()
        };
        // Evaluate the effective boundary after inheriting `effect-boundaries-defaults` and
        // applying both generated and inherited `exclude` entries (including selector tables),
        // inherited `allow-calls`, and `per-file-ignores`, so excluded, allowed, or ignored
        // functions are never counted as guarded evidence.
        let effective = with_defaults(&rule, self.cfg.effect_boundaries_defaults.as_ref());
        let overrides = Overrides::Project(self.cx);
        if self.allow_calls_neutralizes(&effective, wall, effect, members, overrides) {
            return None;
        }
        let effective_scopes = crate::eff_rules::BoundaryScopes::of(&effective, overrides).ok()?;
        let eff201_ignored_mods: FxHashSet<&str> = guarded_modules
            .iter()
            .filter(|m| {
                self.selection
                    .is_ignored_for("EFF201", &crate::project::rel_posix(m.path, self.root))
            })
            .map(|m| m.module)
            .collect();
        let enforceable = |f: &FuncKey| {
            effective_scopes.hold(f) && !eff201_ignored_mods.contains(f.module.as_str())
        };
        let guarded_fns: Vec<&'a FuncKey> =
            guarded_fns.into_iter().filter(|f| enforceable(f)).collect();
        if guarded_fns.len() < MIN_SCOPE_FUNCTIONS {
            return None;
        }
        let newly_guarded = guarded_fns
            .iter()
            .filter(|f| !blocking_covered.contains(*f) && !self.declared.bounds(wall, f))
            .count();
        if newly_guarded < MIN_SCOPE_FUNCTIONS {
            return None;
        }
        let eff_fn_set: FxHashSet<&'a FuncKey> = guarded_fns.iter().copied().collect();
        let eff_seen = guarded_modules.iter().any(|m| {
            m.functions
                .iter()
                .any(|f| eff_fn_set.contains(f) && m.unseen.binary_search(f).is_err())
        });
        if !eff_seen {
            return None;
        }
        let effective_modules: BTreeSet<String> =
            guarded_fns.iter().map(|f| f.module.clone()).collect();
        let unseen: BTreeSet<String> = guarded_modules
            .iter()
            .flat_map(|m| {
                m.unseen
                    .iter()
                    .filter(|f| !outlier_set.contains(*f) && enforceable(f))
            })
            .map(|f| f.fqn())
            .collect();
        let label = format!("{root} without {}", wall.without());
        Some((
            Candidate {
                entry: Entry::Boundary(rule),
                name: label.clone(),
                full_name: label,
                module: root.to_owned(),
                seen: Seen {
                    functions: guarded_fns.iter().map(|f| f.fqn()).collect(),
                    modules: effective_modules,
                    audience: BTreeSet::new(),
                    in_place: false,
                    unseen,
                    through_self: BTreeSet::new(),
                },
                attribute: None,
                method: None,
                shared: None,
                outliers,
                rank: (
                    !outlier_keys.is_empty(),
                    Reverse(guarded_fns.len() * (newly_guarded.max(1))),
                    Reverse(guarded_fns.len()),
                ),
                shown: root.to_owned(),
            },
            guarded_fns,
        ))
    }

    /// Whether inherited `allow-calls` neutralizes `wall` on `members`: either a catch-all
    /// matcher allows arbitrary external calls, or every observed external callee of `effect` in
    /// `members` (or representative stdlib/ecosystem callees of `wall`) is allowed.
    fn allow_calls_neutralizes(
        &self,
        effective: &EffectBoundaryRule,
        wall: Wall,
        effect: ExecEffectKind,
        members: &[&'a ModuleUse<'a>],
        overrides: Overrides<'_, '_>,
    ) -> bool {
        if effective.allow_calls.is_empty() {
            return false;
        }
        let Ok(matchers) = effective
            .allow_calls
            .iter()
            .map(|e| FunctionMatcher::entry(e, "effect-boundaries.allow-calls", overrides, true))
            .collect::<Result<Vec<_>, _>>()
        else {
            return true;
        };
        let allowed = |sym: &str| {
            matchers
                .iter()
                .any(|m| m.encloses_def(self.cx.decls, sym, sym) || m.encloses_outside(sym))
        };
        if allowed("__heki_probe_pkg__.__heki_probe_fn__") {
            return true;
        }
        let mut observed: Vec<&str> = Vec::new();
        for m in members {
            for f in effect_functions(m, effect) {
                if let Some(callee) = self
                    .index
                    .summary(f)
                    .and_then(|s| s.exec_chains.get(&effect))
                    .and_then(|chain| chain.last())
                    .map(|hop| hop.callee.as_str())
                {
                    observed.push(callee);
                }
            }
        }
        if !observed.is_empty() && observed.iter().all(|sym| allowed(sym)) {
            return true;
        }
        let probes: &[&str] = match wall {
            Wall::BlockingDb => &["sqlite3.connect", "psycopg2.connect"],
            Wall::BlockingNet => &["requests.get", "httpx.get"],
            Wall::BlockingFs => &["builtins.open", "pathlib.Path.read_text"],
            _ => &[],
        };
        !probes.is_empty() && probes.iter().all(|sym| allowed(sym))
    }

    /// The scopes of `wall`'s candidates: each module whose functions are `clear` of its
    /// effects, a package whose every module is as one scope, with at least
    /// [`MIN_SCOPE_FUNCTIONS`] functions. No scope holds a module a declared boundary forbidding
    /// those effects covers, one each function of which reaches code heki does not see, or one
    /// whose name a pattern cannot spell.
    fn scopes(
        &self,
        wall: Wall,
        clear: impl Fn(&ModuleUse<'_>) -> bool,
    ) -> BTreeMap<&'a str, Vec<&'a ModuleUse<'a>>> {
        // A module each function of which reaches code heki does not see gives no ground for the
        // claim: the wall would rest on nothing heki saw.
        let qualifies = |m: &ModuleUse<'_>| {
            clear(m)
                && (m.functions.is_empty()
                    || (m.functions.iter()).any(|f| m.unseen.binary_search(f).is_err()))
                && !m.functions.iter().any(|f| self.declared.bounds(wall, f))
                && names_module_literally(m.module)
        };
        // Per dotted prefix of a module name (the name itself included): the modules at or below
        // it, and how many of them qualify.
        let mut below: BTreeMap<&str, (usize, usize)> = BTreeMap::new();
        for m in self.modules {
            let ok = usize::from(qualifies(m));
            for (end, _) in m.module.match_indices('.').chain([(m.module.len(), "")]) {
                let counts = below.entry(&m.module[..end]).or_default();
                counts.0 += 1;
                counts.1 += ok;
            }
        }
        // Each qualifying module goes into the outermost package (two modules or more) whose every
        // module qualifies, or stands alone.
        let mut scopes: BTreeMap<&str, Vec<&ModuleUse<'_>>> = BTreeMap::new();
        for &m in self.modules.iter().filter(|m| qualifies(m)) {
            let package = (m.module.match_indices('.').map(|(end, _)| end))
                .chain([m.module.len()])
                .map(|end| &m.module[..end])
                .find(|p| matches!(below.get(p), Some(&(all, ok)) if all >= 2 && all == ok));
            scopes
                .entry(package.unwrap_or(m.module))
                .or_default()
                .push(m);
        }
        scopes.retain(|_, members| defined_functions(members).len() >= MIN_SCOPE_FUNCTIONS);
        scopes
    }

    /// The candidates of `wall` around `scopes`, ranked by their functions times the functions
    /// calling into them from outside.
    fn candidates(
        &self,
        wall: Wall,
        scopes: BTreeMap<&'a str, Vec<&'a ModuleUse<'a>>>,
    ) -> Vec<Candidate> {
        // The packages holding test code: a wildcard below one would cover the tests too.
        let holding_tests: FxHashSet<&str> = (self.test_modules.iter())
            .flat_map(|t| t.match_indices('.').map(|(end, _)| &t[..end]))
            .collect();
        // Who calls into each scope from outside it.
        let scope_of: FxHashMap<&FuncKey, usize> = (scopes.values().enumerate())
            .flat_map(|(s, members)| {
                members
                    .iter()
                    .flat_map(|m| &m.functions)
                    .map(move |f| (*f, s))
            })
            .collect();
        let mut callers: Vec<FxHashSet<&FuncKey>> =
            scopes.values().map(|_| FxHashSet::default()).collect();
        for file in self.index.files.values() {
            for site in &file.call_sites {
                let from = scope_of.get(&site.caller);
                for callee in site.project_callees() {
                    if let Some(&s) = scope_of.get(&callee.callee)
                        && from != Some(&s)
                    {
                        callers[s].insert(&site.caller);
                    }
                }
            }
        }
        let name = |scope: &str| format!("{scope} without {}", wall.without());
        scopes
            .into_iter()
            .zip(callers)
            .map(|((scope, members), callers)| {
                let holding = holding_tests.contains(scope);
                let bodies: fn(&&ModuleUse<'_>) -> bool = match wall {
                    Wall::Environment => body_reads_no_environment,
                    Wall::Blocking | Wall::BlockingDb | Wall::BlockingNet | Wall::BlockingFs => {
                        body_reaches_no_blocking_call
                    }
                };
                let patterns = scopes::scope_patterns(scope, &members, holding, bodies);
                let functions = defined_functions(&members);
                Candidate {
                    entry: Entry::Boundary(EffectBoundaryRule {
                        scopes: patterns.into_iter().map(ScopeEntry::Code).collect(),
                        forbid: vec![wall.forbid().to_owned()],
                        ..EffectBoundaryRule::default()
                    }),
                    name: name(scope),
                    full_name: name(scope),
                    module: scope.to_owned(),
                    seen: Seen {
                        functions: functions.iter().map(|f| f.fqn()).collect(),
                        modules: members.iter().map(|m| m.module.to_owned()).collect(),
                        audience: callers.iter().map(|c| c.module.clone()).collect(),
                        in_place: false,
                        // A body is inside a wall against reading the environment when it
                        // reads none, and inside no wall against blocking calls.
                        unseen: (members.iter())
                            .flat_map(|m| {
                                let body =
                                    wall == Wall::Environment && body_reads_no_environment(m);
                                (m.unseen.iter()).filter(move |f| body || !is_module_body(f))
                            })
                            .map(|f| f.fqn())
                            .collect(),
                        through_self: BTreeSet::new(),
                    },
                    attribute: None,
                    method: None,
                    shared: None,
                    outliers: Vec::new(),
                    rank: (
                        false,
                        Reverse(functions.len() * callers.len()),
                        Reverse(functions.len()),
                    ),
                    shown: scope.to_owned(),
                }
            })
            .collect()
    }
}

/// Non-synthetic functions (and `<module>` body) of `m` reaching `effect`.
fn effect_functions<'a>(
    m: &'a ModuleUse<'a>,
    effect: ExecEffectKind,
) -> impl Iterator<Item = &'a FuncKey> {
    m.exec_effects
        .get(&effect)
        .into_iter()
        .flatten()
        .copied()
        .filter(|f| is_module_body(f) || !is_synthetic(f))
}

/// Top-level package name (`app` for `app.db.repo` or `app`).
fn top_package(module: &str) -> &str {
    module.split('.').next().unwrap_or(module)
}

/// Second-level bucket name (`app.db` for `app.db.repo` or `app.db`; `app` for `app`).
fn second_level(module: &str) -> &str {
    let mut dots = module.match_indices('.');
    let _ = dots.next();
    match dots.next() {
        Some((end, _)) => &module[..end],
        None => module,
    }
}
