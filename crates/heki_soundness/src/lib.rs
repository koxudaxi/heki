//! Soundness / Alias lane (`Family 3: OPT` — zero miscompilations).
//!
//! Architecture Invariant:
//! - NEVER depends on `heki_effect` or PEP 484 type annotations.
//! - Tracks `Unique` with up to `MAX_JOIN_ALLOC_IDS` (4) joined allocation origins,
//!   direct aliases, and derived references (`MakeIter`, `MakeGenExpr`, Layer 1 `retained_in_return`)
//!   with transitive escape.
//! - Separates Safety (`ProofObligation` / `SafetyVerdict`) orthogonally from
//!   Profitability (`Unconditional` vs `SizeDependent`).
//!
//! Pipeline: [`interpreter`] runs the RPO worklist
//! abstract interpretation, [`liveness`] the backward liveness (with `exc_target` edges),
//! [`obligations`] evaluates the three-valued Proof Obligations, and [`opt_rules`] matches the
//! eight `OPT` patterns and builds their minimal byte-span [`TextEdit`]s.

mod edits;
pub mod imports;
mod interpreter;
mod listed_names;
mod liveness;
mod obligations;
mod opt_rules;

pub use interpreter::BuiltinScope;
pub use obligations::{ObligationKind, ProofObligation, SafetyVerdict};
pub use opt_rules::{
    AnalysisOptions, OptCandidate, OptRule, TextEdit, analyze_module, module_patches_builtins,
};

use heki_ast::text::{Piece, Text};
use heki_ast::{Place, Span};
use heki_ir::{BuiltinKind, VarId};
use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};
use smallvec::SmallVec;
use std::ops::{Deref, DerefMut};
use std::path::Path;
use std::rc::Rc;

pub const MAX_JOIN_ALLOC_IDS: usize = 4;

