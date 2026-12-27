//! The allowed functions the help of a contract report names (`Diagnostic::allowed_examples`):
//! public project functions and methods whose own body does what the report shows, from a place
//! the contract allows, each with its file. A `write-owners`, `read-owners`, or `call-owners`
//! contract allows the functions its `allowed-*` patterns name, and every function outside its
//! `forbidden-*` patterns; an `invalidation` contract allows the writes of its exempt writers and
//! of the functions that announce every write of the target on every path. The functions come
//! from the index, as every other fact of a report, so the language server's check of one file
//! names the same ones as `heki check`. They carry no line: a line of another file moves with
//! every edit above it, which leaves the facts the help names the same.

use super::{
    Allowance, AllowanceKeys, FunctionMatcher, Named, Overrides, items_target, named_part, places,
};
use crate::allowance_uses::par;
use crate::{CheckContext, DottedPattern, RuleSelection, last_name};
use heki_diagnostics::AllowedExample;
use heki_effect::{EffectSummary, FileSummary, FuncKey, ProjectIndex, SiteRole};
use heki_env::{AttributeEntry, FunctionEntry, HekiConfig};
use heki_semantic::mangling::unmangled;
use rustc_hash::FxHashMap;
use std::cell::LazyCell;
use std::collections::{BTreeMap, BTreeSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};

/// How many functions the help of one report names.
const NAMED: usize = 3;

/// The rules whose reports name allowed functions: an edit of the functions a contract allows
/// can change their help in every other file ([`example_digest`]).
pub const EXAMPLE_RULES: &[&str] = &[
    "MUT208", "MUT201", "MUT203", "MUT204", "MUT205", "MUT206", "MUT207",
];

/// One function found doing what a report shows, with its file.
type Found<'a> = (&'a FuncKey, &'a Path);

/// The functions found for the reports of one key, by target, member, and fully qualified name.
type ByTarget<'a> = BTreeMap<String, BTreeMap<String, BTreeMap<String, Found<'a>>>>;

/// The functions doing what the reports of a `MergedReports` show from places their contracts
/// allow, for the keys, targets, and members the reports name: by key, target, member, and
/// fully qualified name.
pub(crate) struct AllowedExamples<'a, K> {
    wanted: BTreeMap<K, ByTarget<'a>>,
    /// Every key, target, and member is wanted ([`Self::every`]).
    every: bool,
}

/// The functions [`AllowedExamples::every`] found, by key, target, and member: the first
/// [`NAMED`] by fully qualified name, each with its file.
pub(crate) type ExampleTable<K> =
    BTreeMap<K, BTreeMap<String, BTreeMap<String, Vec<(FuncKey, PathBuf)>>>>;

