//! The entries of the owner contracts' allowing keys that allowed an access in a run
//! (`unused-allowances`). The rules mark an entry where its contract's allowance allows an
//! access by it (`mut_rules::Allowance`), and `heki check` reports the entries left unmarked
//! after a run over the whole project. An entry that names code no access goes through allows
//! nothing, whatever else it names.

use crate::selection::RuleSelection;
use heki_env::{EntryPlace, HekiConfig, UnusedAllowances};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// The allowing keys of an owner contract: the functions allowed, the exempt methods, and the
/// protocols accesses through which are allowed.
struct OwnerKeys {
    allowed: &'static str,
    exempt: &'static str,
    protocols: &'static str,
}

/// Each owner contract kind, the rule that judges its accesses, and its allowing keys.
const OWNER_KINDS: [(&str, &str, OwnerKeys); 3] = [
    (
        "write-owners",
        "MUT201",
        OwnerKeys {
            allowed: "allowed-writers",
            exempt: "exempt-methods",
            protocols: "allowed-protocols",
        },
    ),
    (
        "read-owners",
        "MUT203",
        OwnerKeys {
            allowed: "allowed-readers",
            exempt: "exempt-methods",
            protocols: "allowed-protocols",
        },
    ),
    (
        "call-owners",
        "MUT204",
        OwnerKeys {
            allowed: "allowed-callers",
            exempt: "exempt-methods",
            protocols: "allowed-protocols",
        },
    ),
];

/// One owner contract as the judgment of its allowances reads it.
struct OwnerContract<'c> {
    kind: &'static str,
    rule: &'static str,
    index: usize,
    name: &'c str,
    judged: Option<UnusedAllowances>,
    lists: [(&'static str, &'c [String]); 3],
}

fn owner_contracts(config: &HekiConfig) -> Vec<OwnerContract<'_>> {
    let mut out = Vec::new();
    let [write, read, call] = &OWNER_KINDS;
    for (index, r) in config.write_owners.iter().enumerate() {
        let lists = [
            (write.2.allowed, r.allowed_writers.as_slice()),
            (write.2.exempt, r.exempt_methods.as_slice()),
            (write.2.protocols, r.allowed_protocols.as_slice()),
        ];
        out.push(OwnerContract {
            kind: write.0,
            rule: write.1,
            index,
            name: &r.name,
            judged: r.unused_allowances,
            lists,
        });
    }
    for (index, r) in config.read_owners.iter().enumerate() {
        let lists = [
            (read.2.allowed, r.allowed_readers.as_slice()),
            (read.2.exempt, r.exempt_methods.as_slice()),
            (read.2.protocols, r.allowed_protocols.as_slice()),
        ];
        out.push(OwnerContract {
            kind: read.0,
            rule: read.1,
            index,
            name: &r.name,
            judged: r.unused_allowances,
            lists,
        });
    }
    for (index, r) in config.call_owners.iter().enumerate() {
        let lists = [
            (call.2.allowed, r.allowed_callers.as_slice()),
            (call.2.exempt, r.exempt_methods.as_slice()),
            (call.2.protocols, r.allowed_protocols.as_slice()),
        ];
        out.push(OwnerContract {
            kind: call.0,
            rule: call.1,
            index,
            name: &r.name,
            judged: r.unused_allowances,
            lists,
        });
    }
    out
}

/// The marks of the entries of one allowing key of one contract, by position; none when the
/// contract does not judge its allowances.
#[derive(Debug, Clone, Default)]
pub(crate) struct EntryMarks(Option<Arc<[AtomicBool]>>);

impl EntryMarks {
    pub(crate) fn set(&self, position: usize) {
        if let Some(mark) = self.0.as_ref().and_then(|m| m.get(position)) {
            mark.store(true, Ordering::Relaxed);
        }
    }

    pub(crate) fn is_on(&self) -> bool {
        self.0.is_some()
    }
}

/// The marks of the allowing keys of an owner contract's allowance.
#[derive(Debug, Clone, Default)]
pub(crate) struct OwnerMarks {
    pub allowed: EntryMarks,
    pub exempt: EntryMarks,
    pub protocols: EntryMarks,
}

impl OwnerMarks {
    pub(crate) fn is_on(&self) -> bool {
        self.allowed.is_on() || self.exempt.is_on() || self.protocols.is_on()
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
        let judged = owner_contracts(config).into_iter().filter(|c| {
            c.judged.unwrap_or_default() != UnusedAllowances::Ignore && selection.is_enabled(c.rule)
        });
        for c in judged {
            for (key, entries) in c.lists {
                if !entries.is_empty() {
                    keys.push(KeyMarks {
                        kind: c.kind,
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

    /// The marks of the allowing keys of the owner contract at `contract` of `kind`
    /// (`write-owners`); none without `uses`.
    pub(crate) fn owner(uses: Option<&Self>, kind: &str, contract: usize) -> OwnerMarks {
        let keys = OWNER_KINDS
            .iter()
            .find(|(k, _, _)| *k == kind)
            .map(|(_, _, keys)| keys);
        match (uses, keys) {
            (Some(u), Some(keys)) => OwnerMarks {
                allowed: u.key(kind, contract, keys.allowed),
                exempt: u.key(kind, contract, keys.exempt),
                protocols: u.key(kind, contract, keys.protocols),
            },
            _ => OwnerMarks::default(),
        }
    }

    /// The entries no access used, by contract kind, contract, key, and position.
    pub fn unused(&self, config: &HekiConfig) -> Vec<UnusedAllowance> {
        let sources = &config.sources;
        let mut out = Vec::new();
        for c in owner_contracts(config) {
            for (key, entries) in c.lists {
                // A contract that does not judge its allowances, or an empty key, has no marks.
                let EntryMarks(Some(marks)) = self.key(c.kind, c.index, key) else {
                    continue;
                };
                let unmarked =
                    (marks.iter().enumerate()).filter(|(_, m)| !m.load(Ordering::Relaxed));
                for (position, _) in unmarked {
                    let defined = sources.entry_at(c.kind, c.index, key, position);
                    out.push(UnusedAllowance {
                        kind: c.kind,
                        key,
                        entry: defined
                            .map_or_else(|| entries[position].clone(), |(text, _)| text.to_owned()),
                        contract: match heki_env::contract_label(c.kind, c.index, c.name) {
                            label if c.name.is_empty() => label,
                            label => format!("{} {label}", c.kind),
                        },
                        error: c.judged == Some(UnusedAllowances::Error),
                        entry_at: defined.map(|(_, at)| at.place.clone()),
                        contract_at: (sources.contract(c.kind, c.index)).map(|t| t.place.clone()),
                    });
                }
            }
        }
        out
    }
}

/// An entry of a contract's allowing key that allowed no access in the run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnusedAllowance {
    /// The contract's kind (`write-owners`).
    pub kind: &'static str,
    /// The key holding the entry (`allowed-writers`).
    pub key: &'static str,
    /// The entry as written out of its group.
    pub entry: String,
    /// How the message names the contract: `write-owners `name``, or by its position.
    pub contract: String,
    /// `unused-allowances = "error"`: the entry fails the run.
    pub error: bool,
    /// Where the entry is defined: its table, or the group it comes from.
    pub entry_at: Option<EntryPlace>,
    /// Where the contract is defined.
    pub contract_at: Option<EntryPlace>,
}

impl UnusedAllowance {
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
