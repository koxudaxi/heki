//! The kinds of effects the catalog gives its calls.

use crate::{KbError, WaitKind};
use serde::de::IntoDeserializer;
use serde::{Deserialize, Serialize};

/// Execution Effect tags owned exclusively by Layer 2 (`heki_effect`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecEffectKind {
    BlockingNet,
    BlockingDb,
    BlockingSubprocess,
    BlockingSync,
    Sleep,
    BlockingFs,
    UnpooledClientAlloc,
    DbQuery,
    QuadraticRealloc,
    /// An await where a cancelled AnyIO or Trio scope raises its cancellation (`EFF118`): kept
    /// only on an awaited call, and only while a rule reading it runs.
    Checkpoint,
    /// A write to the program's output: a warning, a log record, `print`, a write to
    /// `sys.stdout` or `sys.stderr`. Kept only while a reader of it runs (`heki inspect`).
    Output,
    /// A start of a child process or a program in place of this one (`[[starts]]` with
    /// `party = "process"`). Kept only while a reader of it runs (`heki inspect`). No catalog
    /// entry names it among its `effects`.
    ProcessStart,
    /// A start of a thread, or of a worker thread of a pool (`[[starts]]` with
    /// `party = "thread"`). Kept as [`Self::ProcessStart`] is.
    ThreadStart,
    /// The call talks to the network, whether or not it holds the calling thread meanwhile
    /// ([`Self::BlockingNet`] says that it does). The categories, from here to [`Self::Wait`],
    /// are kept only while a reader of them runs (`heki inspect`, an effect boundary).
    Net,
    /// The call talks to a database, or changes what a session or a connection sends to it.
    Db,
    /// The call reads or changes files.
    Fs,
    /// The call runs a child process, or talks to one.
    Subprocess,
    /// The awaited call waits for a timer, a lock, an event, or a queue.
    Wait,
    /// A start of a task of an event loop. Kept as [`Self::ProcessStart`] is.
    TaskStart,
}

impl ExecEffectKind {
    /// The effects that wait on the calling thread (`EFF101` / `EFF105` / `EFF106`), as opposed
    /// to the loop-sensitive costs `EFF102` / `EFF103` / `DATA101` count.
    pub const BLOCKING: &[Self] = &[
        Self::BlockingNet,
        Self::BlockingDb,
        Self::BlockingSubprocess,
        Self::BlockingSync,
        Self::Sleep,
        Self::BlockingFs,
    ];

    /// The effects a catalog entry or `[[tool.heki.ecosystem]]` names among its `effects`: every
    /// kind but the starts, which the `[[starts]]` rows give.
    pub const ALL: &[Self] = &[
        Self::BlockingNet,
        Self::BlockingDb,
        Self::BlockingSubprocess,
        Self::BlockingSync,
        Self::Sleep,
        Self::BlockingFs,
        Self::UnpooledClientAlloc,
        Self::DbQuery,
        Self::QuadraticRealloc,
        Self::Checkpoint,
        Self::Output,
        Self::Net,
        Self::Db,
        Self::Fs,
        Self::Subprocess,
        Self::Wait,
    ];

    /// The effects saying what a call does, on whichever thread and awaited or not, as opposed
    /// to [`Self::BLOCKING`], which say that it holds the calling thread.
    pub const CATEGORIES: &[Self] = &[Self::Net, Self::Db, Self::Fs, Self::Subprocess, Self::Wait];

    /// The starts of a party beside the code ([`crate::Party`]).
    pub const STARTS: &[Self] = &[Self::ProcessStart, Self::ThreadStart, Self::TaskStart];

