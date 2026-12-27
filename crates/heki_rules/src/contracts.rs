//! The declared contracts the summaries depend on ([`heki_effect::Contracts`]), built from the
//! configuration: the `readonly-returns` producers (`MUT202`), the `invalidation` contracts
//! (`MUT208`), whether any ownership contract is declared, the names the strict
//! `read-owners` and `call-owners` contracts count unresolved accesses of (`MUT206`, `MUT207`),
//! whether a call contract counts references as calls (`MUT204`, `EFF201`), and what the effect
//! boundaries forbid outside the project (`EFF201`).
//! `heki check` and the LSP engine hand them to the analysis, so a wrapper of a producer and an
//! invalidator reached through calls are known across files without IR.

use crate::eff_rules::{
    BoundaryScopes, CatalogToken, Fact, Forbidden, boundary_reports_unresolved, names_function,
    scope_entries,
};
use crate::gates::tables_of;
use crate::inspect::ContractRole;
use crate::mut_rules::{
    Allowance, AllowanceKeys, ContractClasses, ContractTarget, FunctionMatcher, FunctionMatchers,
    MemberPattern, Overrides, ReadOnlyProducers, References, UnresolvedMode, call_owner_targets,
    entry_matchers, named_part, namespace_form, overrides_in, parse_read_targets, parse_targets,
    patterns, places, project_classes, split_item, summary_call_target,
};
use crate::outside_names::EXTERNAL;
use crate::{
    CheckContext, DottedPattern, NamePart, RuleConfigError, RuleSelection, last_name,
    qualname_spellings, split_last_dot,
};
use heki_diagnostics::Diagnostic;
use heki_effect::{
    Asker, ContractClass, ContractSharing, Contracts, FuncKey, ITEMS_ATTR, OptInFacts,
    OverrideRoles, ProjectDecls, TypedWrites,
};
pub use heki_env::segments::MAX_INVALIDATIONS;
use heki_env::{AttributeEntry, CallOwnerTarget, FunctionEntry, HekiConfig, PassedTo, ScopeEntry};
use heki_kb::{EffectiveEcosystemKb, EnvironmentAccess, EnvironmentWrite};
use heki_semantic::mangling;
use rustc_hash::{FxHashMap, FxHashSet};
use std::sync::{Arc, Mutex, PoisonError};

/// One `invalidation` contract's patterns.
#[derive(Debug)]
pub(crate) struct InvalidationNames {
    /// `targets`: the configured text and its `(class, attr)` patterns.
    targets: Vec<(String, DottedPattern, DottedPattern)>,
    /// `invalidators` and `allowed-writers`, whose selector tables the declarations judge
    /// ([`Overrides::ByBases`]).
    invalidators: Vec<FunctionMatcher>,
    allowed_writers: Vec<FunctionMatcher>,
}

fn names(entries: &[FunctionMatcher], fqn: &str, qualname: &str) -> bool {
    entries.iter().any(|p| p.names_def(fqn, qualname))
}

impl InvalidationNames {
    pub(crate) fn names_invalidator(&self, fqn: &str, qualname: &str) -> bool {
        names(&self.invalidators, fqn, qualname)
    }

    /// Whether `allowed-writers` names the function as written (`fqn`, and `qualname` for a
    /// project function), as a list of code names it: by a function, class, or module holding it
    /// too ([`FunctionMatcher::names_code`]).
    pub(crate) fn names_exempt_writer(&self, fqn: &str, qualname: &str) -> bool {
        let Some(module) =
            crate::module_of(fqn, qualname).filter(|_| !self.allowed_writers.is_empty())
        else {
            return names(&self.allowed_writers, fqn, qualname);
        };
        let key = FuncKey {
            module: module.to_owned(),
            qualname: qualname.to_owned(),
        };
        self.allowed_writers.iter().any(|p| p.names_code(&key))
    }

    /// Whether `invalidators` names the project function `key`, as written or as an override
    /// (by the bases of its class in `project`).
    pub(crate) fn invalidates(&self, project: &ProjectDecls, key: &FuncKey) -> bool {
        self.names_invalidator(&key.fqn(), &key.qualname)
            || overrides_in(&self.invalidators, project, key)
    }

    /// Whether `allowed-writers` names the project function `key`, as written or as an override
    /// (by the bases of its class in `project`).
    pub(crate) fn exempts(&self, project: &ProjectDecls, key: &FuncKey) -> bool {
        self.names_exempt_writer(&key.fqn(), &key.qualname)
            || overrides_in(&self.allowed_writers, project, key)
    }

    /// The places in `allowed-writers` of the entries naming the project function `key`, as
    /// written, as code holding it, or as an override ([`Self::exempts`]).
    pub(crate) fn exempt_entries<'s>(
        &'s self,
        project: &'s ProjectDecls,
        key: &'s FuncKey,
    ) -> impl Iterator<Item = usize> + 's {
        (self.allowed_writers.iter().enumerate())
            .filter(move |(_, p)| p.names_code(key) || p.overrides_in(project, key))
            .map(|(position, _)| position)
    }

    /// The first target naming attribute `attr` of an object of class `classes[0]` (`classes`:
    /// the class and its project bases): its place in `targets`, and its text as configured.
    ///
    /// A private name of the class a target names is held mangled with it: `C.__cache` names
    /// `_C__cache`. No attribute pattern names the items of an instance ([`ITEMS_ATTR`]).
    pub(crate) fn target(&self, classes: &[ContractClass], attr: &str) -> Option<(usize, &str)> {
        if attr == ITEMS_ATTR {
            return None;
        }
        (self.targets.iter().enumerate())
            .find(|(_, (_, class, a))| {
                classes.iter().any(|c| {
                    class.matches_class(c)
                        && (a.matches(attr)
                            || mangling::unmangle(written_name(c), attr)
                                .is_some_and(|written| a.matches(written)))
                })
            })
            .map(|(i, (text, _, _))| (i, text.as_str()))
    }
}

/// The name class `c` is written with in its class statement.
fn written_name(c: &ContractClass) -> &str {
    let qualname = c.qualname.as_deref().unwrap_or(&c.fqn);
    qualname.rsplit('.').next().unwrap_or(qualname)
}

