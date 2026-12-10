//! The declared contracts the summaries depend on ([`heki_effect::Contracts`]), built from the
//! configuration: the `readonly-returns` producers (`MUT202`), the `invalidation` contracts
//! (`MUT208`), whether any ownership contract is declared, the names the strict
//! `read-owners` and `call-owners` contracts count unresolved accesses of (`MUT206`, `MUT207`),
//! whether a call contract counts references as calls (`MUT204`, `EFF201`), and what the effect
//! boundaries forbid outside the project (`EFF201`).
//! `heki check` and the LSP engine hand them to the analysis, so a wrapper of a producer and an
//! invalidator reached through calls are known across files without IR.

use crate::eff_rules::{forbidden_effects, names_function, scope_entries, split_lambda_scopes};
use crate::exempt_scopes::ExemptScopes;
use crate::inspect::ContractRole;
use crate::mut_rules::{
    Allowance, AllowanceKeys, ContractClasses, ContractTarget, EXTERNAL, FunctionMatcher,
    FunctionMatchers, MemberPattern, Overrides, ReadOnlyProducers, References, UnresolvedMode,
    any_receiver_member, call_owner_targets, module_name_form, named_part, names_every_callee,
    names_namespace, overrides_in, parse_read_targets, parse_targets, patterns, places,
    project_classes, split_arguments, split_item, summary_call_target,
};
use crate::{
    CheckContext, DottedPattern, RuleConfigError, RuleSelection, last_name, split_last_dot,
};
use heki_diagnostics::Diagnostic;
use heki_effect::{
    BLOCKING_EFFECTS, ContractClass, ContractSharing, Contracts, FuncKey, ITEMS_ATTR, OptInFacts,
    OverrideRoles, ProjectDecls, TypedWrites,
};
use heki_env::{AttributeEntry, ClassEntry, FunctionEntry, HekiConfig, LambdaScope, flags};
use heki_kb::{EffectiveEcosystemKb, EnvironmentAccess, EnvironmentWrite};
use heki_semantic::mangling;
use rustc_hash::{FxHashMap, FxHashSet};
use std::sync::{Arc, Mutex, PoisonError};

/// The most `invalidation` contracts a configuration may declare (one bit each).
pub const MAX_INVALIDATIONS: usize = 64;

/// One `invalidation` contract's patterns.
#[derive(Debug)]
pub(crate) struct InvalidationNames {
    /// `targets`: the configured text and its `(class, attr)` patterns.
    targets: Vec<(String, DottedPattern, DottedPattern)>,
    /// `invalidators` and `exempt-writers`, whose `Class.method` entries name the overrides
    /// with `include-overrides` ([`Overrides::ByBases`]).
    invalidators: Vec<FunctionMatcher>,
    exempt_writers: Vec<FunctionMatcher>,
    /// `exempt-decorators`: a function carrying one of them is an exempt writer too
    /// ([`Contracts::decorated_roles`]).
    pub(crate) decorators: Vec<heki_env::ExemptDecorator>,
}

fn names(entries: &[FunctionMatcher], fqn: &str, qualname: &str) -> bool {
    entries.iter().any(|p| p.names_def(fqn, qualname))
}

impl InvalidationNames {
    pub(crate) fn names_invalidator(&self, fqn: &str, qualname: &str) -> bool {
        names(&self.invalidators, fqn, qualname)
    }

    /// Whether `exempt-writers` names the function as written (`fqn`, and `qualname` for a
    /// project function).
    pub(crate) fn names_exempt_writer(&self, fqn: &str, qualname: &str) -> bool {
        names(&self.exempt_writers, fqn, qualname)
    }

    /// Whether `invalidators` names the project function `key`, as written or as an override
    /// (by the bases of its class in `project`).
    pub(crate) fn invalidates(&self, project: &ProjectDecls, key: &FuncKey) -> bool {
        self.names_invalidator(&key.fqn(), &key.qualname)
            || overrides_in(&self.invalidators, project, key)
    }

    /// Whether `exempt-writers` names the project function `key`, as written or as an override
    /// (by the bases of its class in `project`).
    pub(crate) fn exempts(&self, project: &ProjectDecls, key: &FuncKey) -> bool {
        self.names_exempt_writer(&key.fqn(), &key.qualname)
            || overrides_in(&self.exempt_writers, project, key)
    }

