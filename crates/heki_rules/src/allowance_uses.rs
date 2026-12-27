//! The entries of the contracts' allowing keys that allowed an access in a run
//! (`unused-allowances`). The rules mark an entry where its contract stops at it for an access
//! it would report with no allowances (`mut_rules::Allowance`, the import, invalidation, and
//! effect-boundary rules), and `heki check` reports the entries left unmarked after a run over
//! the whole project. An entry that names code no access goes through allows nothing, whatever
//! else it names.

use crate::CheckContext;
use crate::contract_view::sites::SiteNotes;
use crate::eff_rules::{SearchSteps, Searching};
use crate::mut_rules::{Matchers, Overrides, places};
use crate::selection::RuleSelection;
use crate::unchecked::{checks_nothing, passes_over};
use heki_effect::{Asker, FuncKey};
use heki_env::{
    AttributeEntry, EntryPlace, FunctionEntry, HekiConfig, ImportExclusion, UnmatchedEntries,
    UnusedAllowances,
};
use rustc_hash::{FxHashMap, FxHashSet};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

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
    /// The marks made on this thread so far ([`marks_made`]).
    static MARKS_MADE: Cell<u64> = const { Cell::new(0) };
    /// The marks held back on this thread ([`holding_marks`]), while some are.
    static HELD: RefCell<Option<Vec<(EntryMarks, usize)>>> = const { RefCell::new(None) };
}

/// Run `work` with the marks made on this thread held back: they are made when it returns
/// something, and dropped when it returns `None`.
pub(crate) fn holding_marks<T>(work: impl FnOnce() -> Option<T>) -> Option<T> {
    /// Gives the marks held around `work` back, also when it unwinds.
    struct Outer(Option<Vec<(EntryMarks, usize)>>);
    impl Drop for Outer {
        fn drop(&mut self) {
            HELD.set(self.0.take());
        }
    }
    let outer = Outer(HELD.replace(Some(Vec::new())));
    let out = work();
    let held = HELD.take();
    drop(outer);
    if out.is_some() {
        (held.into_iter().flatten()).for_each(|(marks, position)| marks.set(position));
    }
    out
}

/// How many marks the code on this thread has made so far, also of an entry marked before: a
/// search compares it around a step to tell whether the step marked an entry.
pub(crate) fn marks_made() -> u64 {
    MARKS_MADE.get()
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
    /// What the searches that decided some of them took of the budgets they share.
    pub search_steps: SearchSteps,
}

/// A contract kind: its section, the rule that judges its accesses, and its allowing keys, whose
/// entries a run judges (an owner contract's: the functions allowed, and the protocols accesses
/// through which are allowed). `readonly-returns` has none.
pub(crate) struct Kind {
    pub(crate) kind: &'static str,
    pub(crate) rule: &'static str,
    pub(crate) keys: &'static [&'static str],
}

const KINDS: [Kind; 7] = [
    Kind {
        kind: "write-owners",
        rule: "MUT201",
        keys: &["allowed-writers", "allowed-protocols"],
    },
    Kind {
        kind: "read-owners",
        rule: "MUT203",
        keys: &["allowed-readers", "allowed-protocols"],
    },
    Kind {
        kind: "call-owners",
        rule: "MUT204",
        keys: &["allowed-callers", "allowed-protocols"],
    },
    Kind {
        kind: "import-boundaries",
        rule: "IMP201",
        keys: &["allow-imports", "exclude"],
    },
    Kind {
        kind: "invalidation",
        rule: "MUT208",
        keys: &["allowed-writers"],
    },
    Kind {
        kind: "effect-boundaries",
        rule: "EFF201",
        keys: &["allow-calls", "allow-writes", "allow-reads"],
    },
    Kind {
        kind: "readonly-returns",
        rule: "MUT202",
        keys: &[],
    },
];

/// One contract as the judgment of its allowances reads it.
pub(crate) struct Contract<'c> {
    pub(crate) kind: &'static Kind,
    /// Its position among the contracts of its kind.
    pub(crate) index: usize,
    pub(crate) name: &'c str,
    judged: Option<UnusedAllowances>,
    /// The entries of each of the kind's keys, in the order of [`Kind::keys`].
    pub(crate) lists: Vec<Allowing<'c>>,
}

