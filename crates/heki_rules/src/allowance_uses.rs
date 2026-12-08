//! The entries of the contracts' allowing keys that allowed an access in a run
//! (`unused-allowances`). The rules mark an entry where its contract stops at it for an access
//! it would report with no allowances (`mut_rules::Allowance`, the import, invalidation, and
//! effect-boundary rules), and `heki check` reports the entries left unmarked after a run over
//! the whole project. An entry that names code no access goes through allows nothing, whatever
//! else it names.

use crate::selection::RuleSelection;
use heki_env::{EntryPlace, FunctionEntry, HekiConfig, IgnoredImport, UnusedAllowances};
use rustc_hash::FxHashMap;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// Whose judgment a mark belongs to: a check of one file, or the judgments over the whole index
/// that every check shares ([`crate::ProjectShared`]).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Judgment {
    Shared,
    File(PathBuf),
}

thread_local! {
    /// What the code running on this thread judges ([`Judging`]), if anything.
    static JUDGING: RefCell<Option<Judgment>> = const { RefCell::new(None) };
}

/// While it lives, the marks made on its thread belong to one judgment, or to none. It gives
/// the thread back to the judgment it was in when dropped.
pub(crate) struct Judging(Option<Judgment>);

impl Judging {
    fn of(judged: Option<Judgment>) -> Self {
        Self(JUDGING.with_borrow_mut(|now| std::mem::replace(now, judged)))
    }

    /// The judgments over the whole index.
    pub(crate) fn shared() -> Self {
        Self::of(Some(Judgment::Shared))
    }

    /// The check of the file at `path`.
    pub(crate) fn file(path: &Path) -> Self {
        Self::of(Some(Judgment::File(path.to_path_buf())))
    }

    /// No judgment: code that judges several files sets each one's.
    pub(crate) fn none() -> Self {
        Self::of(None)
    }
}

/// The judgment of the code that made it, to run tasks in on other threads.
struct Carried(Option<Judgment>);

impl Carried {
    fn here() -> Self {
        Self(JUDGING.with_borrow(Option::clone))
    }

    fn in_judgment<T>(&self, work: impl FnOnce() -> T) -> T {
        let _judging = Judging::of(self.0.clone());
        work()
    }
}

impl Drop for Judging {
    fn drop(&mut self) {
        let before = self.0.take();
        JUDGING.with_borrow_mut(|now| *now = before);
    }
}

/// The parallel work of the rules. A thread waiting for its own tasks runs other tasks
/// meanwhile, and a task runs on any thread, so the judgment a thread is in may be another
/// file's or none. Each task these start runs in the judgment of the code that started it, so
/// its marks are that judgment's. The rules start parallel work through these only (a test reads
/// their sources for any other).
pub(crate) mod par {
    use super::Carried;
    use rayon::prelude::*;

    /// `work` of each of `items`, in their order.
    pub(crate) fn each<I, T>(items: I, work: impl Fn(I::Item) -> T + Sync + Send) -> Vec<T>
    where
        I: IntoParallelIterator,
        T: Send,
    {
        let carried = Carried::here();
        (items.into_par_iter())
            .map(|item| carried.in_judgment(|| work(item)))
            .collect()
    }

    /// [`each`] with a state `init` makes for each run of tasks on one thread.
    pub(crate) fn each_with<I, S, T>(
        items: I,
        init: impl Fn() -> S + Sync + Send,
        work: impl Fn(&mut S, I::Item) -> T + Sync + Send,
    ) -> Vec<T>
    where
        I: IntoParallelIterator,
        T: Send,
    {
        let carried = Carried::here();
        (items.into_par_iter())
            .map_init(
                || carried.in_judgment(&init),
                |state, item| carried.in_judgment(|| work(state, item)),
            )
            .collect()
    }

    /// `a` and `b`, maybe at once.
    pub(crate) fn pair<A, B>(a: impl FnOnce() -> A + Send, b: impl FnOnce() -> B + Send) -> (A, B)
    where
        A: Send,
        B: Send,
    {
        let carried = Carried::here();
        rayon::join(|| carried.in_judgment(a), || carried.in_judgment(b))
    }
}