    /// The places in `exempt-writers` of the entries naming the project function `key`, as
    /// written or as an override ([`Self::exempts`]).
    pub(crate) fn exempt_entries<'s>(
        &'s self,
        project: &'s ProjectDecls,
        key: &'s FuncKey,
    ) -> impl Iterator<Item = usize> + 's {
        let (fqn, qualname) = (key.fqn(), key.qualname.as_str());
        (self.exempt_writers.iter().enumerate())
            .filter(move |(_, p)| p.names_def(&fqn, qualname) || p.overrides_in(project, key))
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
    /// [`Contracts::names_class_modules`].
    class_modules: bool,
    producers: ReadOnlyProducers,
    pub(crate) invalidations: Vec<InvalidationNames>,
    /// The masks of [`Contracts::invalidator_of`] by name.
    invalidators: NameMasks,
    /// What each `write-owners` contract allows and forbids, in configuration order.
    writers: Vec<Allowance>,
    /// The masks of [`Contracts::writer_contexts`] by name.
    writer_contexts: NameMasks,
    /// Each `write-owners` contract's `exempt-decorators`, in configuration order
    /// ([`Contracts::decorated_roles`]).
    writer_decorators: Vec<Vec<heki_env::ExemptDecorator>>,
    /// Whether an `invalidation` or `write-owners` contract has `include-overrides`, or a
    /// selector table of functions: only then may a function have
    /// [`Contracts::override_roles`].
    include_overrides: bool,
    /// The attribute patterns of the `read-owners` targets with `unresolved = "report"`, and of
    /// the read entries of the effect boundaries with it ([`Contracts::unresolved_read`]).
    unresolved_reads: Vec<MemberPattern>,
    /// The attribute and name patterns of the `read-owners` targets with `guarded-by`
    /// ([`Contracts::guarded_read`]).
    guarded_reads: Vec<MemberPattern>,
    /// [`Contracts::computed_reads`].
    computed_reads: bool,
    /// The last names of the `call-owners` targets with `unresolved = "report"`.
    unresolved_calls: Vec<MemberPattern>,
    /// [`Contracts::references`] and [`Contracts::reference_bases`].
    references: References,
    /// [`Contracts::marked_params`].
    marked_params: FxHashSet<String>,
    /// [`Contracts::exempt_decorators`].
    exempt_decorators: FxHashSet<String>,
    /// [`Contracts::any_callee_arguments`].
    any_callee_arguments: bool,
    /// The attributes call targets name on any receiver ([`Contracts::any_receiver_call`]).
    any_receiver_calls: FxHashSet<String>,
    /// [`Contracts::module_members`].
    module_members: bool,
    /// The `read-owners` and `write-owners` targets naming module namespace names
    /// ([`Contracts::names_namespace`]).
    namespaces: Vec<DottedPattern>,
    /// The `module:name` forms of the effect boundaries' read entries
    /// ([`Contracts::names_own_global`]): a dotted entry may name a module's name, which only
    /// the project's modules tell, and naming a class's attribute it names no module's.
    boundary_reads: Vec<DottedPattern>,
    /// The `module:name` forms of the effect boundaries' write entries: a write of such a name
    /// of a module's namespace is kept as a target's is ([`Contracts::names_namespace`]).
    boundary_writes: Vec<DottedPattern>,
    external: ExternalNames,
    /// [`Contracts::own_receiver_calls`].
    own_receiver_calls: bool,
    /// [`Contracts::write_protocols`].
    write_protocols: bool,
    /// [`Contracts::judges_handed_objects`].
    judges_handed_objects: bool,
    /// [`Contracts::lambda_scopes`].
    lambda_scopes: Vec<(LambdaScope, Vec<String>)>,
    /// The summaries keep every access a contract could name, as if one named it: the
    /// attribute reads, calls, and writes on objects of unknown class, the reads and writes of
    /// module names, the calls of library functions, and the facts an ownership contract turns
    /// on (`heki inspect --project`, [`observing_contracts`]).
    observes_every_access: bool,
}

/// What the contracts name outside the project ([`Contracts::external_call`],
/// [`Contracts::external_read`], [`Contracts::import_probes`], [`Contracts::reads_modules`]).
#[derive(Debug)]
struct ExternalNames {
    /// The `call-targets` of the boundaries forbidding `calls`, and the `call-owners` targets
    /// (`None`: too many globs).
    calls: Option<FunctionMatchers>,
    /// The `read-targets` of the boundaries forbidding `reads-targets`, and the `read-owners`
    /// targets (`None`: too many globs).
    reads: Option<FunctionMatchers>,
    /// The `write-owners` targets, an entry target by the name holding its entries (`None`:
    /// too many globs).
    writes: Option<FunctionMatchers>,
    /// The catalog's environment calls and reads, when a boundary forbids `reads-environment`.
    environment: FxHashMap<String, EnvironmentAccess>,
    /// The catalog's environment writes, when a boundary forbids `writes-environment`.
    environment_writes: FxHashMap<String, EnvironmentWrite>,
    /// The catalog's calls giving a value that changes from run to run, when a boundary forbids
    /// `nondeterminism`.
    nondeterminism: FxHashSet<String>,
    probes: bool,
    /// [`Contracts::reads_modules`].
    module_reads: bool,
}

