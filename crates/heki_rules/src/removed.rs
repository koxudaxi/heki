//! The rules heki no longer has.

use crate::find_rule;

/// A rule code heki no longer has. Naming it is an unknown rule, and the error says what became
/// of it instead of offering the nearest rule.
#[derive(Debug, Clone, Copy)]
pub struct RemovedRule {
    pub code: &'static str,
    /// Its name, when no rule has that name now (`MUT208` kept the name of `MUT109`).
    pub slug: Option<&'static str>,
    pub fate: Removal,
}

/// What became of a [`RemovedRule`].
#[derive(Debug, Clone, Copy)]
pub enum Removal {
    /// Its reports are the heuristic reports of this rule.
    Folded(&'static str),
    /// The rule has this code now.
    Renamed(&'static str),
    /// No rule took its reports. The text says what reports them.
    Removed(&'static str),
}

/// The codes heki dropped, oldest first.
pub const REMOVED_RULES: &[RemovedRule] = &[
    RemovedRule {
        code: "MUT109",
        slug: None,
        fate: Removal::Renamed("MUT208"),
    },
    RemovedRule {
        code: "EFF111",
        slug: Some("async-possibly-blocking-call"),
        fate: Removal::Folded("EFF101"),
    },
    RemovedRule {
        code: "EFF113",
        slug: Some("loop-possible-db-query"),
        fate: Removal::Folded("EFF103"),
    },
    RemovedRule {
        code: "IMP301",
        slug: Some("development-dependency-at-import-time"),
        fate: Removal::Removed(
            "ty's `missing-direct-dependency` reports imports of distributions declared only in a dependency group",
        ),
    },
    RemovedRule {
        code: "EFF202",
        slug: Some("path-boundary-violation"),
        fate: Removal::Removed(
            "a project test or a fixture keeps tests off the files below a directory, as the `path-boundaries` contract did",
        ),
    },
];

/// The removed rule `query` names by its code or its name.
pub fn removed_rule(query: &str) -> Option<&'static RemovedRule> {
    REMOVED_RULES.iter().find(|r| {
        r.code.eq_ignore_ascii_case(query) || r.slug.is_some_and(|s| s.eq_ignore_ascii_case(query))
    })
}

impl RemovedRule {
    /// The code of the rule that has its reports now, if one has.
    pub fn now(&self) -> Option<&'static str> {
        match self.fate {
            Removal::Folded(code) | Removal::Renamed(code) => Some(code),
            Removal::Removed(_) => None,
        }
    }

    /// What became of it, as a line of help.
    pub fn note(&self) -> String {
        let old = match self.slug {
            Some(slug) => format!("`{}` ({slug})", self.code),
            None => format!("`{}`", self.code),
        };
        let now = |code: &str| {
            let r = find_rule(code).expect("a removed rule points at a registered one");
            format!("`{}` ({}): write `{}`", r.code, r.slug, r.code)
        };
        match self.fate {
            Removal::Folded(code) => format!("{old} is now the heuristic tier of {}", now(code)),
            Removal::Renamed(code) => format!("{old} is now {}", now(code)),
            Removal::Removed(what) => format!("{old} was removed: {what}"),
        }
    }
}