/// [`Contracts`] over a configuration's `readonly-returns` and `invalidation` entries.
#[derive(Debug)]
pub(crate) struct ConfigContracts {
    /// [`Contracts::ownership`].
    ownership: bool,
    producers: ReadOnlyProducers,
    pub(crate) invalidations: Vec<InvalidationNames>,
    /// The masks of [`Contracts::invalidator_of`] by name.
    invalidators: NameMasks,
    /// What each `write-owners` contract allows and forbids, in configuration order.
    writers: Vec<Allowance>,
    /// The masks of [`Contracts::writer_contexts`] by name.
    writer_contexts: NameMasks,
    /// Whether an `invalidation` or `write-owners` contract has a selector table of functions:
    /// only then may a function have [`Contracts::override_roles`].
    function_tables: bool,
    /// The attribute patterns of the `read-owners` targets with `unresolved = "report"`, and of
    /// the read entries of every effect boundary ([`Contracts::unresolved_read`]).
    unresolved_reads: Vec<MemberPattern>,
    /// The attribute and name patterns of the `read-owners` targets with `guarded-by`
    /// ([`Contracts::guarded_read`]).
    guarded_reads: Vec<MemberPattern>,
    /// The `guarded-by` entries: the holder's pattern and the name ([`Contracts::names_lock`]).
    locks: Vec<(DottedPattern, String)>,
    /// [`Contracts::computed_reads`].
    computed_reads: bool,
    /// [`Contracts::keyed_read`].
    keyed_reads: Vec<MemberPattern>,
    /// The last names of the `call-owners` targets with `unresolved = "report"`.
    unresolved_calls: Vec<MemberPattern>,
    /// [`Contracts::references`] and [`Contracts::reference_bases`].
    references: References,
    /// [`Contracts::module_members`].
    module_members: bool,
    /// [`Contracts::declared_calls`].
    declared_calls: bool,
    /// [`Contracts::walks`]: a `walk-mirrors` contract is declared.
    walks: bool,
    /// Whether a `read-owners` or `write-owners` target names a module namespace name.
    owner_namespaces: bool,
    /// The module namespace names the `read-owners` and `write-owners` targets and the effect
    /// boundaries' read and write entries name ([`Contracts::names_namespace`]): a write of such
    /// a name of a module's namespace is kept as a target's is.
    namespaces: NamespaceIndex,
    /// The `module:name` forms of the effect boundaries' read entries
    /// ([`Contracts::names_own_global`]): a dotted entry may name a module's name, which only
    /// the project's modules tell, and naming a class's attribute it names no module's.
    boundary_reads: NamespaceIndex,
    external: ExternalNames,
    /// [`Contracts::own_receiver_calls`].
    own_receiver_calls: bool,
    /// [`Contracts::write_protocols`].
    write_protocols: bool,
    /// [`Contracts::judges_handed_objects`].
    judges_handed_objects: bool,
    /// [`Contracts::passed_scopes`].
    passed_scopes: Vec<(PassedTo, Option<Vec<String>>)>,
    /// The summaries keep every access a contract could name, as if one named it: the
    /// attribute reads, calls, and writes on objects of unknown class, the reads and writes of
    /// module names, the calls of library functions, and the facts an ownership contract turns
    /// on (`heki inspect --project`, [`observing_contracts`]).
    observes_every_access: bool,
}

/// Namespace patterns by the literal text of their module part, without repeats: the contracts
/// repeat the same few names for every boundary, and a lookup reads the names of one module only.
#[derive(Debug, Default)]
struct NamespaceIndex {
    by_module: FxHashMap<String, ModuleNames>,
    /// The patterns without a literal module part, tried one by one.
    other: Vec<DottedPattern>,
}

/// The name parts of the patterns that name one module.
#[derive(Debug, Default)]
struct ModuleNames {
    literal: FxHashSet<String>,
    globs: Vec<NamePart>,
}

impl NamespaceIndex {
    fn of(patterns: impl IntoIterator<Item = DottedPattern>) -> Self {
        let mut index = Self::default();
        for pattern in patterns {
            match pattern.module().filter(|m| m.glob().is_none()) {
                Some(module) => {
                    let names = index.by_module.entry(module.text().to_owned()).or_default();
                    if pattern.name().glob().is_none() {
                        names.literal.insert(pattern.name().text().to_owned());
                    } else if !names
                        .globs
                        .iter()
                        .any(|g| g.text() == pattern.name().text())
                    {
                        names.globs.push(pattern.name().clone());
                    }
                }
                None if !index.other.contains(&pattern) => index.other.push(pattern),
                None => {}
            }
        }
        index
    }

    fn is_empty(&self) -> bool {
        self.by_module.is_empty() && self.other.is_empty()
    }

    /// Whether a pattern names `name` of the project module `module`, as
    /// `DottedPattern::matches_def(module.name, name)` of each pattern would say.
    fn names(&self, module: &str, name: &str) -> bool {
        let named = self.by_module.get(module).is_some_and(|names| {
            qualname_spellings(name)
                .any(|q| names.literal.contains(&*q) || names.globs.iter().any(|g| g.is_match(&q)))
        });
        named || {
            let fqn = format!("{module}.{name}");
            self.other.iter().any(|p| p.matches_def(&fqn, name))
        }
    }
}

/// The module namespace names among `texts` ([`namespace_form`]); a bad pattern is left out, as
/// the rule of its contract reports it.
fn namespace_patterns<'a>(texts: impl Iterator<Item = &'a str>) -> Vec<DottedPattern> {
    texts
        .filter_map(|t| namespace_form(t, |_| true))
        .filter_map(|t| DottedPattern::new(&t, "namespace patterns").ok())
        .collect()
}

/// What the contracts name outside the project ([`Contracts::external_call`],
/// [`Contracts::external_read`], [`Contracts::import_probes`], [`Contracts::reads_modules`]).
#[derive(Debug)]
struct ExternalNames {
    /// The `forbid-calls` entries of the boundaries, and the `call-owners` targets (`None`: too
    /// many globs).
    calls: Option<FunctionMatchers>,
    /// The `allow-calls` entries of the boundaries (`None`: too many globs).
    allowed_calls: Option<FunctionMatchers>,
    /// The `forbid-reads` entries of the boundaries, and the `read-owners` targets (`None`: too
    /// many globs).
    reads: Option<FunctionMatchers>,
    /// The `write-owners` targets, an entry target by the name holding its entries (`None`:
    /// too many globs).
    writes: Option<FunctionMatchers>,
    /// The catalog's environment calls and reads, when a boundary forbids `reads-environment`,
    /// or those of the environment variables, when one forbids `reads-environment-variables`.
    environment: FxHashMap<String, EnvironmentAccess>,
    /// The catalog's environment writes, when a boundary forbids `writes-environment-variables`.
    environment_writes: FxHashMap<String, EnvironmentWrite>,
    /// The catalog's calls giving a value that changes from run to run, when a boundary forbids
    /// `nondeterminism`.
    nondeterminism: FxHashSet<String>,
    /// The catalog's calls changing the state of the process, when a boundary forbids
    /// `global-state`.
    process_state: FxHashSet<String>,
    probes: bool,
    /// The `forbid-imports` entries of the import boundaries that count what is read of modules
    /// ([`Contracts::reads_modules`], [`Contracts::may_forbid_name`]).
    module_reads: Option<crate::patterns::PartIndex>,
}