impl ExternalNames {
    /// A bad pattern is left out: it is a configuration error of the rule of its contract,
    /// which parses every entry before it reports, and only when it runs.
    fn new(config: &HekiConfig, kb: &EffectiveEcosystemKb) -> Self {
        let forbidding = |token: &'static str| {
            config
                .effect_boundaries
                .iter()
                .filter(move |b| b.forbid.iter().any(|t| t == token))
        };
        // A call target with an argument list names what its name before the list names.
        let matchers = |texts: Vec<&str>, context: &'static str| {
            let named = texts
                .into_iter()
                .filter_map(|t| {
                    FunctionMatcher::named(split_arguments(t, context).ok()?.0, context).ok()
                })
                .collect();
            FunctionMatchers::new(named, context).ok()
        };
        let environment = if forbidding("reads-environment").next().is_some() {
            kb.entries
                .values()
                .filter_map(|e| Some((e.symbol.clone(), e.environment_access()?)))
                .collect()
        } else {
            FxHashMap::default()
        };
        let environment_writes = if forbidding("writes-environment").next().is_some() {
            kb.entries
                .values()
                .filter_map(|e| Some((e.symbol.clone(), e.environment_write()?)))
                .collect()
        } else {
            FxHashMap::default()
        };
        let nondeterminism = if forbidding("nondeterminism").next().is_some() {
            (kb.entries.values())
                .filter(|e| e.nondeterminism().is_some())
                .map(|e| e.symbol.clone())
                .collect()
        } else {
            FxHashSet::default()
        };
        // A selector table names project functions only, no name outside the project.
        let call_owners = (config.call_owners.iter())
            .flat_map(|r| r.targets.iter().filter_map(FunctionEntry::pattern));
        // A selector table names members of project classes only, no name outside the project.
        let read_owners: Vec<String> = (config.read_owners.iter())
            .flat_map(|r| r.targets.iter().filter_map(AttributeEntry::pattern))
            .map(str::to_owned)
            .collect();
        let write_owners: Vec<String> = (config.write_owners.iter())
            .flat_map(|r| r.targets.iter().filter_map(AttributeEntry::pattern))
            .map(|t| named_part(t).to_owned())
            .collect();
        Self {
            calls: matchers(
                (forbidding("calls").flat_map(|b| &b.call_targets))
                    .map(String::as_str)
                    .chain(call_owners)
                    .collect(),
                "effect-boundaries.call-targets",
            ),
            reads: matchers(
                (forbidding("reads-targets").flat_map(|b| &b.read_targets))
                    .map(String::as_str)
                    .chain(read_owners.iter().map(String::as_str))
                    .collect(),
                "effect-boundaries.read-targets",
            ),
            writes: matchers(
                write_owners.iter().map(String::as_str).collect(),
                "write-owners.targets",
            ),
            environment,
            environment_writes,
            nondeterminism,
            probes: forbidding("reads-environment")
                .any(|b| b.import_probes.as_deref() == Some("report")),
            module_reads: (config.import_boundaries.iter())
                .any(|b| b.module_reads.as_deref() == Some("report")),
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
            && !self.probes
            && !self.module_reads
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
            let overrides = Overrides::by_bases(rule.include_overrides, &config.table_sources);
            invalidations.push(InvalidationNames {
                targets,
                invalidators: places(&rule.invalidators, "invalidation.invalidators", overrides)?,
                exempt_writers: places(
                    &rule.exempt_writers,
                    "invalidation.exempt-writers",
                    overrides,
                )?,
                decorators: rule.exempt_decorators.clone(),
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
                        exempt: (&rule.exempt_methods, "write-owners.exempt-methods"),
                    },
                    Overrides::by_bases(rule.include_overrides, &config.table_sources),
                )
            })
            .collect::<Result<_, _>>()?;
        let includes = |include: Option<bool>| include.unwrap_or(flags::INCLUDE_OVERRIDES);
        // The declarations judge a selector table per function, as they judge overrides.
        let tables = |lists: &[&[FunctionEntry]]| {
            (lists.iter()).any(|entries| entries.iter().any(|e| e.pattern().is_none()))
        };
        let include_overrides = config.invalidation.iter().any(|r| {
            includes(r.include_overrides) || tables(&[&r.invalidators, &r.exempt_writers])
        }) || config.write_owners.iter().any(|r| {
            includes(r.include_overrides)
                || tables(&[&r.allowed_writers, &r.forbidden_writers, &r.exempt_methods])
        });
        let strict = |mode: &Option<String>| UnresolvedMode::named(mode.as_deref()).is_strict();
        let reads = config.read_owners.iter().filter(|r| strict(&r.unresolved));
        let calls = config.call_owners.iter().filter(|r| strict(&r.unresolved));
        // A bad pattern is the boundary's configuration error (`EFF201` parses its entries),
        // left out here.
        let boundary_reads: Vec<MemberPattern> = (config.effect_boundaries.iter())
            .filter(|b| b.unresolved.as_deref() == Some("report"))
            .flat_map(|b| {
                let targets = b.forbid.iter().any(|f| f == "reads-targets");
                (b.read_targets.iter().filter(move |_| targets)).chain(&b.read_universe)
            })
            .filter_map(|t| last_names(std::iter::once(t), "effect-boundaries.read-universe").ok())
            .flatten()
            .collect();
        let read_names = last_names(
            reads.flat_map(|r| r.targets.iter().map(AttributeEntry::member_text)),
            "read-owners.targets",
        );
        let producers = ReadOnlyProducers::new(config)?;
        // The read names' error comes before the call names' (the order of the keys).
        let read_names = read_names?;
        let guarded = config.read_owners.iter().filter(|r| r.guarded_by.is_some());
        // A target outside the project (`<external>._*`) is read by name, its reads judged too.
        let guarded_reads = distinct_last_names(
            guarded.flat_map(|r| r.targets.iter().map(AttributeEntry::member_text)),
            "read-owners.targets",
        )?;
        let unresolved_calls =
            call_last_names(calls.flat_map(|r| r.targets.iter().map(summary_call_target)));
        let unresolved_calls = unresolved_calls?;
        let class_modules = producers.names_modules()
            || invalidations
                .iter()
                .flat_map(|c| &c.targets)
                .any(|(_, class, _)| class.module().is_some());
        Ok(Self {
            ownership: declares_ownership(config),
            class_modules,
            producers,
            invalidations,
            invalidators: NameMasks::default(),
            writers,
            writer_contexts: NameMasks::default(),
            writer_decorators: (config.write_owners.iter())
                .map(|r| r.exempt_decorators.clone())
                .collect(),
            include_overrides,
            guarded_reads,
            computed_reads: !boundary_reads.is_empty(),
            unresolved_reads: (read_names.into_iter()).chain(boundary_reads).collect(),
            unresolved_calls,
            references: counts_references(config),
            marked_params: marked_params(config),
            exempt_decorators: heki_env::exempt_decorator_names(config)
                .chain(
                    config
                        .write_owners
                        .iter()
                        .flat_map(|r| &r.allowed_writers_decorated_by),
                )
                .cloned()
                .collect(),
            any_callee_arguments: call_target_texts(config).any(names_every_callee),
            any_receiver_calls: any_receiver_calls(config),
            module_members: call_target_texts(config).any(|t| {
                split_arguments(t, "call-targets").is_ok_and(|(name, _)| name.contains(':'))
            }),
            namespaces: (config.read_owners.iter().flat_map(|r| &r.targets))
                .chain(config.write_owners.iter().flat_map(|r| &r.targets))
                .filter_map(AttributeEntry::pattern)
                .filter(|t| names_namespace(t))
                .filter_map(|t| DottedPattern::new(t, "write-owners.targets").ok())
                .collect(),
            boundary_reads: (config.effect_boundaries.iter())
                .flat_map(|b| {
                    b.read_targets
                        .iter()
                        .chain(&b.read_universe)
                        .chain(&b.allow_reads)
                })
                .filter_map(|t| module_name_form(t))
                .filter_map(|t| DottedPattern::new(&t, "effect-boundaries.read-universe").ok())
                .collect(),
            boundary_writes: (config.effect_boundaries.iter())
                .flat_map(|b| {
                    (b.write_targets.iter())
                        .chain(&b.write_universe)
                        .chain(&b.allow_writes)
                })
                .filter_map(|t| module_name_form(t))
                .filter_map(|t| DottedPattern::new(&t, "effect-boundaries.write-universe").ok())
                .collect(),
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
                let judges_writes =
                    !b.write_universe.is_empty() || b.forbid.iter().any(|f| f == "writes-targets");
                judges_writes && b.fresh_objects.as_deref() != Some("report")
            }),
            // A bad lambda scope is a configuration error of `EFF201`, which parses it before it
            // reports.
            lambda_scopes: (config.effect_boundaries.iter())
                .flat_map(|b| {
                    let classes = b.lambda_parameters.clone();
                    (b.scopes.iter())
                        .filter_map(|t| LambdaScope::parse(t)?)
                        .map(move |scope| (scope, classes.clone()))
                })
                .collect(),
            observes_every_access: false,
        })
    }
}