impl<'a, K: Ord + Clone> AllowedExamples<'a, K> {
    pub(super) fn wanting<'k>(names: impl Iterator<Item = (&'k K, &'k str, &'k str)>) -> Self
    where
        K: 'k,
    {
        let mut wanted: BTreeMap<K, ByTarget<'a>> = BTreeMap::new();
        for (key, target, named) in names {
            wanted
                .entry(key.clone())
                .or_default()
                .entry(target.to_owned())
                .or_default()
                .entry(named.to_owned())
                .or_default();
        }
        Self {
            wanted,
            every: false,
        }
    }

    /// What `collect` finds for every key, target, and member.
    pub(crate) fn every(collect: impl FnOnce(&mut Self)) -> ExampleTable<K> {
        let mut all = Self {
            wanted: BTreeMap::new(),
            every: true,
        };
        collect(&mut all);
        let named = |found: BTreeMap<String, Found<'a>>| {
            (found.into_values().take(NAMED))
                .map(|(func, path)| (func.clone(), path.to_path_buf()))
                .collect()
        };
        let members = |members: BTreeMap<_, _>| {
            (members.into_iter())
                .map(|(member, found)| (member, named(found)))
                .collect()
        };
        (all.wanted.into_iter())
            .map(|(key, targets)| {
                let targets = targets.into_iter().map(|(t, m)| (t, members(m)));
                (key, targets.collect())
            })
            .collect()
    }

    /// Take the functions `table` holds for the keys, targets, and members wanted.
    pub(crate) fn take_from(&mut self, table: &'a ExampleTable<K>) {
        for (key, targets) in &mut self.wanted {
            for (target, members) in targets.iter_mut() {
                for (named, found) in members.iter_mut() {
                    let kept =
                        (table.get(key).and_then(|t| t.get(target))).and_then(|m| m.get(named));
                    for (func, path) in kept.into_iter().flatten() {
                        found.entry(func.fqn()).or_insert((func, path.as_path()));
                    }
                }
            }
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.wanted.is_empty()
    }

    /// Whether a function found under `key` can be kept ([`Self::add`]): some report under it
    /// wants one, or every key is wanted.
    pub(super) fn wants(&self, key: &K) -> bool {
        self.every || self.wanted.contains_key(key)
    }

    /// Record that `func`, defined in `path`, does what a report under `key` and `name`
    /// shows, from a place its contract allows.
    pub(crate) fn add(&mut self, (key, name): (&K, Named<'_>), func: &'a FuncKey, path: &'a Path) {
        let found = if self.every {
            let targets = self.wanted.entry(key.clone()).or_default();
            let members = targets.entry(name.target.to_owned()).or_default();
            members.entry(name.named.to_owned()).or_default()
        } else {
            let Some(found) = self
                .wanted
                .get_mut(key)
                .and_then(|targets| targets.get_mut(name.target))
                .and_then(|members| members.get_mut(name.named))
            else {
                return;
            };
            found
        };
        found.entry(func.fqn()).or_insert((func, path));
    }

    /// The functions found for the report under `key` naming `target` and `named`: the first
    /// [`NAMED`] by fully qualified name.
    pub(super) fn found_for(&self, key: &K, target: &str, named: &str) -> Vec<Found<'a>> {
        self.wanted
            .get(key)
            .and_then(|targets| targets.get(target))
            .and_then(|members| members.get(named))
            .into_iter()
            .flat_map(BTreeMap::values)
            .take(NAMED)
            .copied()
            .collect()
    }
}

/// The help of a contract report: the contract's `message`, then the functions `found` doing
/// what the report shows from places the contract allows (`who` of `named`), and those functions
/// with their files as the report's `allowed_examples`.
pub(super) fn contract_help(
    note: Option<&str>,
    (who, named): (&str, &str),
    found: &[Found<'_>],
) -> (Option<String>, Vec<AllowedExample>) {
    let examples: Vec<AllowedExample> = found
        .iter()
        .map(|&(func, path)| AllowedExample {
            fqn: func.fqn(),
            path: path.to_path_buf(),
        })
        .collect();
    // By fully qualified name, which names the module: the file's path is written relative to
    // the working directory by `heki check` and absolute by the language server.
    let listed: Vec<String> = examples.iter().map(|e| format!("`{}`", e.fqn)).collect();
    // A reader who takes them for the fix calls `pay` for a refund.
    let examples_text = (!listed.is_empty()).then(|| {
        let listed = listed.join(", ");
        format!(
            "{who} of {named}, as examples only: {listed}. When none does what this code means, \
             add a function where the contract allows it, or ask the contract's owner"
        )
    });
    (crate::message_then_help(note, examples_text), examples)
}

/// Whether a report can name `func` as a function doing what it shows: a public function or a
/// method of a public class, which other code may call. Not a scope nested in a function (a
/// lambda, a comprehension, a nested function), a private helper (`_name`), or a special method
/// (`__init__`, `__deepcopy__`), which construction and the protocols of the language call.
fn public_function(func: &FuncKey) -> bool {
    func.qualname
        .split('.')
        .all(|name| !name.starts_with(['_', '<']))
}

/// The functions of the project that can be places to access a contract's targets from
/// ([`public_function`], and declared by their module, so no class body), with their defining
/// files and final summaries. The module's own declarations are part of its summary: reading them
/// reads nothing of the project's declarations a later edit could change. One file after another:
/// checks wait for the table made of them ([`crate::shared_tables::OncePerState`]).
pub(super) fn place_functions<'a>(
    cx: &CheckContext<'a>,
) -> impl Iterator<Item = (&'a FuncKey, &'a Path, &'a EffectSummary)> {
    let index = cx.index;
    (index.files().iter()).flat_map(|(path, file)| places_in(index, path, file))
}

