//! The calls known to raise on some runs.

use crate::{EffectiveEcosystemKb, ExecEffectKind};

impl EffectiveEcosystemKb {
    /// Whether a call of `symbol` raises for some values or on some runs: one that reads a number
    /// or a document from a text, takes the next item, or reaches the file system, a network, a
    /// database, or another process.
    pub fn may_raise(&self, symbol: &str) -> bool {
        let reaches = |effect: &ExecEffectKind| {
            matches!(
                effect,
                ExecEffectKind::BlockingFs
                    | ExecEffectKind::BlockingNet
                    | ExecEffectKind::BlockingDb
                    | ExecEffectKind::BlockingSubprocess
            )
        };
        matches!(
            symbol,
            "builtins.int" | "builtins.float" | "builtins.next" | "json.loads"
        ) || (self.lookup(symbol)).is_some_and(|entry| entry.effects.iter().any(reaches))
    }
}