/// [`last_names`] of call targets, whose argument lists name no function. A target naming
/// every callee (`*(module="pkg.*")`) names calls by their arguments, which a call on an object
/// of unknown class passes as any call does: no name of it is unresolved.
fn call_last_names<'t>(
    targets: impl Iterator<Item = &'t str>,
) -> Result<Vec<MemberPattern>, RuleConfigError> {
    let context = "call-owners.targets";
    let names: Vec<&str> = targets
        .filter(|t| !names_every_callee(t))
        .map(|t| Ok(split_arguments(t, context)?.0))
        .collect::<Result<_, RuleConfigError>>()?;
    // An attribute on any receiver is named at its call sites, never left unresolved.
    let named = (names.into_iter()).filter(|n| matches!(any_receiver_member(n, context), Ok(None)));
    last_names(named, context)
}

/// [`Contracts::any_receiver_call`] of `config`: the attribute of each call target naming one on
/// any receiver. A malformed one is left out: it is a configuration error of the rule of its
/// contract.
fn any_receiver_calls(config: &HekiConfig) -> FxHashSet<String> {
    call_target_texts(config)
        .filter_map(|t| {
            let (name, _) = split_arguments(t, "call-targets").ok()?;
            Some(any_receiver_member(name, "call-targets").ok()??.to_owned())
        })
        .collect()
}

/// [`Contracts::marked_params`] of `config`. A bad argument list is left out: it is a
/// configuration error of the rule of its contract, which parses it before it reports.
fn marked_params(config: &HekiConfig) -> FxHashSet<String> {
    call_target_texts(config)
        .filter_map(|t| split_arguments(t, "call-targets").ok()?.1)
        .flatten()
        .map(|(name, _)| name)
        .collect()
}

/// The texts of the call targets of `config`: the `call-owners` targets and the `call-targets`
/// of the boundaries forbidding `calls`. A selector table has neither an argument list nor an
/// `<any>` receiver.
fn call_target_texts(config: &HekiConfig) -> impl Iterator<Item = &str> {
    let calls = (config.call_owners.iter())
        .flat_map(|r| r.targets.iter().filter_map(FunctionEntry::pattern));
    let boundaries = config
        .effect_boundaries
        .iter()
        .filter(|b| b.forbid.iter().any(|t| t == "calls"))
        .flat_map(|b| &b.call_targets)
        .map(String::as_str);
    calls.chain(boundaries)
}