impl ExternalNames {
    /// A bad pattern is left out: it is a configuration error of the rule of its contract,
    /// which parses every entry before it reports, and only when it runs.
    fn new(config: &HekiConfig, kb: &EffectiveEcosystemKb) -> Self {
        let forbidden = Forbidden::of_boundaries(config);
        let forbidding = |token: CatalogToken| {
            forbidden
                .iter()
                .any(|f| f.fact(Fact::Access(token)).is_some())
        };
        let matchers = |texts: Vec<&str>, context: &'static str| {
            let named = texts
                .into_iter()
                .filter_map(|t| FunctionMatcher::outside_names(kb, t, context).ok())
                .collect();
            FunctionMatchers::new(named, context).ok()
        };
        let reads = forbidding(CatalogToken::ReadsEnvironment);
        let environment = if reads || forbidding(CatalogToken::ReadsEnvironmentVariables) {
            (kb.entries.values())
                .filter(|e| reads || e.reads_environment_variables())
                .filter_map(|e| Some((e.symbol.clone(), e.environment_access()?)))
                .collect()
        } else {
            FxHashMap::default()
        };
        let environment_writes = if forbidding(CatalogToken::WritesEnvironmentVariables) {
            kb.entries
                .values()
                .filter_map(|e| Some((e.symbol.clone(), e.environment_write()?)))
                .collect()
        } else {
            FxHashMap::default()
        };
        let nondeterminism = if forbidding(CatalogToken::Nondeterminism) {
            (kb.entries.values())
                .filter(|e| e.nondeterminism().is_some())
                .map(|e| e.symbol.clone())
                .collect()
        } else {
            FxHashSet::default()
        };
        let process_state = if forbidden
            .iter()
            .any(|f| f.fact(Fact::GlobalState).is_some())
        {
            (kb.entries.values())
                .filter(|e| crate::eff_rules::changes_process(e))
                .map(|e| e.symbol.clone())
                .collect()
        } else {
            FxHashSet::default()
        };
        // A selector table names project functions only, no name outside the project.
        let call_owners = (config.call_owners.iter())
            .flat_map(|r| r.targets.iter().filter_map(CallOwnerTarget::pattern));
        // A selector table names members of project classes only, no name outside the project.
        let read_names: Vec<&str> = (config.effect_boundaries.iter())
            .flat_map(|b| &b.forbid_reads)
            .chain(config.read_owners.iter().flat_map(|r| &r.targets))
            .filter_map(AttributeEntry::pattern)
            .collect();
        let write_owners: Vec<String> = (config.write_owners.iter())
            .flat_map(|r| r.targets.iter().filter_map(AttributeEntry::pattern))
            .map(|t| named_part(t).to_owned())
            .collect();
        Self {
            calls: matchers(
                (config
                    .effect_boundaries
                    .iter()
                    .flat_map(|b| &b.forbid_calls))
                .map(String::as_str)
                .chain(call_owners)
                .collect(),
                "effect-boundaries.forbid-calls",
            ),
            allowed_calls: matchers(
                (config.effect_boundaries.iter())
                    .flat_map(|b| b.allow_calls.iter().filter_map(FunctionEntry::pattern))
                    .collect(),
                "effect-boundaries.allow-calls",
            ),
            reads: matchers(read_names, "effect-boundaries.forbid-reads"),
            writes: matchers(
                write_owners.iter().map(String::as_str).collect(),
                "write-owners.targets",
            ),
            environment,
            environment_writes,
            nondeterminism,
            process_state,
            probes: forbidding(CatalogToken::ImportProbes),
            module_reads: crate::imp_rules::forbidden_names(config),
        }
    }

    /// Whether the catalog tags `symbol` as an environment access of kind `access`.
    fn environment(&self, symbol: &str, access: EnvironmentAccess) -> bool {
        self.environment.get(symbol) == Some(&access)
    }

    /// Whether the catalog tags `symbol` as an environment write of kind `write`.
    fn environment_write(&self, symbol: &str, write: EnvironmentWrite) -> bool {
        self.environment_writes.get(symbol) == Some(&write)
    }

    /// Whether no access outside the project is kept.
    fn is_empty(&self) -> bool {
        let none = |m: &Option<FunctionMatchers>| m.as_ref().is_none_or(FunctionMatchers::is_empty);
        none(&self.calls)
            && none(&self.reads)
            && none(&self.writes)
            && self.environment.is_empty()
            && self.environment_writes.is_empty()
            && self.nondeterminism.is_empty()
            && self.process_state.is_empty()
            && !self.probes
            && self.module_reads.is_none()
    }
}

/// Contract masks memoized by `(fqn, qualname)`: a mask depends on the name alone, and the
/// summaries ask for the callee of every call, which would match the same names against every
/// pattern again.
#[derive(Debug, Default)]
struct NameMasks(Mutex<FxHashMap<String, FxHashMap<String, u64>>>);

impl NameMasks {
    fn get(&self, fqn: &str, qualname: &str, compute: impl FnOnce() -> u64) -> u64 {
        let known = |map: &FxHashMap<String, FxHashMap<String, u64>>| {
            map.get(fqn).and_then(|q| q.get(qualname)).copied()
        };
        if let Some(mask) = known(&self.0.lock().unwrap_or_else(PoisonError::into_inner)) {
            return mask;
        }
        let mask = compute();
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(fqn.to_owned())
            .or_default()
            .insert(qualname.to_owned(), mask);
        mask
    }
}

impl ConfigContracts {
    /// Compile the patterns: a target without a dot is `InvalidTarget`, a bad glob `Glob`, and
    /// more than [`MAX_INVALIDATIONS`] contracts `TooManyInvalidations`.
    pub(crate) fn new(
        config: &HekiConfig,
        kb: &EffectiveEcosystemKb,
    ) -> Result<Self, RuleConfigError> {
        if config.invalidation.len() > MAX_INVALIDATIONS {
            return Err(RuleConfigError::TooManyInvalidations(
                config.invalidation.len(),
            ));
        }
        // What is wrong with a pattern as written is so for every value of its names, and when
        // they have none.
        if config.holds_names() {
            Self::new(config.as_written(), kb)?;
        }
        let mut invalidations = Vec::new();
        for rule in &config.invalidation {
            let mut targets = Vec::new();
            for t in &rule.targets {
                let Some((class, attr)) = split_last_dot(t) else {
                    return Err(RuleConfigError::InvalidTarget {
                        section: "invalidation",
                        target: t.clone(),
                    });
                };
                targets.push((
                    t.clone(),
                    DottedPattern::new(class, "invalidation.targets")?,
                    DottedPattern::new(attr, "invalidation.targets")?,
                ));
            }
            let overrides = Overrides::ByBases;
            invalidations.push(InvalidationNames {
                targets,
                invalidators: entry_matchers(
                    &rule.invalidators,
                    "invalidation.invalidators",
                    overrides,
                    false,
                )?,
                allowed_writers: places(
                    &rule.allowed_writers,
                    "invalidation.allowed-writers",
                    overrides,
                )?,
            });
        }
        let writers = config
            .write_owners
            .iter()
            .map(|rule| {
                Allowance::new(
                    &AllowanceKeys {
                        allowed: (&rule.allowed_writers, "write-owners.allowed-writers"),
                        forbidden: (&rule.forbidden_writers, "write-owners.forbidden-writers"),
                    },
                    Overrides::ByBases,
                )
            })
            .collect::<Result<_, _>>()?;
        // The declarations judge a selector table per function.
        let tables = |lists: &[&[FunctionEntry]]| {
            (lists.iter()).any(|entries| entries.iter().any(|e| e.pattern().is_none()))
        };
        let function_tables = (config.invalidation.iter())
            .any(|r| tables(&[&r.invalidators, &r.allowed_writers]))
            || (config.write_owners.iter())
                .any(|r| tables(&[&r.allowed_writers, &r.forbidden_writers]));
        let strict = |mode: &Option<String>| UnresolvedMode::named(mode.as_deref()).is_strict();
        let reads = config.read_owners.iter().filter(|r| strict(&r.unresolved));
        let calls = config.call_owners.iter().filter(|r| strict(&r.unresolved));
        // A read on an object of unknown class is judged through the classes the calls pass to a
        // helper's parameter under every `unresolved` setting. A name computed at run time is
        // only reported as one the boundary cannot judge.
        let boundary_reads = |reporting: bool| -> Vec<MemberPattern> {
            (config.effect_boundaries.iter())
                .filter(|b| !reporting || boundary_reports_unresolved(b))
                .flat_map(|b| b.forbid_reads.iter().map(AttributeEntry::member_text))
                .flat_map(|t| last_names(std::iter::once(t), "effect-boundaries.forbid-reads"))
                .collect()
        };
        let read_names = last_names(
            reads.flat_map(|r| r.targets.iter().map(AttributeEntry::member_text)),
            "read-owners.targets",
        );
        let producers = ReadOnlyProducers::new(config)?;
        let guarded = config.read_owners.iter().filter(|r| r.guarded_by.is_some());
        // A target outside the project (`<external>._*`) is read by name, its reads judged too.
        let guarded_reads = distinct_last_names(
            guarded.flat_map(|r| r.targets.iter().map(AttributeEntry::member_text)),
            "read-owners.targets",
        );
        let call_targets = calls.flat_map(|r| r.targets.iter().map(summary_call_target));
        let unresolved_calls = last_names(call_targets, "call-owners.targets");
        let owners = namespace_patterns(
            (config.read_owners.iter().flat_map(|r| &r.targets))
                .chain(config.write_owners.iter().flat_map(|r| &r.targets))
                .filter_map(AttributeEntry::pattern),
        );
        let reads = namespace_patterns(
            (config.effect_boundaries.iter())
                .flat_map(|b| b.forbid_reads.iter().chain(&b.allow_reads))
                .filter_map(AttributeEntry::pattern),
        );
        let writes = namespace_patterns(
            (config.effect_boundaries.iter())
                .flat_map(|b| b.forbid_writes.iter().chain(&b.allow_writes))
                .filter_map(AttributeEntry::pattern),
        );
        Ok(Self {
            ownership: declares_ownership(config),
            producers,
            invalidations,
            invalidators: NameMasks::default(),
            writers,
            writer_contexts: NameMasks::default(),
            function_tables,
            guarded_reads,
            locks: (config.write_owners.iter().map(|r| &r.guarded_by))
                .chain(config.read_owners.iter().map(|r| &r.guarded_by))
                .filter_map(|lock| lock.as_ref()?.rsplit_once('.'))
                .filter_map(|(holder, name)| {
                    let holder = DottedPattern::new(holder, "guarded-by").ok()?;
                    Some((holder, name.to_owned()))
                })
                .collect(),
            computed_reads: !boundary_reads(true).is_empty(),
            keyed_reads: distinct_last_names(
                (config.read_owners.iter()).flat_map(|r| entries_named(&r.targets)),
                "read-owners.targets",
            ),
            unresolved_reads: (read_names.into_iter())
                .chain(boundary_reads(false))
                .collect(),
            unresolved_calls,
            references: counts_references(config),
            // A dotted call target may name a name a project module binds (`pkg.run`).
            module_members: call_target_texts(config).any(|t| t.contains(['.', ':'])),
            declared_calls: !config.call_owners.is_empty()
                || (config.effect_boundaries.iter()).any(|b| !b.forbid_calls.is_empty()),
            walks: !config.walk_mirrors.is_empty(),
            owner_namespaces: !owners.is_empty(),
            namespaces: NamespaceIndex::of(
                (owners.into_iter())
                    .chain(reads.iter().cloned())
                    .chain(writes),
            ),
            boundary_reads: NamespaceIndex::of(reads),
            external: ExternalNames::new(config, kb),
            own_receiver_calls: config
                .call_owners
                .iter()
                .any(|r| r.own_receiver.as_deref() == Some("allow")),
            write_protocols: config
                .write_owners
                .iter()
                .any(|r| !r.allowed_protocols.is_empty()),
            judges_handed_objects: config.effect_boundaries.iter().any(|b| {
                !b.forbid_writes.is_empty() && b.fresh_objects.as_deref() != Some("report")
            }) || (config.write_owners.iter())
                .any(|r| crate::mut_rules::allows_fresh(r.fresh_objects.as_deref())),
            // The tables typing lambdas first, then the boundaries' passed-to tables, which type
            // nothing.
            passed_scopes: (config.lambda_parameters.iter())
                .map(|t| (t.passed(), Some(t.classes.clone())))
                .chain(
                    (config.effect_boundaries.iter())
                        .flat_map(|b| b.scopes.iter().filter_map(ScopeEntry::passed_to))
                        .map(|to| (to.clone(), None)),
                )
                .collect(),
            observes_every_access: false,
        })
    }
}

