//! The entries of the contracts' allowing keys that allowed an access in a run
//! (`unused-allowances`). The rules mark an entry where its contract stops at it for an access
//! it would report with no allowances (`mut_rules::Allowance`, the import, invalidation, and
//! effect-boundary rules), and `heki check` reports the entries left unmarked whose use the
//! analyzed files decide ([`UnusedAllowance::decided_by`]): every entry after a run over the
//! whole project, and after a run over some paths the entries naming code only in modules the
//! paths hold. An entry that names code no access goes through allows nothing, whatever else it
//! names.

use crate::NamePart;
use crate::selection::RuleSelection;
use heki_env::{EntryPlace, FunctionEntry, FunctionTable, HekiConfig, UnusedAllowances};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// A contract kind whose allowances a run judges: its section, the rule that judges its
/// accesses, and its allowing keys (an owner contract's: the functions allowed, the exempt
/// methods, the protocols accesses through which are allowed, and the decorators that exempt
/// the functions they mark).
struct Kind {
    kind: &'static str,
    rule: &'static str,
    keys: &'static [&'static str],
}

const KINDS: [Kind; 6] = [
    Kind {
        kind: "write-owners",
        rule: "MUT201",
        keys: &[
            "allowed-writers",
            "exempt-methods",
            "allowed-protocols",
            "exempt-decorators",
        ],
    },
    Kind {
        kind: "read-owners",
        rule: "MUT203",
        keys: &[
            "allowed-readers",
            "exempt-methods",
            "allowed-protocols",
            "exempt-decorators",
        ],
    },
    Kind {
        kind: "call-owners",
        rule: "MUT204",
        keys: &[
            "allowed-callers",
            "exempt-methods",
            "allowed-protocols",
            "exempt-decorators",
        ],
    },
    Kind {
        kind: "import-boundaries",
        rule: "IMP201",
        keys: &[
            "allowed-imports",
            "exempt-importers",
            "ignored-imports",
            "exempt-decorators",
        ],
    },
    Kind {
        kind: "invalidation",
        rule: "MUT208",
        keys: &["exempt-writers", "exempt-decorators"],
    },
    Kind {
        kind: "effect-boundaries",
        rule: "EFF201",
        keys: &[
            "allowed-callees",
            "allow-writes",
            "allow-reads",
            "exempt-decorators",
        ],
    },
];

/// One contract as the judgment of its allowances reads it.
struct Contract<'c> {
    kind: &'static Kind,
    index: usize,
    name: &'c str,
    judged: Option<UnusedAllowances>,
    /// `include-overrides`: an entry naming a method names its overrides in the subclasses too.
    overrides: bool,
    /// The entries of each of the kind's keys, in the order of [`Kind::keys`] (an
    /// `exempt-decorators` entry by its decorator's name), each with the selector table of
    /// functions it is.
    lists: Vec<Vec<Listed<'c>>>,
}

/// An allowing entry as written, and the selector table of functions it is.
type Listed<'c> = (&'c str, Option<&'c FunctionTable>);

fn texts(entries: &[String]) -> Vec<Listed<'_>> {
    entries.iter().map(|t| (t.as_str(), None)).collect()
}

fn functions(entries: &[FunctionEntry]) -> Vec<Listed<'_>> {
    (entries.iter())
        .map(|e| match e {
            FunctionEntry::Pattern(text) => (text.as_str(), None),
            FunctionEntry::Table(table) => (e.text(), Some(table)),
        })
        .collect()
}

fn classes(entries: &[heki_env::ClassEntry]) -> Vec<Listed<'_>> {
    (entries.iter()).map(|e| (e.text(), None)).collect()
}

/// The `exempt-decorators` entries by their decorators' names.
fn names(entries: &[heki_env::ExemptDecorator]) -> Vec<Listed<'_>> {
    entries.iter().map(|e| (e.name.as_str(), None)).collect()
}