/// The patterns of the last dotted names of `targets` (`children` of `pkg.Reference.children`),
/// as members of any class: an object of unknown class may be of any. A target naming symbols
/// outside the project only (`<external>._*`) names no member of an object of unknown class.
fn last_names(
    targets: impl Iterator<Item = impl AsRef<str>>,
    context: &'static str,
) -> Result<Vec<MemberPattern>, RuleConfigError> {
    distinct_last_names(
        targets.filter(|t| !t.as_ref().starts_with(EXTERNAL)),
        context,
    )
}

/// The patterns of the last dotted names of `targets`, each once, those outside the project
/// (`<external>._*`) included.
fn distinct_last_names(
    targets: impl Iterator<Item = impl AsRef<str>>,
    context: &'static str,
) -> Result<Vec<MemberPattern>, RuleConfigError> {
    // Every access of an unknown class is tried against each pattern, and many targets share a
    // last name (`_[!_]*` of each class whose private members a contract owns): each name is
    // kept once.
    let mut seen = FxHashSet::default();
    targets
        .map(|t| last_name(t.as_ref()).to_owned())
        .filter(|name| seen.insert(name.clone()))
        .map(|name| MemberPattern::new(&name, None, &ContractClasses::default(), context))
        .collect()
}

impl Contracts for ConfigContracts {
    fn rows_moved(&self, project: &ProjectDecls) -> bool {
        let moved = |entries: &[FunctionMatcher]| entries.iter().any(|m| m.rows_moved(project));
        (self.invalidations.iter()).any(|i| moved(&i.invalidators) || moved(&i.exempt_writers))
            || self.writers.iter().any(|a| a.rows_moved(project))
    }

    fn read_rows(&self, project: &ProjectDecls) {
        let read = |entries: &[FunctionMatcher]| entries.iter().for_each(|m| m.read_rows(project));
        for i in &self.invalidations {
            read(&i.invalidators);
            read(&i.exempt_writers);
        }
        self.writers.iter().for_each(|a| a.read_rows(project));
    }

    fn ownership(&self) -> bool {
        self.ownership
    }