/// The texts of the call targets of `config`: the `call-owners` targets and the `forbid-calls`
/// entries of the boundaries.
fn call_target_texts(config: &HekiConfig) -> impl Iterator<Item = &str> {
    let calls = (config.call_owners.iter())
        .flat_map(|r| r.targets.iter().filter_map(CallOwnerTarget::pattern));
    let boundaries = config
        .effect_boundaries
        .iter()
        .flat_map(|b| &b.forbid_calls)
        .map(String::as_str);
    calls.chain(boundaries)
}

/// The patterns of the last dotted names of `targets` (`children` of `pkg.Reference.children`),
/// as members of any class: an object of unknown class may be of any. A target naming symbols
/// outside the project only (`<external>._*`) names no member of an object of unknown class.
fn last_names(
    targets: impl Iterator<Item = impl AsRef<str>>,
    context: &'static str,
) -> Vec<MemberPattern> {
    distinct_last_names(
        targets.filter(|t| !t.as_ref().starts_with(EXTERNAL)),
        context,
    )
}

/// The texts naming the attributes the entries `targets` name with a key, those of the
/// `exclude` entries of a table included.
fn entries_named(targets: &[AttributeEntry]) -> Vec<&str> {
    (targets.iter())
        .flat_map(|entry| match entry {
            AttributeEntry::Table(table) if table.key_text().is_none() => {
                entries_named(&table.exclude)
            }
            AttributeEntry::Table(_) => vec![entry.member_text()],
            AttributeEntry::Pattern(text) if split_item(text).is_some() => vec![text.as_str()],
            AttributeEntry::Pattern(_) | AttributeEntry::Names(_) => Vec::new(),
        })
        .collect()
}

/// The patterns of the last dotted names of `targets`, each once, those outside the project
/// (`<external>._*`) included. A bad glob is the configuration error of the contract's rules,
/// which parse its entries, and is left out here: a contract whose rules do not run is not
/// validated.
fn distinct_last_names(
    targets: impl Iterator<Item = impl AsRef<str>>,
    context: &'static str,
) -> Vec<MemberPattern> {
    // Every access of an unknown class is tried against each pattern, and many targets share a
    // last name (`_[!_]*` of each class whose private members a contract owns): each name is
    // kept once.
    let mut seen = FxHashSet::default();
    targets
        .map(|t| last_name(named_part(t.as_ref())).to_owned())
        .filter(|name| seen.insert(name.clone()))
        .filter_map(|name| {
            MemberPattern::new(&name, None, &ContractClasses::default(), context).ok()
        })
        .collect()
}

impl Contracts for ConfigContracts {
    fn ownership(&self) -> bool {
        self.ownership
    }

    fn readonly_producer(&self, fqn: &str, qualname: &str) -> Option<ContractSharing> {
        self.producers.protecting(fqn, qualname)
    }

    fn invalidations(&self) -> usize {
        self.invalidations.len()
    }

    fn invalidator_of(&self, fqn: &str, qualname: &str) -> u64 {
        self.invalidators.get(fqn, qualname, || {
            mask(&self.invalidations, |c| c.names_invalidator(fqn, qualname))
        })
    }

    fn writer_contexts(&self, func: &FuncKey) -> u64 {
        self.writer_contexts.get(&func.fqn(), &func.qualname, || {
            self.writers.iter().enumerate().fold(0, |acc, (k, a)| {
                let bit = 2 * (k % 32);
                let allowed = u64::from(a.allows(func)) << bit;
                let forbidden = u64::from(a.has_forbidden() && a.in_scope(func)) << (bit + 1);
                acc | allowed | forbidden
            })
        })
    }

    fn speaks_for_receiver(&self, class: &str, project: &ProjectDecls) -> u64 {
        let mut family = ContractClass::lineage(project, class);
        let subclasses = project.subclasses_of(class, Asker::Tests);
        family.extend(subclasses.into_iter().map(|fqn| ContractClass {
            fqn,
            qualname: None,
        }));
        mask(&self.invalidations, |c| {
            (c.targets.iter()).all(|(_, target, _)| family.iter().any(|f| target.matches_class(f)))
        })
    }

    fn exempt_writer(&self, fqn: &str, qualname: &str) -> u64 {
        mask(&self.invalidations, |c| {
            c.names_exempt_writer(fqn, qualname)
        })
    }

    fn overriding_invalidator(&self, func: &FuncKey, project: &ProjectDecls) -> u64 {
        if !self.function_tables {
            return 0;
        }
        mask(&self.invalidations, |c| {
            overrides_in(&c.invalidators, project, func)
        })
    }

