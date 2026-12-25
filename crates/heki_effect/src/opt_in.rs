//! Which of the opt-in facts ([`OptInFacts`]) an index holds.

use crate::OptInFacts;
use heki_kb::ExecEffectKind;

impl OptInFacts {
    /// Every opt-in fact a rule or `heki inspect` reads. The blind spots, the changes of state
    /// no name of the body holds, the calls a library makes, and the environment reads no
    /// contract names are left out, and so are the registration facts, which summary snapshots
    /// do not record, and the class owners, which an index holds only for contracts naming
    /// owners.
    pub const ALL: Self = Self {
        return_origins: true,
        iterations: true,
        locks: true,
        exclusive: true,
        shared_state: true,
        outer_state: false,
        callbacks: false,
        must_effects: true,
        kept_values: true,
        blind_spots: false,
        parameter_methods: false,
        set_order: true,
        data_values: true,
        listed_paths: true,
        call_cycles: true,
        unawaited_handoffs: true,
        calls_beyond_sites: true,
        guarded: true,
        guards_writes: false,
        checkpoints: true,
        output: true,
        io: true,
        starts: true,
        waits: true,
        task_scopes: true,
        fresh_returns: true,
        relation_reads: true,
        imports: true,
        only_read: true,
        suggestions: false,
        dispatch: false,
        class_owners: false,
        raises: true,
        raise_effects: true,
        imported_modules: true,
        slot_classes: true,
        environment: false,
        path_changes: true,
    };

    /// Whether the summaries keep the effect `e` of the catalog calls and declared functions:
    /// the writes to the output ([`Self::output`]), the starts ([`Self::starts`]), and what the
    /// calls do on any thread ([`Self::io`]) only while a reader of them runs.
    pub fn keeps(self, e: ExecEffectKind) -> bool {
        match e {
            ExecEffectKind::Output => self.output,
            e if e.is_start() => self.starts,
            e if e.is_category() => self.io,
            _ => true,
        }
    }

    /// Whether the call sites carry [`CallSite::complete`] and [`CallSite::on_every_return`]
    /// (`EFF114` builds its cycles over complete calls; `EFF119`'s scope held through a project
    /// context manager asks every implementation the call runs to hold it).
    pub fn site_paths(self) -> bool {
        self.must_effects || self.kept_values || self.call_cycles || self.task_scopes
    }
}

impl Default for OptInFacts {
    fn default() -> Self {
        Self::ALL
    }
}