    fn names_class_modules(&self) -> bool {
        self.class_modules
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

    fn decorated_roles(&self, marks: &[heki_effect::exempt_marks::ExemptMark]) -> OverrideRoles {
        let exempts = |entries: &[heki_env::ExemptDecorator]| {
            heki_effect::exempt_marks::exempting(entries, marks)
                .next()
                .is_some()
        };
        OverrideRoles {
            exempt_writer: mask(&self.invalidations, |c| exempts(&c.decorators)),
            writer_contexts: (self.writer_decorators.iter().enumerate())
                .fold(0, |acc, (k, entries)| {
                    acc | u64::from(exempts(entries)) << (2 * (k % 32))
                }),
        }
    }

    fn exempt_writer(&self, fqn: &str, qualname: &str) -> u64 {
        mask(&self.invalidations, |c| {
            c.names_exempt_writer(fqn, qualname)
        })
    }

    fn overriding_invalidator(&self, func: &FuncKey, project: &ProjectDecls) -> u64 {
        if !self.include_overrides {
            return 0;
        }
        mask(&self.invalidations, |c| {
            overrides_in(&c.invalidators, project, func)
        })
    }

    fn override_roles(&self, func: &FuncKey, project: &ProjectDecls) -> OverrideRoles {
        if !self.include_overrides {
            return OverrideRoles::default();
        }
        OverrideRoles {
            exempt_writer: mask(&self.invalidations, |c| {
                overrides_in(&c.exempt_writers, project, func)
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
            || names(&self.external.calls)
            || names(&self.external.reads)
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
        self.observes_every_access
            || !self.namespaces.is_empty()
            || !self.boundary_reads.is_empty()
            || !self.boundary_writes.is_empty()
    }

    fn names_namespace(&self, module: &str, name: &str) -> bool {
        if self.observes_every_access {
            return true;
        }
        let fqn = format!("{module}.{name}");
        (self.namespaces.iter().chain(&self.boundary_reads))
            .chain(&self.boundary_writes)
            .any(|p| p.matches_def(&fqn, name))
    }

    fn names_own_global(&self, module: &str, name: &str) -> bool {
        if self.observes_every_access {
            return true;
        }
        let fqn = format!("{module}.{name}");
        self.boundary_reads
            .iter()
            .any(|p| p.matches_def(&fqn, name))
    }

    fn import_probes(&self) -> bool {
        self.external.probes
    }

    fn reads_modules(&self) -> bool {
        self.external.module_reads
    }

    fn references(&self) -> bool {
        self.references != References::Ignored
    }

    fn reference_bases(&self) -> bool {
        self.references >= References::CallsAndBases
    }

    fn reference_reads(&self) -> bool {
        self.references == References::Reads
    }

    fn exempt_decorators(&self) -> &FxHashSet<String> {
        &self.exempt_decorators
    }

    fn marked_params(&self) -> &FxHashSet<String> {
        &self.marked_params
    }

    fn lambda_scopes(&self) -> &[(LambdaScope, Vec<String>)] {
        &self.lambda_scopes
    }

    fn any_callee_arguments(&self) -> bool {
        self.any_callee_arguments
    }

    fn any_receiver_call(&self, name: &str) -> bool {
        self.any_receiver_calls.contains(name)
    }

    fn module_members(&self) -> bool {
        self.module_members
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
        .filter(|b| b.forbid.iter().any(|t| t == "calls"))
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
        && contracts.unresolved_calls.is_empty()
        && contracts.references == References::Ignored
        && contracts.marked_params.is_empty()
        && !contracts.module_members
        && contracts.namespaces.is_empty()
        && contracts.external.is_empty()
        && contracts.lambda_scopes.is_empty()
        && contracts.exempt_decorators.is_empty()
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
        exclusive: selection.is_enabled("EFF110"),
        // `EFF114` reads which project functions never return normally
        // (`MustExec::never_returns`), and `EFF109`'s exact tier which calls are made on every
        // return to every implementation (`CallSite::complete`, `CallSite::on_every_return`).
        must_effects: crate::eff_rules::MUST_EFFECT_RULES
            .iter()
            .chain(&["EFF114", "EFF109"])
            .any(|code| selection.is_enabled(code)),
        kept_values: crate::mut_rules::KEPT_VALUE_RULES
            .iter()
            .any(|code| selection.is_enabled(code)),
        call_cycles: selection.is_enabled("EFF114"),
        // `EFF117` finds the functions handed to threads among the handoffs.
        unawaited_handoffs: ["EFF115", "EFF116", "EFF117"]
            .iter()
            .any(|code| selection.is_enabled(code)),
        guarded: selection.is_enabled("EFF117"),
        checkpoints: selection.is_enabled("EFF118"),
        // `EFF124` reads the output among the effects around raises.
        output: selection.is_enabled("EFF124"),
        task_scopes: selection.is_enabled("EFF119"),
        fresh_returns: selection.is_enabled("MUT119"),
        // `EFF124` reads the module globals among the effects around raises.
        shared_state: selection.is_enabled("EFF124"),
        blind_spots: false,
        imports: ["IMP101", "IMP102", "IMP104", "IMP302"]
            .iter()
            .any(|code| selection.is_enabled(code)),
        only_read: false,
        suggestions: false,
        dispatch: false,
        class_owners: false,
        raises: selection.is_enabled("EFF121") || selection.is_enabled("EFF124"),
        raise_effects: selection.is_enabled("EFF124"),
        slot_classes: false,
        environment: false,
    }
}

/// [`opt_in_facts`] with the facts `heki inspect` reads besides the rules: the shared state
/// functions change, their writes to the output (`ExecEffectKind::Output`), what they return
/// (`returns.origins`), the parameters they only read (`only_reads`), and the calls heki is
/// blind to, a library function the catalog has no entry for among them (`purity`). `heki
/// check` computes them only for the rules it runs.
pub fn inspect_facts(selection: &RuleSelection) -> OptInFacts {
    OptInFacts {
        blind_spots: true,
        return_origins: true,
        shared_state: true,
        output: true,
        only_read: true,
        dispatch: true,
        raises: true,
        raise_effects: true,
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
    blocking_scopes: Vec<FunctionMatcher>,
    /// The scopes of the effect boundaries forbidding `reads-environment`.
    environment_scopes: Vec<FunctionMatcher>,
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
            Self::Environment => "reads-environment",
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
            read_targets.extend(targets);
        }
        let mut call_targets = Vec::new();
        for rule in &config.call_owners {
            let context = "call-owners.targets";
            for target in call_owner_targets(cx, &rule.targets, context)? {
                call_targets.extend(target.definition_matcher(cx, &all_classes, context)?);
            }
        }
        let (mut blocking_scopes, mut environment_scopes) = (Vec::new(), Vec::new());
        for boundary in &config.effect_boundaries {
            let forbidden = forbidden_effects(boundary)?;
            let blocking = BLOCKING_EFFECTS.iter().all(|e| forbidden.contains_key(e));
            let environment = (boundary.forbid.iter()).any(|t| t == Wall::Environment.forbid());
            if blocking || environment {
                let overrides = Overrides::of(boundary.include_overrides, cx, &all_classes);
                let context = "effect-boundaries.scopes";
                // A candidate's wall is drawn around modules, and is compared with the entries
                // naming places only: the ones naming lambdas or what a call passes are left out.
                let (_, places) = split_lambda_scopes(&boundary.scopes);
                let scopes = scope_entries(&places, context, overrides)?;
                if blocking {
                    blocking_scopes.extend(scopes.iter().cloned());
                }
                if environment {
                    environment_scopes.extend(scopes);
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
        names_function(scopes, function)
    }
}

/// A name a contract of the configuration gives project definitions by, with the patterns the
/// rules compile from it.
pub(crate) struct ConfiguredName<'c> {
    /// The contract's kind and name, and the key the name is configured under.
    pub kind: &'static str,
    pub contract: &'c str,
    pub key: &'static str,
    pub text: &'c str,
    /// The name without its item key or argument list, then the part of that before its last
    /// dot: the class or module holding a member ([`FunctionMatcher`], `parse_targets`).
    pub patterns: Vec<DottedPattern>,
}

/// Every name the contracts of `config` give project functions, classes, attributes, or modules
/// by (effects and messages are no names).
pub(crate) fn configured_names(config: &HekiConfig) -> Vec<ConfiguredName<'_>> {
    fn add<'c>(
        out: &mut Vec<ConfiguredName<'c>>,
        kind: &'static str,
        contract: &'c str,
        lists: &[(&'static str, Vec<&'c str>)],
    ) {
        for (key, texts) in lists {
            let key = *key;
            for &text in texts {
                let base = split_item(text).map_or(text, |(base, _)| base);
                let base = base.strip_suffix(ITEMS_ATTR).unwrap_or(base);
                let base = split_arguments(base, key).map_or(base, |(name, _)| name);
                let holder = split_last_dot(base).map(|(holder, _)| holder);
                let patterns = std::iter::once(base)
                    .chain(holder)
                    .filter_map(|p| DottedPattern::new(p, key).ok())
                    .collect();
                out.push(ConfiguredName {
                    kind,
                    contract,
                    key,
                    text,
                    patterns,
                });
            }
        }
    }
    fn texts(entries: &[String]) -> Vec<&str> {
        entries.iter().map(String::as_str).collect()
    }
    fn targets(entries: &[AttributeEntry]) -> Vec<&str> {
        entries.iter().filter_map(AttributeEntry::pattern).collect()
    }
    fn functions(entries: &[FunctionEntry]) -> Vec<&str> {
        entries.iter().filter_map(FunctionEntry::pattern).collect()
    }
    // A selector table gives no single name.
    fn patterns(entries: &[ClassEntry]) -> Vec<&str> {
        (entries.iter())
            .filter(|e| matches!(e, ClassEntry::Pattern(_)))
            .map(ClassEntry::text)
            .collect()
    }
    let mut out = Vec::new();
    for r in &config.write_owners {
        let lists = [
            ("targets", targets(&r.targets)),
            ("allowed-writers", functions(&r.allowed_writers)),
            ("forbidden-writers", functions(&r.forbidden_writers)),
            (
                "forbid-cached-property-on",
                patterns(&r.forbid_cached_property_on),
            ),
            ("exempt-methods", functions(&r.exempt_methods)),
            ("allowed-protocols", patterns(&r.allowed_protocols)),
            ("universe", patterns(&r.universe)),
        ];
        add(&mut out, "write-owners", &r.name, &lists);
    }
    for r in &config.read_owners {
        let lists = [
            ("targets", targets(&r.targets)),
            ("allowed-readers", functions(&r.allowed_readers)),
            ("forbidden-readers", functions(&r.forbidden_readers)),
            ("exempt-methods", functions(&r.exempt_methods)),
            ("allowed-protocols", patterns(&r.allowed_protocols)),
        ];
        add(&mut out, "read-owners", &r.name, &lists);
    }
    for r in &config.call_owners {
        let lists = [
            ("targets", functions(&r.targets)),
            ("allowed-callers", functions(&r.allowed_callers)),
            ("forbidden-callers", functions(&r.forbidden_callers)),
            ("exempt-methods", functions(&r.exempt_methods)),
            ("allowed-protocols", patterns(&r.allowed_protocols)),
        ];
        add(&mut out, "call-owners", &r.name, &lists);
    }
    for r in &config.effect_boundaries {
        let lists = [
            ("scopes", texts(&r.scopes)),
            ("write-targets", texts(&r.write_targets)),
            ("read-targets", texts(&r.read_targets)),
            ("call-targets", texts(&r.call_targets)),
            ("allow-writes", texts(&r.allow_writes)),
            ("write-universe", texts(&r.write_universe)),
            ("allow-reads", texts(&r.allow_reads)),
            ("read-universe", texts(&r.read_universe)),
            ("allowed-callees", texts(&r.allowed_callees)),
        ];
        add(&mut out, "effect-boundaries", &r.name, &lists);
    }
    for r in &config.readonly_returns {
        add(
            &mut out,
            "readonly-returns",
            &r.name,
            &[("producers", texts(&r.producers))],
        );
    }
    for r in &config.invalidation {
        let lists = [
            ("targets", texts(&r.targets)),
            ("invalidators", functions(&r.invalidators)),
            ("exempt-writers", functions(&r.exempt_writers)),
        ];
        add(&mut out, "invalidation", &r.name, &lists);
    }
    out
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
        "IMP201" | "IMP202" => "import-boundaries",
        "EFF202" => "path-boundaries",
        "MUT202" => "readonly-returns",
        _ => return None,
    })
}

/// The role of a function an `exempt-decorators` entry of the contract exempts.
const DECORATED: &str = "exempt-by-decorator";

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
    effect_boundaries: Vec<(Vec<FunctionMatcher>, Vec<FunctionMatcher>)>,
    /// The functions each contract's `exempt-decorators` exempts, by kind
    /// ([`crate::exempt_scopes::ExemptScopes`]; the owner contracts' are in their allowances).
    effect_decorated: Vec<ExemptScopes>,
    import_decorated: Vec<ExemptScopes>,
    invalidation_decorated: Vec<ExemptScopes>,
    /// Each `readonly-returns` contract's producers.
    readonly_returns: Vec<Vec<DottedPattern>>,
    /// The `invalidation` contracts' names.
    contracts: ConfigContracts,
}