fn places_in<'a>(
    index: &'a ProjectIndex,
    path: &'a Path,
    file: &'a FileSummary,
) -> impl Iterator<Item = (&'a FuncKey, &'a Path, &'a EffectSummary)> {
    (file.functions.iter())
        .filter(|(key, _)| file.decls.functions.contains_key(&key.qualname))
        .filter(move |(key, _)| index.file_of(key) == Some(path) && public_function(key))
        .map(move |(key, s)| (key, path, &**s))
}

/// [`place_functions`] for the contracts whose allowances are `allowances`, each function with
/// the contracts (`key` of their allowance, in the order given) that name it as a place
/// ([`Allowance::names_place`]): one pass over the functions answers for every contract, and a
/// contract `wanted` leaves out (one no report wants a function of) is not asked.
pub(super) fn placed_functions<'a, 'r, K: Copy + Send + Sync + 'r>(
    cx: &CheckContext<'a>,
    allowances: impl Iterator<Item = (K, &'r Allowance)>,
    wanted: impl Fn(&K) -> bool,
) -> Vec<(&'a FuncKey, &'a Path, &'a EffectSummary, Vec<K>)> {
    let allowances: Vec<(K, &Allowance)> = allowances.filter(|(k, _)| wanted(k)).collect();
    let placed = |(key, path, s)| {
        let placed: Vec<K> = (allowances.iter())
            .filter(|(_, a)| a.names_place(key))
            .map(|&(k, _)| k)
            .collect();
        (!placed.is_empty()).then_some((key, path, s, placed))
    };
    // One task per file, in the judgment that asked; the files' order is kept, as the serial
    // walk had it.
    let files: Vec<_> = cx.index.files().iter().collect();
    let per_file = par::each(files, |(path, file)| -> Vec<_> {
        places_in(cx.index, path, file).filter_map(placed).collect()
    });
    per_file.into_iter().flatten().collect()
}

/// The functions one kind of owner contract accepts as places to access its targets from
/// ([`Allowance::names_place`]), and the last names of its targets: the attribute, or the
/// function, method, or class called.
#[derive(Default)]
struct OwnedNames {
    allowances: Vec<Allowance>,
    names: Vec<DottedPattern>,
    /// An allowing key of a contract has a selector table, whose functions the configuration
    /// alone does not tell: every function may be a place.
    overrides: bool,
}

impl OwnedNames {
    /// `None` for a pattern that does not compile.
    fn new<'c>(
        contracts: impl Iterator<Item = (AllowanceKeys<'c>, Vec<&'c str>)>,
        context: &'static str,
        name: impl Fn(&'c str) -> &'c str,
    ) -> Option<Self> {
        let mut out = Self::default();
        for (keys, targets) in contracts {
            out.allowances
                .push(Allowance::new(&keys, Overrides::Off).ok()?);
            out.overrides |= [keys.allowed, keys.forbidden]
                .iter()
                .any(|(entries, _)| has_table(entries));
            for t in targets {
                out.names.push(DottedPattern::new(name(t), context).ok()?);
            }
        }
        Some(out)
    }

    fn places(&self, func: &FuncKey) -> bool {
        self.overrides || self.allowances.iter().any(|a| a.names_place(func))
    }

    /// Whether `name` may be the name of a target: as written, or a private member mangled
    /// with any class (`_Ledger__rows` of `Ledger.__rows`).
    fn names(&self, name: &str) -> bool {
        let mut written = std::iter::once(name).chain(unmangled(name).map(|(_, written)| written));
        written.any(|n| self.names.iter().any(|p| p.matches(n)))
    }
}

/// Whether an entry of `entries` is a selector table.
fn has_table(entries: &[FunctionEntry]) -> bool {
    entries.iter().any(|e| e.pattern().is_none())
}

/// What the contracts of a configuration accept as the places their reports' help can name,
/// by name alone: the functions the owner contracts allow, with the names of their targets, and
/// the exempt writers of the `invalidation` contracts. Built from the configuration, for the
/// language server ([`example_digest`]).
pub struct ExampleOwners {
    writers: OwnedNames,
    readers: OwnedNames,
    callers: OwnedNames,
    allowed_writers: Vec<FunctionMatcher>,
    /// An `invalidation` contract has a selector table in `allowed-writers`: every function may
    /// be an exempt writer ([`OwnedNames::overrides`]).
    exempt_overrides: bool,
    invalidation: bool,
}