/// `work` of each unit, run in the judgment of the unit's file (in parallel unless `in_order`),
/// in the order of `units`.
pub(crate) fn per_unit<'u, T: Send>(
    units: &'u [crate::ModuleUnit<'u>],
    in_order: bool,
    work: impl Fn(&'u crate::ModuleUnit<'u>) -> T + Sync + Send,
) -> Vec<T> {
    let judged = |u: &'u crate::ModuleUnit<'u>| {
        let _judging = Judging::file(&u.input.path);
        work(u)
    };
    if in_order {
        units.iter().map(judged).collect()
    } else {
        par::each(units, judged)
    }
}

/// The slots each judgment marked, while a run attributes its marks
/// ([`AllowanceUses::attributed`]). A mark made in no judgment is noted under none: it belongs
/// to no file, and fails a debug build at once.
#[derive(Debug, Default)]
struct Attribution(Mutex<FxHashMap<Option<Judgment>, BTreeSet<u32>>>);

impl Attribution {
    fn mark(&self, slot: u32) {
        let judged = JUDGING.with_borrow(Option::clone);
        debug_assert!(
            judged.is_some(),
            "an allowance entry was marked outside the check of a file and the judgments every check shares"
        );
        let mut by = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        by.entry(judged).or_default().insert(slot);
    }
}

/// The slots of the marks each judgment of a run made: the slots number every entry of every
/// key that a run judges, in the order [`AllowanceUses::of`] lists them.
#[derive(Debug, Default, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MarkedBy {
    /// By the judgments over the whole index.
    pub shared: Vec<u32>,
    /// By the check of each file.
    pub files: BTreeMap<PathBuf, Vec<u32>>,
}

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
    /// The entries of each of the kind's keys, in the order of [`Kind::keys`] (an
    /// `exempt-decorators` entry by its decorator's name).
    lists: Vec<Vec<&'c str>>,
}

fn texts(entries: &[String]) -> Vec<&str> {
    entries.iter().map(String::as_str).collect()
}

fn functions(entries: &[FunctionEntry]) -> Vec<&str> {
    entries.iter().map(FunctionEntry::text).collect()
}

fn classes(entries: &[heki_env::ClassEntry]) -> Vec<&str> {
    entries.iter().map(heki_env::ClassEntry::text).collect()
}

/// The `exempt-decorators` entries by their decorators' names.
fn names(entries: &[heki_env::ExemptDecorator]) -> Vec<&str> {
    entries.iter().map(|e| e.name.as_str()).collect()
}