impl<'c> ContractRoles<'c> {
    pub(crate) fn new(cx: &CheckContext<'c>) -> Result<Self, RuleConfigError> {
        let config = cx.config;
        let all_classes = crate::mut_rules::project_classes(cx);
        let known = std::sync::OnceLock::new();
        let decorated = |entries: &[heki_env::ExemptDecorator]| {
            crate::mut_rules::decorated_for(cx, entries, &known)
        };
        let scopes =
            |entries: &[heki_env::ExemptDecorator]| ExemptScopes::new(entries, decorated(entries));
        let write_owners = config
            .write_owners
            .iter()
            .map(|rule| {
                Allowance::new(
                    &AllowanceKeys {
                        allowed: (&rule.allowed_writers, "write-owners.allowed-writers"),
                        forbidden: (&rule.forbidden_writers, "write-owners.forbidden-writers"),
                        exempt: (&rule.exempt_methods, "write-owners.exempt-methods"),
                    },
                    Overrides::of(rule.include_overrides, cx, &all_classes),
                )
                .map(|allowance| {
                    let entries = &rule.exempt_decorators;
                    allowance.with_exempt_decorators(entries, decorated(entries))
                })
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
                        exempt: (&rule.exempt_methods, "read-owners.exempt-methods"),
                    },
                    Overrides::of(rule.include_overrides, cx, &all_classes),
                )
                .map(|allowance| {
                    let entries = &rule.exempt_decorators;
                    allowance.with_exempt_decorators(entries, decorated(entries))
                })
            })
            .collect::<Result<_, _>>()?;
        let call_owners = config
            .call_owners
            .iter()
            .map(|rule| {
                let keys = AllowanceKeys {
                    allowed: (&rule.allowed_callers, "call-owners.allowed-callers"),
                    forbidden: (&rule.forbidden_callers, "call-owners.forbidden-callers"),
                    exempt: (&rule.exempt_methods, "call-owners.exempt-methods"),
                };
                let overrides = Overrides::of(rule.include_overrides, cx, &all_classes);
                let callers = Allowance::new(&keys, overrides)?.with_exempt_decorators(
                    &rule.exempt_decorators,
                    decorated(&rule.exempt_decorators),
                );
                let targets = call_owner_targets(cx, &rule.targets, "call-owners.targets")?
                    .iter()
                    .map(|t| t.definition_matcher(cx, &all_classes, "call-owners.targets"))
                    .collect::<Result<Vec<_>, _>>()?
                    .into_iter()
                    .flatten()
                    .collect();
                Ok((targets, callers))
            })
            .collect::<Result<_, RuleConfigError>>()?;
        let effect_boundaries = config
            .effect_boundaries
            .iter()
            .map(|rule| {
                let overrides = Overrides::of(rule.include_overrides, cx, &all_classes);
                let callees = "effect-boundaries.allowed-callees";
                Ok((
                    scope_entries(&rule.scopes, "effect-boundaries.scopes", overrides)?,
                    scope_entries(&rule.allowed_callees, callees, overrides)?,
                ))
            })
            .collect::<Result<_, RuleConfigError>>()?;
        let effect_decorated = (config.effect_boundaries.iter())
            .map(|r| scopes(&r.exempt_decorators))
            .collect();
        let import_decorated = (config.import_boundaries.iter())
            .map(|r| scopes(&r.exempt_decorators))
            .collect();
        let invalidation_decorated = (config.invalidation.iter())
            .map(|r| scopes(&r.exempt_decorators))
            .collect();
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
            effect_decorated,
            import_decorated,
            invalidation_decorated,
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
        let mut out = Vec::new();
        let reported = |kind: &str, place: usize| {
            reports.iter().any(|d| {
                contract_table_of_rule(&d.rule_code) == Some(kind)
                    && u32::try_from(place).is_ok_and(|p| d.contracts.contains(&p))
            })
        };
        let mut add =
            |kind: &'static str, place: usize, name: &str, mut roles: Vec<&'static str>| {
                if reported(kind, place) {
                    roles.push("reported");
                }
                if !roles.is_empty() {
                    out.push(ContractRole {
                        kind,
                        name: name.to_owned(),
                        roles,
                    });
                }
            };
        let owner_roles = |a: &Allowance, allowed: &'static str, forbidden: &'static str| {
            let mut roles = Vec::new();
            if a.names_allowed(key) {
                roles.push(allowed);
            }
            if a.exempts(key) {
                roles.push("exempt-method");
            }
            if a.decorates(key) {
                roles.push(DECORATED);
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
            if key.qualname != "<module>" && names_function(scopes, key) {
                roles.push("boundary-scope");
            }
            if names_function(callees, key) {
                roles.push("allowed-callee");
            }
            if self.effect_decorated[place].exempts(key) {
                roles.push(DECORATED);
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
                roles.push("exempt-writer");
            }
            if !self.invalidation_decorated[place]
                .exempting_exactly(key)
                .is_empty()
            {
                roles.push(DECORATED);
            }
            add("invalidation", place, &rule.name, roles);
        }
        for (place, rule) in config.import_boundaries.iter().enumerate() {
            let decorated = self.import_decorated[place].exempts(key);
            let roles = if decorated {
                vec![DECORATED]
            } else {
                Vec::new()
            };
            add("import-boundaries", place, &rule.name, roles);
        }
        if self.kb.lookup(&fqn).is_some() {
            add("ecosystem", 0, &fqn, vec!["catalog-entry"]);
        }
        out
    }
}