    fn override_roles(&self, func: &FuncKey, project: &ProjectDecls) -> OverrideRoles {
        if !self.function_tables {
            return OverrideRoles::default();
        }
        OverrideRoles {
            exempt_writer: mask(&self.invalidations, |c| {
                overrides_in(&c.allowed_writers, project, func)
            }),
            writer_contexts: self.writers.iter().enumerate().fold(0, |acc, (k, a)| {
                let bit = 2 * (k % 32);
                let (allowed, forbidden) = a.overriding_context(project, func);
                acc | u64::from(allowed) << bit | u64::from(forbidden) << (bit + 1)
            }),
        }
    }

    fn target_of(&self, classes: &[ContractClass], attr: &str) -> u64 {
        mask(&self.invalidations, |c| c.target(classes, attr).is_some())
    }

    fn names_class(&self, classes: &[ContractClass]) -> bool {
        self.invalidations.iter().any(|c| {
            c.targets
                .iter()
                .any(|(_, class, _)| classes.iter().any(|name| class.matches_class(name)))
        })
    }

    fn unresolved_read(&self, attr: &str) -> bool {
        self.observes_every_access || self.unresolved_reads.iter().any(|p| p.matches(attr))
    }

    fn guarded_read(&self, name: &str) -> bool {
        self.guarded_reads.iter().any(|p| p.matches(name))
    }

    fn keyed_read(&self, attr: &str) -> bool {
        self.observes_every_access || self.keyed_reads.iter().any(|p| p.matches(attr))
    }

    fn names_lock(&self, classes: &[ContractClass], attr: &str) -> bool {
        (self.locks.iter())
            .any(|(holder, name)| name == attr && classes.iter().any(|c| holder.matches_class(c)))
    }

    fn computed_reads(&self) -> bool {
        self.computed_reads
    }

    fn unresolved_call(&self, name: &str) -> bool {
        self.observes_every_access || self.unresolved_calls.iter().any(|p| p.matches(name))
    }

    fn external_call(&self, symbol: &str) -> bool {
        if self.observes_every_access {
            return true;
        }
        let names = |m: &Option<FunctionMatchers>| {
            m.as_ref()
                .is_some_and(|m| !m.naming_external(symbol).is_empty())
        };
        self.external.environment(symbol, EnvironmentAccess::Call)
            || self.external.environment(symbol, EnvironmentAccess::Import)
            || (self.external).environment_write(symbol, EnvironmentWrite::Call)
            || self.external.nondeterminism.contains(symbol)
            || self.external.process_state.contains(symbol)
            || names(&self.external.calls)
            || names(&self.external.reads)
    }

    fn allowed_call(&self, symbol: &str) -> bool {
        (self.external.allowed_calls.as_ref())
            .is_some_and(|m| !m.naming_external(symbol).is_empty())
    }

    fn reads_external(&self) -> bool {
        self.external.reads.as_ref().is_some_and(|m| !m.is_empty())
            || self
                .external
                .environment
                .values()
                .any(|a| *a == EnvironmentAccess::Read)
    }

    fn external_read(&self, fqn: &str) -> bool {
        self.external.environment(fqn, EnvironmentAccess::Read)
            || self
                .external
                .reads
                .as_ref()
                .is_some_and(|m| !m.naming_external(fqn).is_empty())
    }

    fn external_write(&self, fqn: &str) -> bool {
        (self.external.writes.as_ref()).is_some_and(|m| !m.naming_external(fqn).is_empty())
            || (self.external).environment_write(fqn, EnvironmentWrite::Items)
    }

    fn writes_external(&self) -> bool {
        (self.external.writes.as_ref()).is_some_and(|m| !m.is_empty())
            || !self.external.environment_writes.is_empty()
    }

    fn names_namespaces(&self) -> bool {
        self.observes_every_access || !self.namespaces.is_empty()
    }

    fn names_namespace(&self, module: &str, name: &str) -> bool {
        if self.observes_every_access {
            return true;
        }
        self.namespaces.names(module, name)
    }

    fn names_own_global(&self, module: &str, name: &str) -> bool {
        if self.observes_every_access {
            return true;
        }
        self.boundary_reads.names(module, name)
    }

    fn import_probes(&self) -> bool {
        self.external.probes
    }

    fn walks(&self) -> bool {
        self.walks
    }

    fn reads_modules(&self) -> bool {
        self.external.module_reads.is_some()
    }

    fn may_forbid_name(&self, module: &str, name: &str) -> bool {
        let mut entries = Vec::new();
        if let Some(index) = &self.external.module_reads {
            index.find(&format!("{module}.{name}"), &mut entries);
        }
        !entries.is_empty()
    }

    fn references(&self) -> bool {
        self.references != References::Ignored
    }

    fn reference_bases(&self) -> bool {
        self.references >= References::CallsAndBases
    }

    fn reference_reads(&self) -> bool {
        self.references == References::All
    }

    fn passed_scopes(&self) -> &[(PassedTo, Option<Vec<String>>)] {
        &self.passed_scopes
    }

    fn module_members(&self) -> bool {
        self.module_members
    }

    fn declared_calls(&self) -> bool {
        self.declared_calls
    }

    fn own_receiver_calls(&self) -> bool {
        self.own_receiver_calls
    }

    fn write_protocols(&self) -> bool {
        self.write_protocols
    }

    fn judges_handed_objects(&self) -> bool {
        self.judges_handed_objects
    }
}

/// The most a contract of `config` counts as calls ([`Contracts::references`],
/// [`Contracts::reference_bases`], [`Contracts::reference_reads`]; the values are checked where
/// the rules parse them).
fn counts_references(config: &HekiConfig) -> References {
    let counted = |references: &Option<String>| {
        references
            .as_deref()
            .map_or(References::Ignored, References::named)
    };
    let calls = config.call_owners.iter().map(|r| counted(&r.references));
    let boundaries = config
        .effect_boundaries
        .iter()
        .filter(|b| !b.forbid_calls.is_empty())
        .map(|b| counted(&b.references));
    // A strict owner contract judges a function handed on as a value in that function
    // (`CheckContext::escaping_functions`), which the references handing it on tell.
    let strict =
        |unresolved: &Option<String>| UnresolvedMode::named(unresolved.as_deref()).is_strict();
    let handed = config.write_owners.iter().any(|r| strict(&r.unresolved))
        || config.read_owners.iter().any(|r| strict(&r.unresolved))
        || config.call_owners.iter().any(|r| strict(&r.unresolved));
    let handed = handed.then_some(References::Calls);
    calls
        .chain(boundaries)
        .chain(handed)
        .max()
        .unwrap_or(References::Ignored)
}

/// Bit `i` set for every contract `i` that `has` holds for.
fn mask(contracts: &[InvalidationNames], has: impl Fn(&InvalidationNames) -> bool) -> u64 {
    contracts
        .iter()
        .enumerate()
        .filter(|(_, c)| has(c))
        .fold(0, |acc, (i, _)| acc | (1u64 << i))
}

/// The contracts of `config` the summaries depend on (`None` when it declares no producer, no
/// contract that follows calls, and nothing else they compute facts for).
pub fn summary_contracts(
    config: &HekiConfig,
    kb: &EffectiveEcosystemKb,
) -> Result<Option<Arc<dyn Contracts>>, RuleConfigError> {
    let contracts = ConfigContracts::new(config, kb)?;
    if contracts.producers.is_empty()
        && !contracts.ownership
        && contracts.unresolved_reads.is_empty()
        && contracts.keyed_reads.is_empty()
        && contracts.unresolved_calls.is_empty()
        && contracts.references == References::Ignored
        && !contracts.module_members
        && !contracts.declared_calls
        && !contracts.owner_namespaces
        && contracts.external.is_empty()
        && contracts.passed_scopes.is_empty()
        && !contracts.walks
    {
        return Ok(None);
    }
    Ok(Some(Arc::new(contracts)))
}