    /// The effect's name in the catalogs and in `[[tool.heki.ecosystem]]` (`blocking_net`).
    pub const fn name(self) -> &'static str {
        match self {
            Self::BlockingNet => "blocking_net",
            Self::BlockingDb => "blocking_db",
            Self::BlockingSubprocess => "blocking_subprocess",
            Self::BlockingSync => "blocking_sync",
            Self::Sleep => "sleep",
            Self::BlockingFs => "blocking_fs",
            Self::UnpooledClientAlloc => "unpooled_client_alloc",
            Self::DbQuery => "db_query",
            Self::QuadraticRealloc => "quadratic_realloc",
            Self::Checkpoint => "checkpoint",
            Self::Output => "output",
            Self::ProcessStart => "process_start",
            Self::ThreadStart => "thread_start",
            Self::Net => "net",
            Self::Db => "db",
            Self::Fs => "fs",
            Self::Subprocess => "subprocess",
            Self::Wait => "wait",
            Self::TaskStart => "task_start",
        }
    }

    /// Whether the effect is one of [`Self::STARTS`].
    pub fn is_start(self) -> bool {
        Self::STARTS.contains(&self)
    }

    /// Whether the effect is one of [`Self::CATEGORIES`].
    pub fn is_category(self) -> bool {
        Self::CATEGORIES.contains(&self)
    }

    /// Whether the effect says what a call does whichever thread runs it and whoever waits for
    /// it: a category, a start, a write to the output.
    pub fn on_any_thread(self) -> bool {
        self.is_category() || self.is_start() || self == Self::Output
    }

    /// The category a call with the effect has too: what blocks on the network talks to the
    /// network.
    pub const fn category(self) -> Option<Self> {
        match self {
            Self::BlockingNet => Some(Self::Net),
            Self::BlockingDb | Self::DbQuery => Some(Self::Db),
            Self::BlockingFs => Some(Self::Fs),
            Self::BlockingSubprocess => Some(Self::Subprocess),
            _ => None,
        }
    }

    /// Whether a summary snapshot records the effect (`MUT103`). The effects only some runs
    /// compute are left out.
    pub fn recorded(self) -> bool {
        self != Self::Output && !self.is_start() && !self.is_category()
    }

    /// Whether the effect is one of [`Self::BLOCKING`].
    pub fn blocks(self) -> bool {
        Self::BLOCKING.contains(&self)
    }

    /// Whether a catalog call with the effect has had it once it was made, also when it raised:
    /// a blocking call has waited and a statement has gone out before the call fails, and a
    /// checkpoint is where the cancellation is raised. A constructor that raised may have made
    /// no client, a reallocation that raised has copied nothing, and a write to the output that
    /// raised may have written nothing.
    pub const fn had_when_raised(self) -> bool {
        match self {
            Self::BlockingNet
            | Self::BlockingDb
            | Self::BlockingSubprocess
            | Self::BlockingSync
            | Self::Sleep
            | Self::BlockingFs
            | Self::DbQuery
            | Self::Checkpoint
            | Self::Net
            | Self::Db
            | Self::Fs
            | Self::Subprocess
            | Self::Wait => true,
            Self::UnpooledClientAlloc
            | Self::QuadraticRealloc
            | Self::Output
            | Self::ProcessStart
            | Self::ThreadStart
            | Self::TaskStart => false,
        }
    }

    /// What a blocking effect waits for; `None` for the loop-sensitive costs.
    pub const fn wait_kind(self) -> Option<WaitKind> {
        match self {
            Self::BlockingNet
            | Self::BlockingDb
            | Self::BlockingSubprocess
            | Self::Sleep
            | Self::BlockingFs => Some(WaitKind::Io),
            Self::BlockingSync => Some(WaitKind::Thread),
            Self::UnpooledClientAlloc
            | Self::DbQuery
            | Self::QuadraticRealloc
            | Self::Checkpoint
            | Self::Output
            | Self::ProcessStart
            | Self::ThreadStart
            | Self::Net
            | Self::Db
            | Self::Fs
            | Self::Subprocess
            | Self::Wait
            | Self::TaskStart => None,
        }
    }

    /// Parse an effect name spelled as in `kb/ecosystem/*.toml` (snake_case, e.g. `"blocking_net"`).
    pub fn from_kb_name(name: &str) -> Result<Self, KbError> {
        let de: serde::de::value::StrDeserializer<'_, serde::de::value::Error> =
            name.into_deserializer();
        Self::deserialize(de)
            .ok()
            .filter(|e| Self::ALL.contains(e))
            .ok_or_else(|| KbError::InvalidEffect(name.to_owned()))
    }
}