/// Allocation site (one per allocating IR instruction; a site in a loop summarizes every
/// object it creates).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct AllocId(pub u32);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ExactTypeVal {
    Exact { ty: BuiltinKind, origin: Span },
    Unknown { reason: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum EscapeWitness {
    PassedToUnknownCall(Span),
    StoredInContainerOrAttr(Span),
    DerivedRefEscapedAt(Span),
    JoinAllocOverflow,
    ParameterInput,
    /// The variable's name is captured by a nested function, lambda, or generator expression.
    CapturedByClosure,
    /// The value comes from outside the frame (global, attribute, element, unknown call result).
    ExternalValue(Span),
    /// Returned or raised: a `finally` block or handler may still run before the frame ends.
    ReturnedOrRaised(Span),
}

impl EscapeWitness {
    /// Human-readable reason, with the line of the escaping operation in the module at `path`
    /// when known.
    pub fn describe(&self, path: &Path) -> Text {
        let line = |s: &Span| Piece::Line(Place::new(path, *s));
        match self {
            Self::PassedToUnknownCall(s) => {
                heki_ast::text!["passed to code heki cannot see (line ", line(s), ")"]
            }
            Self::StoredInContainerOrAttr(s) => heki_ast::text![
                "stored in a container, attribute, or global (line ",
                line(s),
                ")"
            ],
            Self::DerivedRefEscapedAt(s) => {
                heki_ast::text!["an iterator or view of it escapes (line ", line(s), ")"]
            }
            Self::JoinAllocOverflow => {
                format!("it may hold objects from more than {MAX_JOIN_ALLOC_IDS} allocation sites")
                    .into()
            }
            Self::ParameterInput => "it is a parameter: the caller may hold a reference".into(),
            Self::CapturedByClosure => "its name is captured by a nested function".into(),
            Self::ExternalValue(s) => heki_ast::text![
                "it comes from outside the function (global, attribute, element, or call result; line ",
                line(s),
                ")"
            ],
            Self::ReturnedOrRaised(s) => {
                heki_ast::text!["it is returned or raised (line ", line(s), ")"]
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UniqueState {
    Unique { alloc_ids: SmallVec<[AllocId; 2]> },
    Shared { witness: EscapeWitness },
}

/// Set of [`BuiltinKind`]s (one bit per kind).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct KindMask(pub u16);

impl KindMask {
    pub const EMPTY: Self = Self(0);

    fn bit(kind: BuiltinKind) -> u16 {
        1 << match kind {
            BuiltinKind::List => 0,
            BuiltinKind::Dict => 1,
            BuiltinKind::Set => 2,
            BuiltinKind::Tuple => 3,
            BuiltinKind::Str => 4,
            BuiltinKind::Bytes => 5,
            BuiltinKind::Int => 6,
            BuiltinKind::Float => 7,
            BuiltinKind::Bool => 8,
        }
    }

    pub fn of(kind: BuiltinKind) -> Self {
        Self(Self::bit(kind))
    }

    pub fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub fn contains(self, kind: BuiltinKind) -> bool {
        self.0 & Self::bit(kind) != 0
    }

    pub fn is_subset_of(self, other: Self) -> bool {
        self.0 & !other.0 == 0
    }

    /// Kinds whose `==` agrees with `hash()` and whose values are hashable: the scalars
    /// (`OPT110` / S22).
    pub fn hash_consistent() -> Self {
        Self::scalar()
    }

    /// `int`, `str`, `bytes`, `bool`, `float`: comparing two such values runs no code, and an
    /// object of these kinds refers to no other object, so releasing it runs no finalizer.
    pub fn scalar() -> Self {
        [
            BuiltinKind::Int,
            BuiltinKind::Str,
            BuiltinKind::Bytes,
            BuiltinKind::Bool,
            BuiltinKind::Float,
        ]
        .into_iter()
        .fold(Self::EMPTY, |m, k| m.union(Self::of(k)))
    }

    /// The single kind in the set, if there is exactly one.
    pub fn single(self) -> Option<BuiltinKind> {
        BuiltinKind::ALL.into_iter().find(|&k| self == Self::of(k))
    }
}

/// Contents of a tracked allocation: the element kinds of a `list` / `tuple` / `set`, or the
/// key kinds of a `dict` and its value kinds when they are known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ElemKinds {
    Known(KindMask),
    Entries {
        keys: KindMask,
        values: Option<KindMask>,
    },
    Unknown,
}

impl ElemKinds {
    /// No entries yet (`{}`, `dict()`).
    pub const NO_ENTRIES: Self = Self::Entries {
        keys: KindMask::EMPTY,
        values: Some(KindMask::EMPTY),
    };

    pub fn join(self, other: Self) -> Self {
        match (self, other) {
            (Self::Known(a), Self::Known(b)) => Self::Known(a.union(b)),
            (Self::Entries { keys, values }, Self::Entries { keys: k, values: v }) => {
                Self::Entries {
                    keys: keys.union(k),
                    values: values.zip(v).map(|(a, b)| a.union(b)),
                }
            }
            _ => Self::Unknown,
        }
    }
}

/// Abstract interpreter state per program point in `heki_soundness`.
///
/// Invariants kept by the interpreter: `alias_sets[a]` holds every variable whose `points_to`
/// contains `a` (whether `Unique` or `Shared`), `derived_refs[a]` every variable whose
/// `derives_from` contains `a`, and all member lists are sorted and free of duplicates.
///
/// The fixpoint keeps a state per block entry and exit, and most steps change only a few of
/// the maps, so a cloned state shares each map with its source until one of them writes to it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FrameState {
    pub var_type: CopyOnWrite<FxHashMap<VarId, ExactTypeVal>>,
    pub var_unique: CopyOnWrite<FxHashMap<VarId, UniqueState>>,
    pub alias_sets: CopyOnWrite<FxHashMap<AllocId, Vec<VarId>>>,
    pub derived_refs: CopyOnWrite<FxHashMap<AllocId, Vec<VarId>>>,
    pub derives_from: CopyOnWrite<FxHashMap<VarId, SmallVec<[AllocId; 2]>>>,
    /// Allocation sites a variable may refer to. Kept when the variable becomes `Shared`, so a
    /// mutation or escape through a shared alias still reaches every object it may name.
    pub points_to: CopyOnWrite<FxHashMap<VarId, SmallVec<[AllocId; 2]>>>,
    /// Contents of each allocated `list` / `tuple` / `set` / `dict` (absent: not allocated on
    /// every path reaching this point).
    pub alloc_elems: CopyOnWrite<FxHashMap<AllocId, ElemKinds>>,
    /// Variables that may hold an object no site of their `points_to` names: on some path
    /// they come from a parameter, an unknown result, or a container element. Facts about the
    /// objects of `points_to` (their elements) do not describe such a variable.
    pub points_to_incomplete: CopyOnWrite<FxHashSet<VarId>>,
}

/// A value shared by every clone until one of them writes to it: a mutable borrow copies it
/// first when another clone still holds it. A copy keeps the table layout of its source, so
/// iteration orders are those of a plain clone.
#[derive(Debug, Default)]
pub struct CopyOnWrite<T>(Rc<T>);

impl<T> Clone for CopyOnWrite<T> {
    fn clone(&self) -> Self {
        Self(Rc::clone(&self.0))
    }
}

impl<T> Deref for CopyOnWrite<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.0
    }
}

impl<T: Clone> DerefMut for CopyOnWrite<T> {
    fn deref_mut(&mut self) -> &mut T {
        Rc::make_mut(&mut self.0)
    }
}

impl<T: Eq> PartialEq for CopyOnWrite<T> {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0) || *self.0 == *other.0
    }
}