/// The contracts of `config`, with summaries that keep every access a contract could name
/// (`ConfigContracts::observes_every_access`): the facts `heki inspect --project` writes. The
/// contracts' own judgments are those of `config`.
pub(crate) fn observing_contracts(
    config: &HekiConfig,
    kb: &EffectiveEcosystemKb,
) -> Result<Arc<dyn Contracts>, RuleConfigError> {
    Ok(Arc::new(ConfigContracts {
        ownership: true,
        observes_every_access: true,
        ..ConfigContracts::new(config, kb)?
    }))
}

/// [`Contracts::ownership`] of `config`: an ownership contract is declared.
pub fn declares_ownership(config: &HekiConfig) -> bool {
    !(config.write_owners.is_empty()
        && config.read_owners.is_empty()
        && config.effect_boundaries.is_empty()
        && config.invalidation.is_empty())
}

/// Whether propagation carries typed writes for the rules `selection` runs on `config`: with an
/// ownership contract (the gate of the other contract-only facts; `MUT201` and `EFF201` read
/// the callers' typed write sites, and `EFF201`'s `IndirectHelper` sites depend on the callees'
/// write facts), or with `MUT108`, `MUT112`, or `MUT120`, which read the callees' write facts.
/// The readers assert it ([`heki_effect::ProjectIndex::propagates_typed_writes`]).
pub fn typed_writes(config: &HekiConfig, selection: &RuleSelection) -> TypedWrites {
    if declares_ownership(config)
        || selection.is_enabled("MUT108")
        || selection.is_enabled("MUT112")
        || selection.is_enabled("MUT120")
    {
        TypedWrites::Propagated
    } else {
        TypedWrites::Local
    }
}

/// The opt-in facts the rules `selection` runs read: `MUT112`'s return origins, `MUT113`'s
/// iteration facts, `EFF109`'s lock facts, `EFF110`'s one-at-a-time uses, the must-facts of
/// the effect rules whose reports are split by them, the kept-value facts of `MUT101` and
/// `MUT111`, `MUT119`'s new returned containers, the callables `EFF115` and `EFF116` read, and
/// the import facts of the `IMP` rules without a contract, each only with their rules. The readers assert it
/// ([`heki_effect::ProjectIndex::opt_in_facts`]).
pub fn opt_in_facts(selection: &RuleSelection) -> OptInFacts {
    OptInFacts {
        return_origins: selection.is_enabled("MUT112"),
        iterations: selection.is_enabled("MUT113"),
        locks: selection.is_enabled("EFF109"),
        set_order: selection.is_enabled("EFF112"),
        data_values: selection.is_enabled("DATA102") || selection.is_enabled("DATA103"),
        listed_paths: selection.is_enabled("DATA105"),
        exclusive: selection.is_enabled("EFF110"),
        // `EFF114` reads which project functions never return normally
        // (`MustExec::never_returns`), and `EFF109`'s exact tier and `EFF125` which calls are
        // made on every return to every implementation (`CallSite::complete`,
        // `CallSite::on_every_return`).
        must_effects: crate::eff_rules::MUST_EFFECT_RULES
            .iter()
            .chain(&["EFF114", "EFF109", "EFF125"])
            .any(|code| selection.is_enabled(code)),
        kept_values: crate::mut_rules::KEPT_VALUE_RULES
            .iter()
            .any(|code| selection.is_enabled(code)),
        call_cycles: selection.is_enabled("EFF114"),
        // `EFF117` finds the functions handed to threads among the handoffs.
        unawaited_handoffs: ["EFF109", "EFF115", "EFF116", "EFF117"]
            .iter()
            .any(|code| selection.is_enabled(code)),
        // The rules that infer only the functions their values may reach.
        calls_beyond_sites: ["EFF116", "MUT114", "MUT202"]
            .iter()
            .any(|code| selection.is_enabled(code)),
        guarded: selection.is_enabled("EFF117"),
        guards_writes: false,
        checkpoints: selection.is_enabled("EFF118"),
        // `EFF124` reads the output among the effects around raises.
        output: selection.is_enabled("EFF124"),
        // What effect boundaries forbid of it turns it on ([`crate::IndexFacts::of`]).
        io: false,
        starts: false,
        waits: false,
        task_scopes: selection.is_enabled("EFF119"),
        fresh_returns: selection.is_enabled("MUT119"),
        relation_reads: selection.is_enabled("EFF126"),
        // `EFF124` reads the module globals among the effects around raises.
        shared_state: selection.is_enabled("EFF124"),
        outer_state: false,
        callbacks: false,
        blind_spots: false,
        parameter_methods: false,
        // `IMP107` reads them too, with a snapshot ([`crate::IndexFacts::of`]).
        imports: crate::imp_rules::GRAPH_RULES
            .iter()
            .any(|code| selection.is_enabled(code)),
        only_read: false,
        suggestions: false,
        dispatch: false,
        class_owners: false,
        raises: selection.is_enabled("EFF121") || selection.is_enabled("EFF124"),
        raise_effects: selection.is_enabled("EFF124"),
        imported_modules: false,
        slot_classes: false,
        environment: false,
        path_changes: selection.is_enabled("EFF125"),
    }
}

/// [`opt_in_facts`] with the facts `heki inspect` reads besides the rules: the shared state
/// functions change, their writes to the output (`ExecEffectKind::Output`), the processes and
/// threads they start (`heki_effect::EffectSummary::party_starts`), where their waits take
/// their timeout from (`heki_effect::EffectSummary::waits`), what they return
/// (`returns.origins`), the parameters they only read (`only_reads`), the modules they import
/// (`imports`), and the calls heki is blind to, a library function the catalog has no entry for
/// among them (`purity`). `heki check` computes them only for the rules it runs.
pub fn inspect_facts(selection: &RuleSelection) -> OptInFacts {
    OptInFacts {
        blind_spots: true,
        return_origins: true,
        shared_state: true,
        output: true,
        io: true,
        starts: true,
        waits: true,
        only_read: true,
        dispatch: true,
        raises: true,
        raise_effects: true,
        imported_modules: true,
        slot_classes: true,
        ..opt_in_facts(selection)
    }
}

/// [`opt_in_facts`] with the import facts `heki inspect --imports` shows
/// ([`heki_effect::FileSummary::imports`]).
pub fn import_facts(selection: &RuleSelection) -> OptInFacts {
    OptInFacts {
        imports: true,
        ..opt_in_facts(selection)
    }
}

/// [`opt_in_facts`] with the facts `heki recommend` reads besides the rules: the calls heki is
/// blind to ([`crate::blind_spots`]), the parameters functions only read with what their
/// read-only annotation needs ([`crate::recommend::types`]), the classes owning the code of
/// their `class` statements, which the trials of the contract candidates judge accesses in, and
/// the reads of the environment, which the boundaries forbidding them are drawn from
/// ([`crate::census::ModuleUse::environment`]). Neither `heki check` nor the language server
/// computes the blind spots, the annotation facts, and the environment reads no contract names.
pub fn recommend_facts(selection: &RuleSelection) -> OptInFacts {
    OptInFacts {
        blind_spots: true,
        only_read: true,
        suggestions: true,
        class_owners: true,
        slot_classes: true,
        environment: true,
        ..opt_in_facts(selection)
    }
}

/// What the contracts of the configuration already declare, from the matchers the rules
/// compile: `heki recommend` proposes no contract for it.
pub(crate) struct Declared {
    write_targets: TargetsByClass,
    read_targets: TargetsByClass,
    /// The targets of the `call-owners` contracts.
    call_targets: Vec<FunctionMatcher>,
    /// The scopes of the effect boundaries forbidding every blocking effect.
    blocking_scopes: Vec<Arc<BoundaryScopes>>,
    /// The scopes of the effect boundaries forbidding `reads-environment`.
    environment_scopes: Vec<Arc<BoundaryScopes>>,
}