impl ExampleOwners {
    /// `None` without an owner or `invalidation` contract, when no rule of [`EXAMPLE_RULES`] is
    /// selected, and for patterns that do not compile (a configuration error every check reports).
    pub fn new(config: &HekiConfig, selection: &RuleSelection) -> Option<Self> {
        if !EXAMPLE_RULES.iter().any(|rule| selection.is_enabled(rule)) {
            return None;
        }
        // A selector table's members are named by its `attributes` glob.
        fn members(targets: &[AttributeEntry]) -> Vec<&str> {
            targets.iter().map(AttributeEntry::member_text).collect()
        }
        let writers = config.write_owners.iter().map(|r| {
            let keys = AllowanceKeys {
                allowed: (&r.allowed_writers, "write-owners.allowed-writers"),
                forbidden: (&r.forbidden_writers, "write-owners.forbidden-writers"),
            };
            (keys, members(&r.targets))
        });
        let readers = config.read_owners.iter().map(|r| {
            let keys = AllowanceKeys {
                allowed: (&r.allowed_readers, "read-owners.allowed-readers"),
                forbidden: (&r.forbidden_readers, "read-owners.forbidden-readers"),
            };
            (keys, members(&r.targets))
        });
        let callers = config.call_owners.iter().map(|r| {
            let keys = AllowanceKeys {
                allowed: (&r.allowed_callers, "call-owners.allowed-callers"),
                forbidden: (&r.forbidden_callers, "call-owners.forbidden-callers"),
            };
            // A selector table's methods are known with the project only: it may name any call.
            let targets = r.targets.iter().map(super::summary_call_target).collect();
            (keys, targets)
        });
        let calls = "call-owners.targets";
        // A selector table gives no example of a place: without the project it names nothing.
        let exempt: Vec<FunctionEntry> = (config.invalidation.iter())
            .flat_map(|r| r.allowed_writers.iter().cloned())
            .collect();
        let out = Self {
            // A text that may name items (whether it does depends on the classes) may be the
            // target of any write.
            writers: OwnedNames::new(writers, "write-owners.targets", |t| {
                match items_target(t, |_| true) {
                    Some(_) => "*",
                    None => last_name(t),
                }
            })?,
            readers: OwnedNames::new(readers, "read-owners.targets", |t| last_name(named_part(t)))?,
            callers: OwnedNames::new(callers, calls, last_name)?,
            allowed_writers: places(&exempt, "invalidation.allowed-writers", Overrides::Off)
                .ok()?,
            exempt_overrides: (config.invalidation.iter()).any(|r| has_table(&r.allowed_writers)),
            invalidation: !config.invalidation.is_empty(),
        };
        let owners = [&out.writers, &out.readers, &out.callers];
        (out.invalidation || owners.iter().any(|o| !o.allowances.is_empty())).then_some(out)
    }

    fn exempt_writer(&self, func: &FuncKey) -> bool {
        self.exempt_overrides || (self.allowed_writers.iter()).any(|p| p.names_code(func))
    }
}

/// The last name of a function, method, or class (`pkg.model.Ledger.post`: `post`).
fn last_of(fqn: &str) -> &str {
    fqn.rsplit('.').next().unwrap_or(fqn)
}

/// What the help of contract reports can name of the public functions of `path`, folded into
/// one number (0 for none): the own writes, reads, and calls of a target's name and the
/// constructions by the functions `owners` accepts, and the `invalidation` target writes of every
/// function with the writes it leaves unannounced. The language server checks the files with
/// reports of [`EXAMPLE_RULES`] again when it changes.
pub fn example_digest(owners: &ExampleOwners, index: &ProjectIndex, path: &Path) -> u64 {
    (index.files().get(path)).map_or(0, |file| {
        digest_of(owners, index, file, &mut NamedTargets::default())
    })
}

/// [`example_digest`] of every file of `index`, from one walk of it.
pub fn example_digests<'a>(
    owners: &ExampleOwners,
    index: &'a ProjectIndex,
) -> FxHashMap<&'a Path, u64> {
    let files: Vec<(&PathBuf, &FileSummary)> = index.files().iter().collect();
    let digests = par::each_with(files, NamedTargets::default, |named, (path, file)| {
        (path.as_path(), digest_of(owners, index, file, named))
    });
    digests.into_iter().collect()
}