fn contracts(config: &HekiConfig) -> Vec<Contract<'_>> {
    let [write, read, call, import, invalidation, effect] = &KINDS;
    let mut out = Vec::new();
    let mut add = |kind, index, name, judged, overrides: Option<bool>, lists| {
        out.push(Contract {
            kind,
            index,
            name,
            judged,
            overrides: overrides.unwrap_or(heki_env::flags::INCLUDE_OVERRIDES),
            lists,
        });
    };
    for (i, r) in config.write_owners.iter().enumerate() {
        let lists = vec![
            functions(&r.allowed_writers),
            functions(&r.exempt_methods),
            classes(&r.allowed_protocols),
            names(&r.exempt_decorators),
        ];
        add(
            write,
            i,
            &r.name,
            r.unused_allowances,
            r.include_overrides,
            lists,
        );
    }
    for (i, r) in config.read_owners.iter().enumerate() {
        let lists = vec![
            functions(&r.allowed_readers),
            functions(&r.exempt_methods),
            classes(&r.allowed_protocols),
            names(&r.exempt_decorators),
        ];
        add(
            read,
            i,
            &r.name,
            r.unused_allowances,
            r.include_overrides,
            lists,
        );
    }
    for (i, r) in config.call_owners.iter().enumerate() {
        let lists = vec![
            functions(&r.allowed_callers),
            functions(&r.exempt_methods),
            classes(&r.allowed_protocols),
            names(&r.exempt_decorators),
        ];
        add(
            call,
            i,
            &r.name,
            r.unused_allowances,
            r.include_overrides,
            lists,
        );
    }
    for (i, r) in config.import_boundaries.iter().enumerate() {
        let lists = vec![
            texts(&r.allowed_imports),
            texts(&r.exempt_importers),
            texts(&r.ignored_imports),
            names(&r.exempt_decorators),
        ];
        add(import, i, &r.name, r.unused_allowances, None, lists);
    }
    for (i, r) in config.invalidation.iter().enumerate() {
        add(
            invalidation,
            i,
            &r.name,
            r.unused_allowances,
            r.include_overrides,
            vec![functions(&r.exempt_writers), names(&r.exempt_decorators)],
        );
    }
    for (i, r) in config.effect_boundaries.iter().enumerate() {
        let lists = vec![
            texts(&r.allowed_callees),
            texts(&r.allow_writes),
            texts(&r.allow_reads),
            names(&r.exempt_decorators),
        ];
        add(
            effect,
            i,
            &r.name,
            r.unused_allowances,
            r.include_overrides,
            lists,
        );
    }
    out
}

/// The allowing keys of functions whose entries name the function an access they allow is judged
/// in, or an allowed caller of the function it is judged in (`allowed-*`, the `exempt-methods`
/// patterns, `exempt-writers`): the access lies in what the entry names or in a function it calls.
const PLACE_KEYS: [&str; 5] = [
    "allowed-writers",
    "allowed-readers",
    "allowed-callers",
    "exempt-methods",
    "exempt-writers",
];

/// The module pattern every module that can hold an access `entry` of `key` allows matches,
/// when the entry says so ([`UnusedAllowance::modules`]). A function entry with a module part
/// (`pkg.setup:load`) names functions of the modules that part matches, unless it names a method
/// whose overrides it names too (`include-overrides`: the subclasses may lie anywhere). An
/// `exempt-importers` entry is a pattern of the modules it exempts. A function entry without a
/// module part names dotted suffixes of names in any module, and the entries of the other keys
/// allow accesses wherever their protocol, decorator, import, or effect is reached.
///
/// A selector table of functions with `modules` selects functions of those modules only,
/// whatever its other keys say (they all must hold), and names no overrides. Without
/// `modules` it selects in any module: a subclass, or a name matching `names`, may lie in a
/// module the run left out.
fn modules_named(key: &str, (entry, table): Listed<'_>, overrides: bool) -> Option<Vec<String>> {
    if key == "exempt-importers" {
        return Some(vec![entry.to_owned()]);
    }
    if !PLACE_KEYS.contains(&key) {
        return None;
    }
    if let Some(table) = table {
        return (!table.modules.is_empty()).then(|| table.modules.clone());
    }
    let (module, qualname) = entry.split_once(':')?;
    (!(overrides && qualname.contains('.'))).then(|| vec![module.to_owned()])
}

