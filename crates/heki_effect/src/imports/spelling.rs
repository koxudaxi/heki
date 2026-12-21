//! How an import site spells the names of the modules it imports.

use serde::{Deserialize, Serialize};

/// How an import site writes the names of the modules it imports.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Spelling {
    /// By the full name: `import a.b`, `from a import b`, `importlib.import_module("a.b")`, and
    /// a relative name anchored at a package the code spells (`import_module(".b", "a")`).
    #[default]
    Absolute,
    /// Relative to the site's own module, which stays right in a copy of its package under
    /// another name: `from . import b`, `from ..a import b`, and a relative name anchored at the
    /// module's own `__package__` or `__name__` (`import_module(".b", __package__)`).
    Relative,
    /// A by-name call giving both kinds of names across distinct modules: per module of
    /// [`crate::imports::ImportSite::modules`], whether only relative names give it.
    Mixed(Vec<bool>),
    /// A by-name call where at least one module has both an absolute and a relative spelling:
    /// per module, `0` = only absolute, `1` = only relative, `2` = both spellings exist.
    Ambiguous(Vec<u8>),
}

impl Spelling {
    /// Build a [`Spelling`] from `(has_absolute, has_relative)` per resolved module.
    pub(crate) fn of_spellings(entries: Vec<(bool, bool)>) -> Self {
        if entries.iter().any(|&(abs, rel)| abs && rel) {
            let flags = entries
                .into_iter()
                .map(|(abs, rel)| match (abs, rel) {
                    (true, true) => 2,
                    (false, true) => 1,
                    _ => 0,
                })
                .collect();
            return Self::Ambiguous(flags);
        }
        let relative: Vec<bool> = entries.into_iter().map(|(_, rel)| rel).collect();
        if !relative.contains(&true) {
            Self::Absolute
        } else if !relative.contains(&false) {
            Self::Relative
        } else {
            Self::Mixed(relative)
        }
    }

    /// Whether the site names module `i` of its [`crate::imports::ImportSite::modules`] only
    /// relatively.
    pub fn relative(&self, i: usize) -> bool {
        match self {
            Self::Absolute => false,
            Self::Relative => true,
            Self::Mixed(each) => each[i],
            Self::Ambiguous(flags) => flags[i] == 1,
        }
    }

    /// Whether at least one spelling of module `i` is relative (true for both `Relative` and
    /// ambiguous absolute-or-relative spellings).
    pub fn may_be_relative(&self, i: usize) -> bool {
        match self {
            Self::Absolute => false,
            Self::Relative => true,
            Self::Mixed(each) => each[i],
            Self::Ambiguous(flags) => flags[i] != 0,
        }
    }
}