/// Three-valued Proof Obligation status.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ObligationStatus {
    Established { evidence: Text },
    Blocked { blocker: Text },
    Disproved { counterexample: Text },
}

/// Ordered from the safest verdict to the least safe one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SafetyTier {
    Safe,
    Conditional,
    Blocked,
    Disproved,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProfitabilityTier {
    /// Profitable from n = 1 and 0-trip loops (`OPT101`, `OPT102` ONLY).
    Unconditional,
    /// May regress for small inputs or 0-trip loops (`OPT103`, `OPT110`..`OPT130`).
    SizeDependent,
}

/// Join two `UniqueState` values at a CFG merge point (enforcing `MAX_JOIN_ALLOC_IDS = 4`).
pub fn join_unique(lhs: &UniqueState, rhs: &UniqueState) -> UniqueState {
    match (lhs, rhs) {
        (UniqueState::Shared { witness }, _) | (_, UniqueState::Shared { witness }) => {
            UniqueState::Shared {
                witness: witness.clone(),
            }
        }
        (UniqueState::Unique { alloc_ids: a }, UniqueState::Unique { alloc_ids: b }) => {
            let mut merged: SmallVec<[AllocId; 2]> = a.clone();
            for id in b {
                if !merged.contains(id) {
                    merged.push(*id);
                }
            }
            merged.sort_unstable();
            if merged.len() <= MAX_JOIN_ALLOC_IDS {
                UniqueState::Unique { alloc_ids: merged }
            } else {
                UniqueState::Shared {
                    witness: EscapeWitness::JoinAllocOverflow,
                }
            }
        }
    }
}

// The workspace paths the tests read when they run, shared with the end-to-end tests: the test
// binaries also run from a copy of the workspace at another path (`common::paths`).
#[cfg(test)]
#[path = "../../heki/tests/common/paths.rs"]
mod test_paths;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod invariant_tests {
    use super::*;

    #[test]
    fn join_unique_downgrades_past_four_allocs() {
        let a = UniqueState::Unique {
            alloc_ids: SmallVec::from_slice(&[AllocId(1), AllocId(2), AllocId(3)]),
        };
        let b = UniqueState::Unique {
            alloc_ids: SmallVec::from_slice(&[AllocId(4), AllocId(5)]),
        };
        assert!(matches!(
            join_unique(&a, &b),
            UniqueState::Shared {
                witness: EscapeWitness::JoinAllocOverflow
            }
        ));
    }

    #[test]
    fn architecture_invariant_soundness_never_depends_on_effect_or_pep484() {
        let cargo_toml = include_str!("../Cargo.toml");
        for line in cargo_toml.lines() {
            let code = line.split('#').next().unwrap_or("");
            assert!(
                !code.contains("heki_effect"),
                "ARCHITECTURE VIOLATION: `heki_soundness` MUST NEVER depend on `heki_effect`"
            );
        }
        // Walk all `.rs` files in `crates/heki_soundness/src/` and ensure no PEP 484 annotation fields are accessed.
        let src_dir = crate::test_paths::manifest_dir().join("src");
        let rs_files = std::fs::read_dir(src_dir)
            .expect("src dir readable")
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.extension().is_some_and(|e| e == "rs"));
        let mut checked = 0;
        for path in rs_files {
            let text = std::fs::read_to_string(&path).expect("rs file readable");
            // Strip test modules and `//` comments so docs/comments are not falsely matched.
            let prod = text.split("#[cfg(test)]").next().unwrap_or(&text);
            let offending: Vec<&str> = prod
                .lines()
                .map(|line| line.split("//").next().unwrap_or(""))
                .filter(|code| {
                    [".annotation", ".return_annotation", ".local_annotations"]
                        .iter()
                        .any(|forbidden| code.contains(forbidden))
                })
                .collect();
            let file = path.display();
            assert!(
                offending.is_empty(),
                "ARCHITECTURE VIOLATION in {file}: `heki_soundness` MUST NEVER trust PEP 484 annotations: {offending:?}"
            );
            checked += 1;
        }
        // The walk saw the crate's sources, not an empty or a wrong directory.
        assert!(checked >= 6, "only {checked} source files checked");
    }
}