/// The marks of the entries of one allowing key of one contract, by position; none when the
/// contract does not judge its allowances.
#[derive(Debug, Clone, Default)]
pub(crate) struct EntryMarks(Option<Arc<[AtomicBool]>>);

/// Marks are where checks record uses, so they compare by identity: two lists of the same flags
/// are still two places.
impl PartialEq for EntryMarks {
    fn eq(&self, other: &Self) -> bool {
        let place = |marks: &Option<Arc<[AtomicBool]>>| {
            marks.as_ref().map(|a| Arc::as_ptr(a).cast::<AtomicBool>())
        };
        place(&self.0) == place(&other.0)
    }
}

impl EntryMarks {
    pub(crate) fn set(&self, position: usize) {
        if let Some(mark) = self.0.as_ref().and_then(|m| m.get(position)) {
            mark.store(true, Ordering::Relaxed);
        }
    }

    /// Mark every entry: the run cannot tell which of them allowed an access.
    pub(crate) fn set_all(&self) {
        for mark in self.0.iter().flat_map(|m| m.iter()) {
            mark.store(true, Ordering::Relaxed);
        }
    }

    pub(crate) fn is_on(&self) -> bool {
        self.0.is_some()
    }
}

/// The marks of the allowing keys of an owner contract's allowance.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct OwnerMarks {
    pub allowed: EntryMarks,
    pub exempt: EntryMarks,
    pub protocols: EntryMarks,
    pub decorators: EntryMarks,
}

impl OwnerMarks {
    pub(crate) fn is_on(&self) -> bool {
        self.allowed.is_on()
            || self.exempt.is_on()
            || self.protocols.is_on()
            || self.decorators.is_on()
    }
}

/// The marks of one allowing key of a contract that judges its allowances.
#[derive(Debug)]
struct KeyMarks {
    kind: &'static str,
    contract: usize,
    key: &'static str,
    marks: Arc<[AtomicBool]>,
}

/// Which entries of the contracts that judge their allowances (`unused-allowances`) allowed an
/// access in a run: filled by the rules, read once they are done.
#[derive(Debug, Default)]
pub struct AllowanceUses {
    keys: Vec<KeyMarks>,
}

impl AllowanceUses {
    /// The marks of the contracts of `config` that judge their allowances and whose rule
    /// `selection` runs (a rule that does not run allows nothing); `None` when there are none.
    pub fn of(config: &HekiConfig, selection: &RuleSelection) -> Option<Self> {
        let mut keys = Vec::new();
        let judged = contracts(config).into_iter().filter(|c| {
            c.judged.unwrap_or_default() != UnusedAllowances::Ignore
                && selection.is_enabled(c.kind.rule)
        });
        for c in judged {
            for (&key, entries) in c.kind.keys.iter().zip(c.lists) {
                if !entries.is_empty() {
                    keys.push(KeyMarks {
                        kind: c.kind.kind,
                        contract: c.index,
                        key,
                        marks: entries.iter().map(|_| AtomicBool::new(false)).collect(),
                    });
                }
            }
        }
        (!keys.is_empty()).then_some(Self { keys })
    }

    /// The marks of `key` of the contract at `contract` of `kind`.
    fn key(&self, kind: &str, contract: usize, key: &str) -> EntryMarks {
        let found =
            (self.keys.iter()).find(|k| k.kind == kind && k.contract == contract && k.key == key);
        EntryMarks(found.map(|k| Arc::clone(&k.marks)))
    }

    /// The marks of `key` of the contract at `contract` of `kind` (`import-boundaries`,
    /// `exempt-importers`); none without `uses`.
    pub(crate) fn marks(uses: Option<&Self>, kind: &str, contract: usize, key: &str) -> EntryMarks {
        uses.map(|u| u.key(kind, contract, key)).unwrap_or_default()
    }