/// Whether the targets of each kind of owner contract name an attribute or a callee, by name:
/// the sites of a project access the same names again and again, and a test runs every target
/// pattern of every contract of its kind.
#[derive(Default)]
struct NamedTargets<'a> {
    written: FxHashMap<&'a str, bool>,
    read: FxHashMap<&'a str, bool>,
    called: FxHashMap<&'a str, bool>,
}

fn named<'a>(seen: &mut FxHashMap<&'a str, bool>, owned: &OwnedNames, name: &'a str) -> bool {
    *seen.entry(name).or_insert_with(|| owned.names(name))
}

fn digest_of<'a>(
    owners: &ExampleOwners,
    index: &ProjectIndex,
    file: &'a FileSummary,
    targets: &mut NamedTargets<'a>,
) -> u64 {
    let path = file.path.as_path();
    let public = |key: &FuncKey| index.file_of(key) == Some(path) && public_function(key);
    // A set: another access of one kind changes nothing a report names, and the order of the
    // sites nothing either.
    let mut facts: BTreeSet<u64> = BTreeSet::new();
    for (key, s) in file.functions.iter().filter(|(key, _)| public(key)) {
        // A place test runs the patterns of every contract of its kind: only for a function
        // with a site a target names, and once.
        let exempt = LazyCell::new(|| owners.exempt_writer(key));
        let writes = LazyCell::new(|| owners.writers.places(key));
        let own_writes = s
            .typed_field_write_sites
            .own
            .iter()
            .filter(|w| w.via_chain.is_empty());
        for w in own_writes {
            if *exempt || named(&mut targets.written, &owners.writers, &w.attr) && *writes {
                facts.insert(fingerprint((
                    key,
                    "write",
                    &w.class_qualname,
                    &w.attr,
                    &w.key,
                    &w.construction,
                )));
            }
        }
        let reads = LazyCell::new(|| owners.readers.places(key));
        for r in &s.typed_field_read_sites {
            if named(&mut targets.read, &owners.readers, &r.attr) && *reads {
                facts.insert(fingerprint((
                    key,
                    "read",
                    &r.class_qualname,
                    &r.attr,
                    r.counts_for_contracts(),
                    &r.entries,
                )));
            }
        }
        let flows = file.flows.get(key).filter(|_| owners.invalidation);
        let writes: Vec<_> = flows
            .into_iter()
            .flatten()
            .flat_map(|f| &f.writes)
            .collect();
        for w in &writes {
            facts.insert(fingerprint((
                key,
                "flow",
                w.contracts,
                &w.class_qualname,
                &w.attr,
            )));
        }
        // A write it leaves unannounced, its own or a helper's, keeps a function from announcing
        // its target.
        for u in s.unmet_invalidation.iter().filter(|_| !writes.is_empty()) {
            facts.insert(fingerprint((
                key,
                "unmet",
                u.contract,
                &u.class_qualname,
                &u.attr,
            )));
        }
    }
    let mut calls: FxHashMap<&FuncKey, bool> = FxHashMap::default();
    let declared = file.reference_sites.iter().filter(|s| s.is_declared_call());
    let callers = (file.call_sites.iter().chain(declared))
        .filter(|c| file.functions.contains_key(&c.caller) && public(&c.caller));
    for site in callers {
        let callees = site.project_callees().iter().map(|bc| &bc.callee);
        let callees: Vec<&FuncKey> = callees.chain(site.declared()).collect();
        let mut names = callees.iter().map(|k| last_of(&k.qualname));
        // A subclass of a target class is constructed under a name of its own.
        if (site.constructs.is_some()
            || names.any(|n| named(&mut targets.called, &owners.callers, n)))
            && *(calls.entry(&site.caller)).or_insert_with(|| owners.callers.places(&site.caller))
        {
            let call = site.role == SiteRole::Call;
            facts.insert(fingerprint((
                &site.caller,
                "call",
                call,
                &site.constructs,
                &callees,
            )));
        }
    }
    if facts.is_empty() {
        0
    } else {
        fingerprint(&facts)
    }
}

fn fingerprint(value: impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}