/// The effects an `effect-boundaries` candidate of `heki recommend` forbids: each family is
/// proposed apart from the other, around the code that has none of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum Wall {
    /// Every blocking effect (`blocking`).
    Blocking,
    /// Reading the environment (`reads-environment`).
    Environment,
}

impl Wall {
    pub(crate) const ALL: [Self; 2] = [Self::Blocking, Self::Environment];

    /// The `forbid` token of the family.
    pub(crate) fn forbid(self) -> &'static str {
        match self {
            Self::Blocking => "blocking",
            Self::Environment => CatalogToken::ReadsEnvironment.name(),
        }
    }
}

/// `Class.attr` targets, looked up by the classes they cover.
struct TargetsByClass {
    targets: Vec<ContractTarget>,
    by_class: FxHashMap<String, Vec<usize>>,
}

impl TargetsByClass {
    fn new(targets: Vec<ContractTarget>) -> Self {
        let mut by_class: FxHashMap<String, Vec<usize>> = FxHashMap::default();
        for (i, target) in targets.iter().enumerate() {
            for class in &target.classes {
                by_class.entry(class.clone()).or_default().push(i);
            }
        }
        Self { targets, by_class }
    }

    /// Whether a target names attribute `attr` of the project class `class`.
    fn name(&self, class: &str, attr: &str) -> bool {
        self.by_class
            .get(class)
            .is_some_and(|found| found.iter().any(|&i| self.targets[i].matches(class, attr)))
    }
}

impl Declared {
    pub(crate) fn of(cx: &CheckContext<'_>) -> Result<Self, RuleConfigError> {
        let config = cx.config;
        let all_classes = project_classes(cx);
        let mut write_targets = Vec::new();
        for rule in &config.write_owners {
            let context = "write-owners.targets";
            let targets = parse_targets(cx, &all_classes, &rule.targets, "write-owners", context)?;
            write_targets.extend(targets.into_iter().filter(|t| t.key.is_none()));
        }
        let mut read_targets = Vec::new();
        for rule in &config.read_owners {
            let context = "read-owners.targets";
            let targets =
                parse_read_targets(cx, &all_classes, &rule.targets, "read-owners", context)?;
            read_targets.extend(targets.into_iter().filter(|t| t.key.is_none()));
        }
        let mut call_targets = Vec::new();
        for rule in &config.call_owners {
            let context = "call-owners.targets";
            for target in call_owner_targets(cx, &rule.targets, context)? {
                call_targets.push(target.matcher(cx, &all_classes, context)?);
            }
        }
        let (mut blocking_scopes, mut environment_scopes) = (Vec::new(), Vec::new());
        for boundary in &config.effect_boundaries {
            let forbidden = Forbidden::parse(boundary)?;
            let blocking = forbidden.covers(Wall::Blocking.forbid());
            let environment = forbidden.covers(Wall::Environment.forbid());
            if blocking || environment {
                let overrides = Overrides::Project(cx);
                // A candidate's wall is drawn around modules, and is compared with the entries
                // naming places only: the passed-to tables are left out.
                let scopes = Arc::new(BoundaryScopes::of(boundary, overrides)?);
                if blocking {
                    blocking_scopes.push(Arc::clone(&scopes));
                }
                if environment {
                    environment_scopes.push(scopes);
                }
            }
        }
        Ok(Self {
            write_targets: TargetsByClass::new(write_targets),
            read_targets: TargetsByClass::new(read_targets),
            call_targets,
            blocking_scopes,
            environment_scopes,
        })
    }

    /// Whether a `write-owners` target names attribute `attr` of the project class `class`.
    pub(crate) fn owns_writes(&self, class: &str, attr: &str) -> bool {
        self.write_targets.name(class, attr)
    }

    /// Whether a `read-owners` target names attribute `attr` of the project class `class`.
    pub(crate) fn owns_reads(&self, class: &str, attr: &str) -> bool {
        self.read_targets.name(class, attr)
    }

    /// Whether a `call-owners` target names the project function `function`.
    pub(crate) fn owns_calls(&self, function: &FuncKey) -> bool {
        self.call_targets.iter().any(|t| t.matches(function))
    }

    /// Whether an effect boundary forbidding the effects of `wall` (every blocking effect, or
    /// `reads-environment`) has `function` in its scopes.
    pub(crate) fn bounds(&self, wall: Wall, function: &FuncKey) -> bool {
        let scopes = match wall {
            Wall::Blocking => &self.blocking_scopes,
            Wall::Environment => &self.environment_scopes,
        };
        scopes.iter().any(|s| s.hold(function))
    }
}

/// The table of the contracts a report of the rule `code` is of, whose places in that table
/// the report carries ([`Diagnostic::contracts`]); none for a rule that is no contract's.
pub fn contract_table_of_rule(code: &str) -> Option<&'static str> {
    Some(match code {
        "MUT201" | "MUT205" => "write-owners",
        "MUT203" | "MUT206" => "read-owners",
        "MUT204" | "MUT207" => "call-owners",
        "EFF201" => "effect-boundaries",
        "MUT208" => "invalidation",
        "MUT209" => "walk-mirrors",
        "IMP201" | "IMP202" => "import-boundaries",
        "MUT202" => "readonly-returns",
        _ => return None,
    })
}

/// Whether a Ratchet baseline of version 8 keys the reports of the rule `code` otherwise than
/// the versions before it: a contract report by what its code reaches
/// ([`Diagnostic::reached`](heki_diagnostics::Diagnostic::reached)), and a stale-cache report by
/// the cached property. A `readonly-returns` report keeps its key.
pub fn keyed_anew_in_version_8(code: &str) -> bool {
    contract_table_of_rule(code).is_some_and(|table| table != "readonly-returns")
        || matches!(code, "MUT101" | "MUT111")
}

/// The matchers of the declared contracts, compiled once as the rules compile them, for the
/// roles of each function `heki inspect` reports on ([`Self::of`]).
pub struct ContractRoles<'c> {
    config: &'c HekiConfig,
    kb: &'c EffectiveEcosystemKb,
    decls: &'c ProjectDecls,
    write_owners: Vec<Allowance>,
    read_owners: Vec<Allowance>,
    /// Each `call-owners` contract's targets and callers.
    call_owners: Vec<(Vec<FunctionMatcher>, Allowance)>,
    /// Each `effect-boundaries` contract's scopes and allowed callees.
    effect_boundaries: Vec<(BoundaryScopes, Vec<FunctionMatcher>)>,
    /// Each `readonly-returns` contract's producers.
    readonly_returns: Vec<Vec<DottedPattern>>,
    /// The `invalidation` contracts' names.
    contracts: ConfigContracts,
}