    /// The marks of the allowing keys of the owner contract at `contract` of `kind`
    /// (`write-owners`); none without `uses`.
    pub(crate) fn owner(uses: Option<&Self>, kind: &str, contract: usize) -> OwnerMarks {
        let keys = KINDS
            .iter()
            .find(|k| k.kind == kind)
            .map_or(&[][..], |k| k.keys);
        let marks = |i: usize| {
            keys.get(i).map_or_else(EntryMarks::default, |key| {
                Self::marks(uses, kind, contract, key)
            })
        };
        OwnerMarks {
            allowed: marks(0),
            exempt: marks(1),
            protocols: marks(2),
            decorators: marks(3),
        }
    }

    /// The entries no access used, by contract kind, contract, key, and position.
    pub fn unused(&self, config: &HekiConfig) -> Vec<UnusedAllowance> {
        let sources = &config.sources;
        let mut out = Vec::new();
        for c in contracts(config) {
            let kind = c.kind.kind;
            for (&key, entries) in c.kind.keys.iter().zip(c.lists) {
                // A contract that does not judge its allowances, or an empty key, has no marks.
                let EntryMarks(Some(marks)) = self.key(kind, c.index, key) else {
                    continue;
                };
                let unmarked =
                    (marks.iter().enumerate()).filter(|(_, m)| !m.load(Ordering::Relaxed));
                for (position, _) in unmarked {
                    let defined = sources.entry_at(kind, c.index, key, position);
                    out.push(UnusedAllowance {
                        kind: kind.to_owned(),
                        key: key.to_owned(),
                        entry: defined.map_or_else(
                            || entries[position].0.to_owned(),
                            |(text, _)| text.to_owned(),
                        ),
                        contract: match heki_env::contract_label(kind, c.index, c.name) {
                            label if c.name.is_empty() => label,
                            label => format!("{kind} {label}"),
                        },
                        modules: modules_named(key, entries[position], c.overrides),
                        error: c.judged == Some(UnusedAllowances::Error),
                        entry_at: defined.map(|(_, at)| at.place.clone()),
                        contract_at: (sources.contract(kind, c.index)).map(|t| t.place.clone()),
                    });
                }
            }
        }
        out
    }
}

/// An entry of a contract's allowing key that allowed no access in the run.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct UnusedAllowance {
    /// The contract's kind (`write-owners`).
    pub kind: String,
    /// The key holding the entry (`allowed-writers`).
    pub key: String,
    /// The entry as written out of its group.
    pub entry: String,
    /// How the message names the contract: `write-owners `name``, or by its position.
    pub contract: String,
    /// The module patterns every module that can hold an access the entry allows matches one
    /// of; `None` when such an access can lie in any module.
    pub modules: Option<Vec<String>>,
    /// `unused-allowances = "error"`: the entry fails the run.
    pub error: bool,
    /// Where the entry is defined: its table, or the group it comes from.
    pub entry_at: Option<EntryPlace>,
    /// Where the contract is defined.
    pub contract_at: Option<EntryPlace>,
}

impl UnusedAllowance {
    /// Whether a run whose paths leave out the project modules `left_out`, and whose analyzed
    /// files load none of them, decides the entry: no module left out can hold an access the
    /// entry allows. A run that leaves out nothing decides every entry.
    pub fn decided_by(&self, left_out: &[String]) -> bool {
        left_out.is_empty()
            || self.modules.as_deref().is_some_and(|modules| {
                modules.iter().all(|m| {
                    NamePart::new(m, m, "unused-allowances")
                        .is_ok_and(|part| !left_out.iter().any(|module| part.is_match(module)))
                })
            })
    }

    /// The entry in one line, as `heki check` reports it.
    pub fn message(&self) -> String {
        let mut places = Vec::new();
        if let Some(at) = &self.entry_at {
            places.push(format!("from {at}"));
        }
        if let Some(at) = &self.contract_at {
            places.push(format!("contract at {}:{}", at.file, at.line));
        }
        let places = match places.as_slice() {
            [] => String::new(),
            parts => format!(" ({})", parts.join("; ")),
        };
        format!(
            "`{}` entry `{}` of {}{places} allowed no access in the analyzed files",
            self.key, self.entry, self.contract
        )
    }
}