/// The entries of one allowing key, as the configuration types them.
#[derive(Clone, Copy)]
pub(crate) enum Allowing<'c> {
    /// Code: functions, methods, classes, or modules, by pattern or selector table, with the
    /// key as the rules compile it (`write-owners.allowed-writers`).
    Code(&'c [FunctionEntry], &'static str),
    Classes(&'c [heki_env::ClassEntry]),
    /// Module patterns, which may name a name a module binds (`allow-imports`).
    Imports(&'c [String]),
    /// The `exclude` of an import boundary: module patterns and import pair tables.
    Exclusions(&'c [ImportExclusion]),
    /// Names of class attributes and module globals, by pattern, attribute table or names table.
    Names(&'c [AttributeEntry]),
}

impl<'c> Allowing<'c> {
    /// Each entry as reports name it.
    pub(crate) fn texts(self) -> Vec<&'c str> {
        match self {
            Self::Code(entries, _) => entries.iter().map(FunctionEntry::text).collect(),
            Self::Classes(entries) => entries.iter().map(heki_env::ClassEntry::text).collect(),
            Self::Imports(entries) => entries.iter().map(String::as_str).collect(),
            Self::Exclusions(entries) => entries.iter().map(ImportExclusion::text).collect(),
            Self::Names(entries) => entries.iter().map(AttributeEntry::text).collect(),
        }
    }
}

/// Every contract of `config`, by kind in the order of [`KINDS`], then in configuration order.
pub(crate) fn contracts(config: &HekiConfig) -> Vec<Contract<'_>> {
    use Allowing::{Classes, Code, Exclusions, Imports, Names};
    let [write, read, call, import, invalidation, effect, returns] = &KINDS;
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
        let writers = Code(&r.allowed_writers, "write-owners.allowed-writers");
        let lists = vec![writers, Classes(&r.allowed_protocols)];
        add(write, i, &r.name, r.unused_allowances, lists);
    }
    for (i, r) in config.read_owners.iter().enumerate() {
        let readers = Code(&r.allowed_readers, "read-owners.allowed-readers");
        let lists = vec![readers, Classes(&r.allowed_protocols)];
        add(read, i, &r.name, r.unused_allowances, lists);
    }
    for (i, r) in config.call_owners.iter().enumerate() {
        let callers = Code(&r.allowed_callers, "call-owners.allowed-callers");
        let lists = vec![callers, Classes(&r.allowed_protocols)];
        add(call, i, &r.name, r.unused_allowances, lists);
    }
    for (i, r) in config.import_boundaries.iter().enumerate() {
        let lists = vec![Imports(&r.allow_imports), Exclusions(&r.exclude)];
        add(import, i, &r.name, r.unused_allowances, lists);
    }
    for (i, r) in config.invalidation.iter().enumerate() {
        let lists = vec![Code(&r.allowed_writers, "invalidation.allowed-writers")];
        add(invalidation, i, &r.name, r.unused_allowances, lists);
    }
    for (i, r) in config.effect_boundaries.iter().enumerate() {
        let lists = vec![
            Code(&r.allow_calls, "effect-boundaries.allow-calls"),
            Names(&r.allow_writes),
            Names(&r.allow_reads),
        ];
        add(effect, i, &r.name, r.unused_allowances, lists);
    }
    for (i, r) in config.readonly_returns.iter().enumerate() {
        add(returns, i, &r.name, None, Vec::new());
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
    /// marks are off. A contract over every value of a table (`HekiConfig::with_joined`) has the
    /// entries of the list once for each.
    fn mark(&self, position: usize) -> Option<()> {
        let key = self.0.as_ref()?;
        let position = position.checked_rem(key.marks.len())?;
        MARKS_MADE.set(MARKS_MADE.get() + 1);
        let held =
            HELD.with_borrow_mut(|held| held.as_mut().map(|h| h.push((self.clone(), position))));
        if held.is_some() {
            return Some(());
        }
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

    /// Whether the marks are on and the one at `position` is not set yet.
    fn lacks(&self, position: usize) -> bool {
        (self.0.as_ref()).is_some_and(|key| !key.marks[position].load(Ordering::Relaxed))
    }
}

/// The key of the two marks of an owner contract that passes accesses over: whether it judged an
/// access, and whether it passed one over.
const ACCESSES: &str = "targets";
const JUDGED: usize = 0;
const PASSED_OVER: usize = 1;

/// An access of a function, and the rule that reports it.
type Access<'a, 'c> = (&'a CheckContext<'c>, &'static str, &'a FuncKey);

/// Whether the rule runs on the file of the access (`per-file-ignores`).
fn runs_on((cx, rule, function): Access<'_, '_>) -> bool {
    let file = cx.index.file_of(function);
    file.is_some_and(|file| cx.selection.is_enabled_for(rule, &cx.rel_path(file)))
}

/// The marks of the allowing keys of an owner contract's allowance, and of its [`ACCESSES`].
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct OwnerMarks {
    pub allowed: EntryMarks,
    pub protocols: EntryMarks,
    accesses: EntryMarks,
}

impl OwnerMarks {
    pub(crate) fn is_on(&self) -> bool {
        self.allowed.is_on() || self.protocols.is_on()
    }

    /// Mark that the contract judges an access `of` a function by a rule, unless the file ignores
    /// the rule or it is one by which an object `builds` itself: asked until one is found.
    pub(crate) fn judge(&self, of: Access<'_, '_>, builds: impl FnOnce() -> bool) {
        if self.accesses.lacks(JUDGED) && runs_on(of) && !builds() {
            self.accesses.set(JUDGED);
        }
    }

    /// Mark that the contract passes an access `of` a function over when it `would_report` it
    /// with `unresolved = "report"`, by a rule that the file does not ignore: asked until one is
    /// found. An entry that allows one is not used.
    pub(crate) fn pass_over(&self, of: Access<'_, '_>, would_report: impl FnOnce() -> bool) {
        if self.accesses.lacks(PASSED_OVER) && runs_on(of) {
            let mut passed = false;
            holding_marks(|| {
                passed = would_report();
                None::<()>
            });
            if passed {
                self.accesses.set(PASSED_OVER);
            }
        }
    }
}

/// The marks of one allowing key of a contract table that judges its allowances.
#[derive(Debug)]
struct KeyMarks {
    kind: &'static str,
    /// The contracts of the table, by position: several when it holds names, and an entry is used
    /// when one of them uses it.
    contracts: Range<usize>,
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
    /// Where the rules note the sites their reports stand for, in a run that counts them.
    sites: Option<SiteNotes>,
    /// [`Self::counts_every_place`].
    every_place: bool,
    /// [`MarkedBy::search_steps`].
    search_steps: Mutex<SearchSteps>,
}

impl AllowanceUses {
    /// The marks of the contracts of `config` that judge their allowances and whose rule
    /// `selection` runs (a rule that does not run allows nothing); `None` when there are none.
    pub fn of(config: &HekiConfig, selection: &RuleSelection) -> Option<Self> {
        Self::of_contracts(config, selection, |judged| {
            judged.unwrap_or_default() != UnusedAllowances::Ignore
        })
    }

    /// The marks of every contract of `config` whose rule `selection` runs, whatever its
    /// `unused-allowances` says, and the sites of its reports (`heki inspect --contracts`).
    pub fn of_every_contract(config: &HekiConfig, selection: &RuleSelection) -> Self {
        Self {
            sites: Some(SiteNotes::default()),
            ..Self::of_contracts(config, selection, |_| true).unwrap_or_default()
        }
    }

    /// No marks: the rules only note the sites their reports stand for.
    pub(crate) fn noting_sites() -> Self {
        Self {
            sites: Some(SiteNotes::default()),
            every_place: true,
            ..Self::default()
        }
    }

    /// Whether the run counts the places of the contracts: a rule then reports one of them also
    /// where another report answers for it.
    pub(crate) fn counts_every_place(&self) -> bool {
        self.every_place
    }

    pub(crate) fn site_notes(&self) -> Option<&SiteNotes> {
        self.sites.as_ref()
    }

    /// The marks of the contracts of `config` whose rule `selection` runs and whose
    /// `unused-allowances` `judges`.
    fn of_contracts(
        config: &HekiConfig,
        selection: &RuleSelection,
        judges: impl Fn(Option<UnusedAllowances>) -> bool,
    ) -> Option<Self> {
        let mut keys: Vec<KeyMarks> = Vec::new();
        let says_unchecked = config.lint.unchecked_contracts != Some(UnmatchedEntries::Ignore);
        let run = (contracts(config).into_iter()).filter(|c| selection.is_enabled(c.kind.rule));
        for c in run {
            let contracts = config.sources.of_one_table(c.kind.kind, c.index);
            if contracts.start != c.index {
                continue;
            }
            let lists = c.kind.keys.iter().zip(&c.lists);
            let lists = lists.map(|(&key, entries)| (key, entries.texts().len()));
            let accesses = says_unchecked && passes_over(config, c.kind.kind, c.index);
            let marks = (lists.filter(|(_, entries)| *entries > 0 && judges(c.judged)))
                .chain(accesses.then_some((ACCESSES, 2)));
            for (key, entries) in marks {
                let first = keys.last().map_or(0, |k| k.first + k.marks.len() as u32);
                keys.push(KeyMarks {
                    kind: c.kind.kind,
                    contracts: contracts.clone(),
                    key,
                    marks: (0..entries).map(|_| AtomicBool::new(false)).collect(),
                    first,
                });
            }
        }
        (!keys.is_empty()).then(|| Self {
            keys,
            ..Self::default()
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

    pub(crate) fn count_searches(&self, whose: Searching, steps: Option<usize>) {
        let mut counted = (self.search_steps.lock()).unwrap_or_else(PoisonError::into_inner);
        counted.count(whose, steps);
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
        let searched = (self.search_steps.lock()).unwrap_or_else(PoisonError::into_inner);
        out.search_steps.add(&searched);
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
        // Each is made once, by the judgments over the whole index.
        if *judged == Judgment::Shared {
            let accesses = self.keys.iter().filter(|k| k.key == ACCESSES);
            (accesses.flat_map(|k| k.marks.iter())).for_each(|m| m.store(false, Ordering::Relaxed));
        }
    }

    /// Whether each entry of `key` of the contract at `contract` of `kind` allowed an access so
    /// far, in list order. `None` when the run does not judge the key.
    pub(crate) fn uses_of(&self, kind: &str, contract: usize, key: &str) -> Option<Vec<bool>> {
        let EntryMarks(Some(KeyRef { marks, .. })) = self.key(kind, contract, key) else {
            return None;
        };
        Some(marks.iter().map(|m| m.load(Ordering::Relaxed)).collect())
    }

    /// The marks of `key` of the contract at `contract` of `kind`.
    fn key(&self, kind: &str, contract: usize, key: &str) -> EntryMarks {
        let found = (self.keys.iter())
            .find(|k| k.kind == kind && k.contracts.contains(&contract) && k.key == key);
        EntryMarks(found.map(|k| KeyRef {
            marks: Arc::clone(&k.marks),
            first: k.first,
            attribution: self.attribution.clone(),
        }))
    }

    /// The marks of `key` of the contract at `contract` of `kind` (`import-boundaries`,
    /// `exclude`); none without `uses`.
    pub(crate) fn marks(uses: Option<&Self>, kind: &str, contract: usize, key: &str) -> EntryMarks {
        uses.map(|u| u.key(kind, contract, key)).unwrap_or_default()
    }

    /// The marks of the allowing keys of the owner contract at `contract` of `kind`
    /// (`write-owners`), and of its accesses; none in a run without them.
    pub(crate) fn owner(cx: &CheckContext<'_>, kind: &str, contract: usize) -> OwnerMarks {
        let keys = (KINDS.iter().find(|k| k.kind == kind)).expect("a contract kind");
        let marks = |key| Self::marks(cx.allowance_uses, kind, contract, key);
        OwnerMarks {
            allowed: marks(keys.keys[0]),
            protocols: marks(keys.keys[1]),
            accesses: marks(ACCESSES),
        }
    }

    /// Mark the entries naming test code in each list that has `<tests>`: such a contract looks at
    /// no call of a test (`mut_rules::call_views`), so whether an entry allowed one is not judged.
    pub(crate) fn mark_the_tests(cx: &CheckContext<'_>) {
        let Some(uses) = cx.allowance_uses else {
            return;
        };
        let mut lists = Vec::new();
        for c in contracts(cx.config)
            .iter()
            .filter(|c| c.kind.rule != "EFF201")
        {
            if let Some(&Allowing::Code(entries, _)) = c.lists.first()
                && entries.iter().any(FunctionEntry::names_the_tests)
            {
                lists.push((entries, uses.key(c.kind.kind, c.index, c.kind.keys[0])));
            }
        }
        // Many contracts repeat an entry: each text is matched once.
        let texts: BTreeMap<&str, &FunctionEntry> = (lists.iter())
            .flat_map(|(entries, _)| entries.iter().map(|e| (e.text(), e)))
            .collect();
        let entries: Vec<FunctionEntry> = texts.into_values().cloned().collect();
        // An entry that does not parse fails the run where its contract is parsed.
        let matchers = places(&entries, "allowed-writers", Overrides::Project(cx));
        let matchers = Matchers::new(matchers.unwrap_or_default());
        let of_tests = |key: &&FuncKey| cx.decls.asker_of(key) == Asker::Tests;
        let tests = cx.code_keys().into_iter().filter(of_tests);
        let naming: BTreeSet<usize> = tests.flat_map(|key| matchers.naming(key)).collect();
        let naming: FxHashSet<&str> = naming.into_iter().map(|at| entries[at].text()).collect();
        for (entries, marks) in lists {
            for (position, entry) in entries.iter().enumerate() {
                if entry.names_the_tests() || naming.contains(entry.text()) {
                    marks.set(position);
                }
            }
        }
    }

    /// What the marks of the run say ([`Self::found_of`]).
    pub fn found(&self, config: &HekiConfig) -> Judged {
        self.found_of(config, &self.marked().into_iter().collect())
    }

    /// What the marks of a run in the slots `marked` ([`Self::marked_by`] of its judgments) say:
    /// the entries no access used, when a contract judges its allowances, and the contracts that
    /// passed accesses over and judged none.
    pub fn found_of(&self, config: &HekiConfig, marked: &FxHashSet<u32>) -> Judged {
        let judges = self.keys.iter().any(|k| k.key != ACCESSES);
        let nothing = (self.keys.iter().filter(|k| k.key == ACCESSES)).filter(|k| {
            let marked = |mark: usize| marked.contains(&(k.first + mark as u32));
            marked(PASSED_OVER) && !marked(JUDGED)
        });
        let nothing = nothing.map(|k| checks_nothing(config, k.kind, k.contracts.start));
        let unused = judges.then(|| self.unused(config, marked));
        (unused, nothing.collect())
    }

    /// The entries no access used, by contract kind, contract, key, and position.
    fn unused(&self, config: &HekiConfig, marked: &FxHashSet<u32>) -> Vec<UnusedAllowance> {
        let sources = &config.sources;
        let mut out = Vec::new();
        for c in contracts(config) {
            let kind = c.kind.kind;
            if sources.of_one_table(kind, c.index).start != c.index {
                continue;
            }
            for (&key, entries) in c.kind.keys.iter().zip(c.lists) {
                let entries = entries.texts();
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
                        entry: defined
                            .map_or(entries[position], |(text, _)| text)
                            .to_owned(),
                        contract: format!("{kind} {}", heki_env::contract_label(c.name)),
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

/// The entries that allowed no access, and the contracts that checked none.
pub type Judged = (Option<Vec<UnusedAllowance>>, Vec<Unchecked>);

/// Where a contract is written, and what a run says it does not check.
pub type Unchecked = (Option<EntryPlace>, String);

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
allowed-writers = ["pkg.store.Store.bump", "pkg.users.never"]
unused-allowances = "warning"

[[tool.heki.effect-boundaries]]
name = "quiet"
scopes = ["pkg.scope"]
forbid = ["sleep"]
allow-calls = ["pkg.helpers", "pkg.users"]
unused-allowances = "warning"

[[tool.heki.import-boundaries]]
name = "layers"
importers = ["pkg.scope"]
forbid-imports = ["pkg.helpers", "pkg.users"]
allow-imports = ["pkg.helpers", "pkg.store"]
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
        // `pkg.store.Store.bump` is used by the judgments every check shares (`MUT201` is
        // judged over the whole index), `pkg.helpers` of `allow-calls` and `pkg.helpers` of
        // `allow-imports` by the check of the file in the scope and importing.
        let scope = dir.join("pkg/scope.py");
        assert_eq!(files, BTreeSet::from([scope.as_path()]), "{by:?}");
        let writers = (uses.keys.iter())
            .find(|k| k.kind == "write-owners" && k.key == "allowed-writers")
            .unwrap();
        assert!(by.shared.contains(&writers.first), "{by:?}");
        let union: BTreeSet<u32> = (by.shared.iter().chain(by.files.values().flatten()))
            .copied()
            .collect();
        assert_eq!(union, marked.into_iter().collect(), "{by:?}");
        assert_eq!(
            uses.found(&kept.project.env.cfg),
            plain_uses.found(&plain.project.env.cfg)
        );
        assert_eq!(uses.found(&kept.project.env.cfg).0.unwrap().len(), 3);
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
                "scopes = [\"pkg.scope\"]",
                &format!("scopes = {}", listed("")),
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
        assert_eq!(alone.files.len(), 17, "{alone:?}");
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
            (uses.key(k.kind, k.contracts.start, k.key), k.first)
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
        let marks = uses.key(k.kind, k.contracts.start, k.key);
        std::fs::remove_dir_all(&dir).unwrap();
        marks.set(0);
    }
}