/// Add the category of each of `effects` ([`ExecEffectKind::category`]) it lacks, after them.
pub(crate) fn add_categories(effects: &mut Vec<ExecEffectKind>) {
    for i in 0..effects.len() {
        if let Some(category) = effects[i].category()
            && !effects.contains(&category)
        {
            effects.push(category);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::ExecEffectKind::*;
    use super::*;
    use crate::{ECOSYSTEM_KB_FILES, EcosystemPatch, EffectiveEcosystemKb};

    #[test]
    fn every_effect_name_parses_back() {
        for kind in ExecEffectKind::ALL {
            assert_eq!(ExecEffectKind::from_kb_name(kind.name()).ok(), Some(*kind));
        }
        // The starts come from `[[starts]]` rows, never from a list of effects.
        for kind in [
            ExecEffectKind::ProcessStart,
            ExecEffectKind::ThreadStart,
            ExecEffectKind::TaskStart,
        ] {
            assert!(
                ExecEffectKind::from_kb_name(kind.name()).is_err(),
                "{kind:?}"
            );
        }
    }

    #[test]
    fn a_category_is_no_effect_a_snapshot_records() {
        for kind in ExecEffectKind::ALL {
            assert_eq!(
                kind.recorded(),
                !kind.is_category() && *kind != ExecEffectKind::Output,
                "{kind:?}"
            );
            if let Some(category) = kind.category() {
                assert!(category.is_category(), "{kind:?}");
                assert_eq!(category.category(), None, "{kind:?}");
            }
            assert!(!(kind.blocks() && kind.is_category()), "{kind:?}");
            assert_eq!(kind.wait_kind().is_some(), kind.blocks(), "{kind:?}");
        }
        assert!(!ExecEffectKind::TaskStart.recorded());
    }

    #[test]
    fn a_blocking_effect_implies_its_category() {
        let kb = EffectiveEcosystemKb::load_builtin(&[]).unwrap();
        let of = |symbol: &str| kb.lookup(symbol).unwrap();
        assert!(of("requests.get").effects.contains(&Net));
        assert!(
            of("sqlalchemy.ext.asyncio.AsyncSession.execute")
                .effects
                .contains(&Db)
        );
        assert_eq!(of("builtins.open").effects, [BlockingFs, Fs]);
        assert!(of("subprocess.run").effects.contains(&Subprocess));
        // A case names its own effects.
        let opener = of("urllib.request.OpenerDirector.open");
        assert_eq!(opener.cases[0].effects, Some(Vec::new()));
        assert_eq!(opener.cases[1].effects, Some(vec![BlockingFs, Fs]));
        for entry in kb.entries.values() {
            for kind in &entry.effects {
                let implied = kind.category().is_none_or(|c| entry.effects.contains(&c));
                assert!(implied, "{}: {kind:?}", entry.symbol);
            }
        }
    }

    #[test]
    fn categories_survive_async_safe() {
        let awaited = EcosystemPatch {
            symbol: "requests.get".into(),
            async_safe: Some(true),
            ..EcosystemPatch::default()
        };
        let kb = EffectiveEcosystemKb::load_builtin(&[awaited]).unwrap();
        let get = kb.lookup("requests.get").unwrap();
        assert!(get.effects.contains(&Net), "{:?}", get.effects);
        assert!(!get.effects.iter().any(|e| e.blocks()), "{:?}", get.effects);
    }

    /// An entry added for a library name says what a call does with `effects`, with the callable
    /// it runs, or by leaving it out of every report.
    #[test]
    fn an_added_entry_without_effects_does_not_say_them() {
        let entry = |symbol: &str| EcosystemPatch {
            symbol: symbol.into(),
            async_safe: Some(true),
            ..EcosystemPatch::default()
        };
        let kb = EffectiveEcosystemKb::load_builtin(&[
            entry("vendor.fetch"),
            entry("requests.get"),
            EcosystemPatch {
                effects: Some(Vec::new()),
                ..entry("vendor.parse")
            },
            EcosystemPatch {
                offloads_blocking_arg: Some(0),
                ..entry("vendor.run")
            },
            EcosystemPatch {
                excluded: Some(true),
                ..entry("vendor.log")
            },
        ])
        .unwrap();
        let unsaid: Vec<&str> = (kb.entries.values())
            .filter(|e| e.effects_unsaid)
            .map(|e| e.symbol.as_str())
            .collect();
        assert_eq!(unsaid, ["vendor.fetch"]);
    }

    /// The `[[entries]]` rows as the files write them.
    fn raw_rows() -> Vec<toml::Table> {
        let mut rows = Vec::new();
        for (file, text) in ECOSYSTEM_KB_FILES {
            let table: toml::Table = text.parse().unwrap();
            let entries = table["entries"].as_array().expect(file);
            rows.extend(entries.iter().map(|e| e.as_table().unwrap().clone()));
        }
        rows
    }

    fn is_true(row: &toml::Table, key: &str) -> bool {
        row.get(key).and_then(toml::Value::as_bool) == Some(true)
    }

    /// Whether the call does what a callable it is handed does.
    fn runs_a_callable(row: &toml::Table) -> bool {
        row.contains_key("offloads_blocking_arg") || row.contains_key("sync_facade_arg")
    }

    /// A row without `effects` reads as a call that does nothing, so each writes `[]` when it
    /// means that.
    #[test]
    fn every_row_says_its_effects() {
        let silent: Vec<String> = raw_rows()
            .iter()
            .filter(|row| !row.contains_key("effects"))
            .filter(|row| !runs_a_callable(row) && !is_true(row, "excluded"))
            .map(|row| row["symbol"].to_string())
            .collect();
        assert!(silent.is_empty(), "{silent:?}");
    }

    /// The effects an `async_safe` row keeps besides (`checkpoint`) do not say what it does. A
    /// constructor of a client is the one that does no I/O and is not `[]`.
    #[test]
    fn an_async_row_names_its_category() {
        let mut uncategorized = Vec::new();
        for row in raw_rows() {
            let Some(effects) = row.get("effects").filter(|_| is_true(&row, "async_safe")) else {
                continue;
            };
            let kinds: Vec<ExecEffectKind> = (effects.as_array().unwrap().iter())
                .map(|e| ExecEffectKind::from_kb_name(e.as_str().unwrap()).unwrap())
                .collect();
            let says = |k: &ExecEffectKind| {
                k.is_category() || k.category().is_some() || *k == UnpooledClientAlloc
            };
            if !kinds.is_empty() && !kinds.iter().any(says) && !runs_a_callable(&row) {
                uncategorized.push(row["symbol"].to_string());
            }
        }
        assert!(uncategorized.is_empty(), "{uncategorized:?}");
    }
}