fn contracts(config: &HekiConfig) -> Vec<Contract<'_>> {
    let [write, read, call, import, invalidation, effect] = &KINDS;
    let mut out = Vec::new();
    let mut add = |kind, index, name, judged, lists| {
        out.push(Contract {
            kind,
            index,
            name,
            judged,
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
        add(write, i, &r.name, r.unused_allowances, lists);
    }
    for (i, r) in config.read_owners.iter().enumerate() {
        let lists = vec![
            functions(&r.allowed_readers),
            functions(&r.exempt_methods),
            classes(&r.allowed_protocols),
            names(&r.exempt_decorators),
        ];
        add(read, i, &r.name, r.unused_allowances, lists);
    }
    for (i, r) in config.call_owners.iter().enumerate() {
        let lists = vec![
            functions(&r.allowed_callers),
            functions(&r.exempt_methods),
            classes(&r.allowed_protocols),
            names(&r.exempt_decorators),
        ];
        add(call, i, &r.name, r.unused_allowances, lists);
    }
    for (i, r) in config.import_boundaries.iter().enumerate() {
        let lists = vec![
            texts(&r.allowed_imports),
            texts(&r.exempt_importers),
            r.ignored_imports.iter().map(IgnoredImport::text).collect(),
            names(&r.exempt_decorators),
        ];
        add(import, i, &r.name, r.unused_allowances, lists);
    }
    for (i, r) in config.invalidation.iter().enumerate() {
        add(
            invalidation,
            i,
            &r.name,
            r.unused_allowances,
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
        add(effect, i, &r.name, r.unused_allowances, lists);
    }
    out
}

/// The marks of the entries of one allowing key of one contract, by position; none when the
/// contract does not judge its allowances.
#[derive(Debug, Clone, Default)]
pub(crate) struct EntryMarks(Option<KeyRef>);

/// The marks of one key, with the slot of its first entry and, in a run that attributes them,
/// where each mark's judgment is noted.
#[derive(Debug, Clone)]
struct KeyRef {
    marks: Arc<[AtomicBool]>,
    first: u32,
    attribution: Option<Arc<Attribution>>,
}

/// Marks are where checks record uses, so they compare by identity: two lists of the same flags
/// are still two places.
impl PartialEq for EntryMarks {
    fn eq(&self, other: &Self) -> bool {
        let place = |marks: &Option<KeyRef>| {
            (marks.as_ref()).map(|k| Arc::as_ptr(&k.marks).cast::<AtomicBool>())
        };
        place(&self.0) == place(&other.0)
    }
}

impl EntryMarks {
    pub(crate) fn set(&self, position: usize) {
        self.mark(position);
    }

    /// Set the mark at `position` and note it in the judgment it is made in. None when the
    /// marks are off or `position` is past them.
    fn mark(&self, position: usize) -> Option<()> {
        let key = self.0.as_ref()?;
        key.marks.get(position)?.store(true, Ordering::Relaxed);
        if let Some(attribution) = &key.attribution {
            attribution.mark(key.first + position as u32);
        }
        Some(())
    }

    /// Mark every entry: the run cannot tell which of them allowed an access.
    pub(crate) fn set_all(&self) {
        let len = self.0.as_ref().map_or(0, |key| key.marks.len());
        (0..len).for_each(|position| self.set(position));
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
    /// The slot of its first entry.
    first: u32,
}

/// Which entries of the contracts that judge their allowances (`unused-allowances`) allowed an
/// access in a run: filled by the rules, read once they are done.
#[derive(Debug, Default)]
pub struct AllowanceUses {
    keys: Vec<KeyMarks>,
    attribution: Option<Arc<Attribution>>,
}

impl AllowanceUses {
    /// The marks of the contracts of `config` that judge their allowances and whose rule
    /// `selection` runs (a rule that does not run allows nothing); `None` when there are none.
    pub fn of(config: &HekiConfig, selection: &RuleSelection) -> Option<Self> {
        let mut keys: Vec<KeyMarks> = Vec::new();
        let judged = contracts(config).into_iter().filter(|c| {
            c.judged.unwrap_or_default() != UnusedAllowances::Ignore
                && selection.is_enabled(c.kind.rule)
        });
        for c in judged {
            for (&key, entries) in c.kind.keys.iter().zip(c.lists) {
                if !entries.is_empty() {
                    let first = keys.last().map_or(0, |k| k.first + k.marks.len() as u32);
                    keys.push(KeyMarks {
                        kind: c.kind.kind,
                        contract: c.index,
                        key,
                        marks: entries.iter().map(|_| AtomicBool::new(false)).collect(),
                        first,
                    });
                }
            }
        }
        (!keys.is_empty()).then_some(Self {
            keys,
            attribution: None,
        })
    }

    /// These marks, noting for each mark the judgment that made it ([`Self::marked_by`]).
    #[must_use]
    pub fn attributed(self) -> Self {
        Self {
            attribution: Some(Arc::default()),
            ..self
        }
    }

    /// The slots marked so far.
    pub fn marked(&self) -> Vec<u32> {
        let slots = self.keys.iter().flat_map(|k| {
            let marked = k.marks.iter().enumerate();
            marked.filter_map(|(i, m)| m.load(Ordering::Relaxed).then_some(k.first + i as u32))
        });
        slots.collect()
    }

    /// The slots each judgment marked, when the marks are [`Self::attributed`] and each was
    /// made in a judgment.
    pub fn marked_by(&self) -> Option<MarkedBy> {
        let attribution = self.attribution.as_ref()?;
        let by = attribution
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut out = MarkedBy::default();
        let judged: Option<Vec<_>> = (by.iter())
            .map(|(j, slots)| Some((j.as_ref()?, slots)))
            .collect();
        for (judged, slots) in judged? {
            let slots = slots.iter().copied().collect();
            match judged {
                Judgment::Shared => out.shared = slots,
                Judgment::File(path) => {
                    out.files.insert(path.clone(), slots);
                }
            }
        }
        Some(out)
    }

    /// Forget the slots `judged` marked ([`Self::marked_by`]), when the marks are attributed:
    /// the judgment is made again, and only its new marks are its own.
    pub fn forget(&self, judged: &Judgment) {
        if let Some(attribution) = &self.attribution {
            let mut by = (attribution.0.lock()).unwrap_or_else(std::sync::PoisonError::into_inner);
            by.remove(&Some(judged.clone()));
        }
    }

    /// The marks of `key` of the contract at `contract` of `kind`.
    fn key(&self, kind: &str, contract: usize, key: &str) -> EntryMarks {
        let found =
            (self.keys.iter()).find(|k| k.kind == kind && k.contract == contract && k.key == key);
        EntryMarks(found.map(|k| KeyRef {
            marks: Arc::clone(&k.marks),
            first: k.first,
            attribution: self.attribution.clone(),
        }))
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
        let marked = self.marked().into_iter().collect();
        self.unused_of(config, &marked)
    }

    /// [`Self::unused`] when the slots `marked` are the marks of the run ([`Self::marked_by`] of
    /// its judgments).
    pub fn unused_of(
        &self,
        config: &HekiConfig,
        marked: &rustc_hash::FxHashSet<u32>,
    ) -> Vec<UnusedAllowance> {
        let sources = &config.sources;
        let mut out = Vec::new();
        for c in contracts(config) {
            let kind = c.kind.kind;
            for (&key, entries) in c.kind.keys.iter().zip(c.lists) {
                // A contract that does not judge its allowances, or an empty key, has no marks.
                let EntryMarks(Some(KeyRef { marks, first, .. })) = self.key(kind, c.index, key)
                else {
                    continue;
                };
                let unmarked = (0..marks.len()).filter(|i| !marked.contains(&(first + *i as u32)));
                for position in unmarked {
                    let defined = sources.entry_at(kind, c.index, key, position);
                    out.push(UnusedAllowance {
                        kind: kind.to_owned(),
                        key: key.to_owned(),
                        entry: defined.map_or_else(
                            || entries[position].to_owned(),
                            |(text, _)| text.to_owned(),
                        ),
                        contract: match heki_env::contract_label(kind, c.index, c.name) {
                            label if c.name.is_empty() => label,
                            label => format!("{kind} {label}"),
                        },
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::{Facts, Indexed, Project, ProjectOptions};
    use crate::selection::Selectors;

    /// Contracts of every kind that judges its allowances, each with an entry a check uses
    /// and one no access uses.
    const PYPROJECT: &str = r#"[project]
name = "t"

[tool.heki.lint]
select = ["MUT201", "EFF201", "IMP201"]

[[tool.heki.write-owners]]
name = "w"
targets = ["Store.count"]
allowed-writers = ["pkg.store:Store.bump", "pkg.users:never"]
unused-allowances = "warning"

[[tool.heki.effect-boundaries]]
name = "quiet"
scopes = ["pkg.scope:*"]
forbid = ["sleep"]
allowed-callees = ["pkg.helpers:*", "pkg.users:*"]
unused-allowances = "warning"

[[tool.heki.import-boundaries]]
name = "layers"
importers = ["pkg.scope"]
forbidden-imports = ["pkg.helpers", "pkg.users"]
allowed-imports = ["pkg.helpers", "pkg.store"]
unused-allowances = "warning"
"#;

    const FILES: [(&str, &str); 5] = [
        ("pkg/__init__.py", ""),
        (
            "pkg/store.py",
            "class Store:\n    def __init__(self) -> None:\n        self.count = 0\n\n    def bump(self) -> None:\n        self.count += 1\n",
        ),
        ("pkg/users.py", "def never() -> None:\n    pass\n"),
        (
            "pkg/helpers.py",
            "import time\n\n\ndef nap() -> None:\n    time.sleep(1)\n",
        ),
        (
            "pkg/scope.py",
            "from pkg.helpers import nap\n\n\ndef run() -> None:\n    nap()\n",
        ),
    ];

    /// The marks of a run that attributes them are the marks of a run that does not, and each
    /// was made by a check of one file or by the judgments every check shares: the slots
    /// attributed to the judgments and to each file add up to the run's.
    #[test]
    fn the_marks_of_each_judgment_add_up_to_the_runs() {
        let dir = std::env::temp_dir().join(format!("heki_rules_marks_{}", std::process::id()));
        std::fs::create_dir_all(dir.join("pkg")).unwrap();
        std::fs::write(dir.join("pyproject.toml"), PYPROJECT).unwrap();
        for (path, text) in FILES {
            std::fs::write(dir.join(path), text).unwrap();
        }
        let paths = [dir.clone()];
        let opts = ProjectOptions {
            paths: &paths,
            ..ProjectOptions::default()
        };
        let run = |kept: bool| {
            let project = Project::load(&opts).unwrap();
            let selection =
                RuleSelection::resolve(&project.env.cfg.lint, &Selectors::default()).unwrap();
            let indexed = if kept {
                Indexed::build_kept(project, selection, None, Facts::Check)
            } else {
                Indexed::build(project, selection, None, Facts::Check)
            };
            let indexed = indexed.unwrap();
            let found = indexed.diagnose().unwrap();
            (indexed, found)
        };
        let (plain, plain_found) = run(false);
        let (kept, kept_found) = run(true);
        assert_eq!(kept_found, plain_found);
        let (plain_uses, uses) = (
            plain.allowance_uses.as_ref().unwrap(),
            kept.allowance_uses.as_ref().unwrap(),
        );
        assert_eq!(plain_uses.marked_by(), None);
        let marked = uses.marked();
        assert_eq!(marked, plain_uses.marked());
        let by = uses.marked_by().unwrap();
        let files: BTreeSet<&Path> = by.files.keys().map(PathBuf::as_path).collect();
        // `pkg.store:Store.bump` is used by the check of the file writing, `pkg.helpers:*` of
        // `allowed-callees` and `pkg.helpers` of `allowed-imports` by the check of the file in
        // the scope and importing.
        let (scope, store) = (dir.join("pkg/scope.py"), dir.join("pkg/store.py"));
        assert_eq!(
            files,
            BTreeSet::from([scope.as_path(), store.as_path()]),
            "{by:?}"
        );
        let union: BTreeSet<u32> = (by.shared.iter().chain(by.files.values().flatten()))
            .copied()
            .collect();
        assert_eq!(union, marked.into_iter().collect(), "{by:?}");
        assert_eq!(
            uses.unused(&kept.project.env.cfg),
            plain_uses.unused(&plain.project.env.cfg)
        );
        assert_eq!(uses.unused(&kept.project.env.cfg).len(), 3);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The project of [`PYPROJECT`] and [`FILES`] in a new folder named `name`, with `more`
    /// modules like `pkg.scope` in the boundary's scopes and the importers judged.
    fn project_dir(name: &str, more: usize) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("heki_rules_{name}_{}", std::process::id()));
        std::fs::create_dir_all(dir.join("pkg")).unwrap();
        let modules: Vec<String> = (0..more).map(|i| format!("pkg.more{i}")).collect();
        let listed = |suffix: &str| {
            let names = std::iter::once("pkg.scope".to_owned()).chain(modules.iter().cloned());
            let quoted: Vec<String> = names.map(|m| format!("\"{m}{suffix}\"")).collect();
            format!("[{}]", quoted.join(", "))
        };
        let config = PYPROJECT
            .replace(
                "scopes = [\"pkg.scope:*\"]",
                &format!("scopes = {}", listed(":*")),
            )
            .replace(
                "importers = [\"pkg.scope\"]",
                &format!("importers = {}", listed("")),
            );
        std::fs::write(dir.join("pyproject.toml"), config).unwrap();
        for (path, text) in FILES {
            std::fs::write(dir.join(path), text).unwrap();
        }
        for i in 0..more {
            std::fs::write(dir.join(format!("pkg/more{i}.py")), FILES[4].1).unwrap();
        }
        dir
    }

    /// What each judgment of a run over the project in `dir` marked, on `threads` threads.
    fn marked_by(dir: &Path, threads: usize) -> MarkedBy {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .unwrap();
        pool.install(|| {
            let paths = [dir.to_path_buf()];
            let opts = ProjectOptions {
                paths: &paths,
                ..ProjectOptions::default()
            };
            let project = Project::load(&opts).unwrap();
            let selection =
                RuleSelection::resolve(&project.env.cfg.lint, &Selectors::default()).unwrap();
            let indexed = Indexed::build_kept(project, selection, None, Facts::Check).unwrap();
            indexed.diagnose().unwrap();
            indexed
                .allowance_uses
                .as_ref()
                .unwrap()
                .marked_by()
                .unwrap()
        })
    }

    /// The checks of files run at once on several threads, and a thread waiting for its own
    /// tasks runs another file's meanwhile: each file's marks are still those its own check
    /// made, as when the checks run one after another.
    #[test]
    fn the_marks_of_each_file_are_its_own_on_any_thread() {
        let dir = project_dir("parallel_marks", 16);
        let alone = marked_by(&dir, 1);
        assert_eq!(alone.files.len(), 18, "{alone:?}");
        for _ in 0..4 {
            assert_eq!(marked_by(&dir, 4), alone);
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The marks of the attributed run of the project of `project_dir(name, 0)`, with each key's
    /// marks and first slot.
    fn attributed(name: &str) -> (PathBuf, AllowanceUses) {
        let dir = project_dir(name, 0);
        let paths = [dir.clone()];
        let opts = ProjectOptions {
            paths: &paths,
            ..ProjectOptions::default()
        };
        let project = Project::load(&opts).unwrap();
        let selection =
            RuleSelection::resolve(&project.env.cfg.lint, &Selectors::default()).unwrap();
        let uses = AllowanceUses::of(&project.env.cfg, &selection)
            .unwrap()
            .attributed();
        (dir, uses)
    }

    /// A mark goes to the judgment it is made in: a file's check or the judgments every check
    /// shares. The tasks a judged piece of work starts mark for its judgment, on whichever
    /// thread runs them.
    #[test]
    fn a_mark_goes_to_the_judgment_it_is_made_in() {
        let (dir, uses) = attributed("judged_marks");
        let at = |i: usize| {
            let k = &uses.keys[i];
            (uses.key(k.kind, k.contract, k.key), k.first)
        };
        let ((shared, first), (file, second)) = (at(0), at(1));
        let _shared = Judging::shared();
        shared.set(0);
        let files: Vec<String> = (0..8).map(|i| format!("pkg/m{i}.py")).collect();
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(4)
            .build()
            .unwrap();
        pool.install(|| {
            par::each(&files, |path| {
                let _file = Judging::file(Path::new(path));
                let position = usize::from(path.ends_with("1.py") || path.ends_with("3.py"));
                par::each(0..64, |_| file.set(position));
                par::pair(|| file.set(position), || file.set(position));
                par::each_with(0..64, || (), |(), _| file.set(position));
            })
        });
        let by = uses.marked_by().unwrap();
        assert_eq!(by.shared, [first]);
        for path in &files {
            let position = u32::from(path.ends_with("1.py") || path.ends_with("3.py"));
            assert_eq!(by.files[Path::new(path)], [second + position], "{path}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A mark made in no judgment belongs to no file: a debug build fails at once, and the marks
    /// of the run are not attributed.
    #[test]
    #[should_panic(expected = "marked outside the check of a file")]
    fn a_mark_outside_every_judgment_fails() {
        let (dir, uses) = attributed("unjudged_marks");
        let k = &uses.keys[0];
        let marks = uses.key(k.kind, k.contract, k.key);
        std::fs::remove_dir_all(&dir).unwrap();
        marks.set(0);
    }
}