impl<'c> ContractRoles<'c> {
    pub(crate) fn new(cx: &CheckContext<'c>) -> Result<Self, RuleConfigError> {
        let config = cx.config;
        let all_classes = crate::mut_rules::project_classes(cx);
        let write_owners = config
            .write_owners
            .iter()
            .map(|rule| {
                Allowance::new(
                    &AllowanceKeys {
                        allowed: (&rule.allowed_writers, "write-owners.allowed-writers"),
                        forbidden: (&rule.forbidden_writers, "write-owners.forbidden-writers"),
                    },
                    Overrides::Project(cx),
                )
            })
            .collect::<Result<_, _>>()?;
        let read_owners = config
            .read_owners
            .iter()
            .map(|rule| {
                Allowance::new(
                    &AllowanceKeys {
                        allowed: (&rule.allowed_readers, "read-owners.allowed-readers"),
                        forbidden: (&rule.forbidden_readers, "read-owners.forbidden-readers"),
                    },
                    Overrides::Project(cx),
                )
            })
            .collect::<Result<_, _>>()?;
        let call_owners = config
            .call_owners
            .iter()
            .map(|rule| {
                let keys = AllowanceKeys {
                    allowed: (&rule.allowed_callers, "call-owners.allowed-callers"),
                    forbidden: (&rule.forbidden_callers, "call-owners.forbidden-callers"),
                };
                let overrides = Overrides::Project(cx);
                let callers = Allowance::new(&keys, overrides)?;
                let targets = call_owner_targets(cx, &rule.targets, "call-owners.targets")?
                    .iter()
                    .map(|t| t.matcher(cx, &all_classes, "call-owners.targets"))
                    .collect::<Result<_, _>>()?;
                Ok((targets, callers))
            })
            .collect::<Result<_, RuleConfigError>>()?;
        let effect_boundaries = config
            .effect_boundaries
            .iter()
            .map(|rule| {
                let overrides = Overrides::Project(cx);
                let callees = "effect-boundaries.allow-calls";
                Ok((
                    BoundaryScopes::of(rule, overrides)?,
                    scope_entries(&rule.allow_calls, callees, overrides)?,
                ))
            })
            .collect::<Result<_, RuleConfigError>>()?;
        let readonly_returns = config
            .readonly_returns
            .iter()
            .map(|rule| patterns(&rule.producers, "readonly-returns.producers"))
            .collect::<Result<_, _>>()?;
        Ok(Self {
            config,
            kb: cx.kb,
            decls: cx.decls,
            write_owners,
            read_owners,
            call_owners,
            effect_boundaries,
            readonly_returns,
            contracts: ConfigContracts::new(config, cx.kb)?,
        })
    }

    /// The roles `key` has in the declared contracts, in configuration order, and in the
    /// ecosystem catalog. A contract one of `reports` (the reports shown with `key`) is of has
    /// the role `reported`, also when it names nothing of `key`: a write of a guarded target
    /// outside its owners is reported where it happens.
    pub fn of(&self, key: &FuncKey, reports: &[&Diagnostic]) -> Vec<ContractRole> {
        let config = self.config;
        let mut out: Vec<ContractRole> = Vec::new();
        // The place of the last contract in `out`.
        let mut last = 0;
        let reported = |kind: &str, place: usize| {
            reports.iter().any(|d| {
                contract_table_of_rule(&d.rule_code) == Some(kind)
                    && tables_of(config, kind, d).contains(&place)
            })
        };
        let mut add =
            |kind: &'static str, place: usize, name: &str, mut roles: Vec<&'static str>| {
                if reported(kind, place) {
                    roles.push("reported");
                }
                if roles.is_empty() {
                    return;
                }
                let of_table = config.sources.of_one_table(kind, place);
                let before = std::mem::replace(&mut last, place);
                match out.last_mut() {
                    // The contracts of a table with names are one to its reader.
                    Some(role) if role.kind == kind && of_table.contains(&before) => {
                        roles.retain(|r| !role.roles.contains(r));
                        role.roles.append(&mut roles);
                    }
                    _ => out.push(ContractRole {
                        kind,
                        name: name.to_owned(),
                        roles,
                    }),
                }
            };
        let owner_roles = |a: &Allowance, allowed: &'static str, forbidden: &'static str| {
            let mut roles = Vec::new();
            if a.names_allowed(key) {
                roles.push(allowed);
            }
            if a.has_forbidden() && a.in_scope(key) {
                roles.push(forbidden);
            }
            roles
        };
        for (place, (rule, a)) in config
            .write_owners
            .iter()
            .zip(&self.write_owners)
            .enumerate()
        {
            add(
                "write-owners",
                place,
                &rule.name,
                owner_roles(a, "allowed-writer", "forbidden-writer"),
            );
        }
        for (place, (rule, a)) in config.read_owners.iter().zip(&self.read_owners).enumerate() {
            add(
                "read-owners",
                place,
                &rule.name,
                owner_roles(a, "allowed-reader", "forbidden-reader"),
            );
        }
        for (place, (rule, (targets, a))) in
            config.call_owners.iter().zip(&self.call_owners).enumerate()
        {
            let mut roles = Vec::new();
            if targets.iter().any(|t| t.matches(key)) {
                roles.push("call-target");
            }
            roles.extend(owner_roles(a, "allowed-caller", "forbidden-caller"));
            add("call-owners", place, &rule.name, roles);
        }
        for (place, (rule, (scopes, callees))) in
            (config.effect_boundaries.iter().zip(&self.effect_boundaries)).enumerate()
        {
            let mut roles = Vec::new();
            if key.qualname != "<module>" && scopes.hold(key) {
                roles.push("boundary-scope");
            }
            if names_function(callees, key) {
                roles.push("allowed-callee");
            }
            add("effect-boundaries", place, &rule.name, roles);
        }
        let fqn = key.fqn();
        for (place, (rule, producers)) in
            (config.readonly_returns.iter().zip(&self.readonly_returns)).enumerate()
        {
            let roles = if producers.iter().any(|p| p.matches(&fqn)) {
                vec!["read-only-producer"]
            } else {
                Vec::new()
            };
            add("readonly-returns", place, &rule.name, roles);
        }
        for (place, (rule, names)) in (config.invalidation.iter())
            .zip(&self.contracts.invalidations)
            .enumerate()
        {
            let mut roles = Vec::new();
            if names.invalidates(self.decls, key) {
                roles.push("invalidator");
            }
            if names.exempts(self.decls, key) {
                roles.push("allowed-writer");
            }
            add("invalidation", place, &rule.name, roles);
        }
        for (place, rule) in config.import_boundaries.iter().enumerate() {
            add("import-boundaries", place, &rule.name, Vec::new());
        }
        for (place, rule) in config.walk_mirrors.iter().enumerate() {
            add("walk-mirrors", place, &rule.name, Vec::new());
        }
        if self.kb.lookup(&fqn).is_some() {
            add("ecosystem", 0, &fqn, vec!["catalog-entry"]);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn index(texts: &[&str]) -> NamespaceIndex {
        NamespaceIndex::of(texts.iter().map(|t| DottedPattern::new(t, "test").unwrap()))
    }

    /// The index answers as each pattern's `matches_def` does, whatever the pattern's shape.
    #[test]
    fn names_what_a_pattern_names() {
        let cases: &[(&[&str], &str, &str)] = &[
            (&["pkg.cfg:DEBUG"], "pkg.cfg", "DEBUG"),
            (&["pkg.cfg:DEBUG", "pkg.cfg:DEBUG"], "pkg.cfg", "DEBUG"),
            (&["pkg.cfg:DEBUG"], "pkg.cfg", "OTHER"),
            (&["pkg.cfg:DEBUG"], "pkg.other", "DEBUG"),
            (&["pkg.cfg:DEB*"], "pkg.cfg", "DEBUG"),
            (&["pkg.cfg:DEB*", "pkg.cfg:DEB*"], "pkg.cfg", "OTHER"),
            (&["pkg.*:DEBUG"], "pkg.cfg", "DEBUG"),
            (&["pkg.*:DEBUG"], "other.cfg", "DEBUG"),
            (&["pkg.cfg.*:*"], "pkg.cfg", "ANY"),
            (&["DEBUG"], "pkg.cfg", "DEBUG"),
            (&["DEBUG", "DEBUG"], "pkg.cfg", "DEBUG"),
            (&["pkg.cfg:_Cls__x"], "pkg.cfg", "Cls.__x"),
            (&["pkg.cfg:Cls.__x"], "pkg.cfg", "_Cls__x"),
        ];
        for (texts, module, name) in cases {
            let fqn = format!("{module}.{name}");
            let expected = (texts.iter()).any(|t| {
                DottedPattern::new(t, "test")
                    .unwrap()
                    .matches_def(&fqn, name)
            });
            assert_eq!(
                index(texts).names(module, name),
                expected,
                "{texts:?} {fqn}"
            );
        }
        assert!(index(&[]).is_empty());
        assert!(!index(&["pkg.cfg:DEBUG"]).is_empty());
    }
}
