//! The functions one contract's `exempt-decorators` exempts, for the contracts that judge a
//! function by where it is written (`effect-boundaries` scopes and callees, the import sites of
//! `import-boundaries`) and for the roles `heki inspect` shows. The owner contracts read the
//! marks in their allowance (`mut_rules::Allowance`), `invalidation` in the summaries
//! (`heki_effect::Contracts::decorated_roles`).

use crate::mut_rules::DecoratedFunctions;
use heki_effect::FuncKey;
use heki_effect::exempt_marks::exempting;
use heki_env::ExemptDecorator;

/// One contract's `exempt-decorators` and the listed decorators each project function carries.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct ExemptScopes {
    entries: Vec<ExemptDecorator>,
    /// `None` while `entries` is empty.
    decorated: Option<DecoratedFunctions>,
}

impl ExemptScopes {
    pub(crate) fn new(entries: &[ExemptDecorator], decorated: Option<DecoratedFunctions>) -> Self {
        Self {
            entries: entries.to_vec(),
            decorated,
        }
    }

    /// The positions of the entries that exempt `key` itself.
    pub(crate) fn exempting_exactly(&self, key: &FuncKey) -> Vec<usize> {
        let marks = (self.decorated.as_ref()).and_then(|d| d.get(key));
        marks.map_or_else(Vec::new, |marks| exempting(&self.entries, marks).collect())
    }

    /// The positions of the entries that exempt `key` or a function whose body defines it: a
    /// scope nested in an exempt function runs inside it, as an `allowed-callees` entry naming
    /// a function covers the scopes nested in it.
    pub(crate) fn exempting(&self, key: &FuncKey) -> Vec<usize> {
        if self.decorated.is_none() {
            return Vec::new();
        }
        let mut out = self.exempting_exactly(key);
        let nested = key.qualname.match_indices(".<locals>.").map(|(at, _)| at);
        for at in nested {
            let outer = FuncKey {
                module: key.module.clone(),
                qualname: key.qualname[..at].to_owned(),
            };
            out.extend(self.exempting_exactly(&outer));
        }
        out.sort_unstable();
        out.dedup();
        out
    }

    /// Whether an entry exempts `key` or a function whose body defines it
    /// ([`Self::exempting`]).
    pub(crate) fn exempts(&self, key: &FuncKey) -> bool {
        !self.exempting(key).is_empty()
    }
}
