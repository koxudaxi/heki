//! The opaque tests of `match` patterns and `except` clauses, and what each one reads: the IR
//! branches on a value of unknown truth, so the instruction does not show it.

use crate::{IrFunction, VarId};
use serde::{Deserialize, Serialize};

/// A class pattern of a `match` statement (`case dict():`): `test` is the variable the IR
/// branches on, true when `subject` is an instance of the class `class` holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClassPattern {
    pub test: VarId,
    pub subject: VarId,
    pub class: VarId,
}

/// A sequence or mapping pattern of a `match` statement (`case [a, b]:`, `case {"k": v}:`):
/// `test` is the variable the IR branches on, true when `subject` has the shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShapePattern {
    pub test: VarId,
    pub subject: VarId,
    pub shape: PatternShape,
}

/// What the opaque test of a `match` pattern reads ([`IrFunction::pattern_test`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PatternTest {
    /// A sequence pattern takes the subject's length, a mapping pattern only its type.
    Shape { subject: VarId, shape: PatternShape },
    /// `isinstance(subject, class)`, which runs the `__instancecheck__` of the class's
    /// metaclass with the subject.
    Class { subject: VarId, class: VarId },
}

/// The shape a pattern of a `match` statement tests its subject for
/// ([`IrFunction::shape_patterns`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PatternShape {
    /// `case [a, b]`, `case [a, *rest]`, `case []`: CPython unpacks the subject, which iterates
    /// it.
    Sequence,
    /// `case [a, *_]`: CPython reads each item a sub-pattern tests by a subscript.
    IndexedSequence,
    /// `case {"k": v}`.
    Mapping,
}

/// The test of an `except` or `except*` clause that names what it catches: `test` is the variable
/// the IR branches on, true when the clause takes the exception, and `types` holds the class, or
/// the tuple of classes, it is tested against ([`crate::InstKind::CatchException`] keeps their
/// names).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExceptTest {
    pub test: VarId,
    pub types: VarId,
}

impl IrFunction {
    /// The subject and the class value of the class pattern whose test is `test`
    /// ([`Self::class_patterns`]).
    pub fn class_pattern(&self, test: VarId) -> Option<&ClassPattern> {
        (self
            .class_patterns
            .binary_search_by_key(&test, |p| p.test)
            .ok())
        .map(|i| &self.class_patterns[i])
    }

    /// What the pattern test `test` reads, when `test` is the opaque value a sequence, mapping,
    /// or class pattern of a `match` statement branches on ([`Self::shape_patterns`],
    /// [`Self::class_patterns`]).
    pub fn pattern_test(&self, test: VarId) -> Option<PatternTest> {
        if let Some(p) = self.class_pattern(test) {
            return Some(PatternTest::Class {
                subject: p.subject,
                class: p.class,
            });
        }
        let i = self
            .shape_patterns
            .binary_search_by_key(&test, |p| p.test)
            .ok()?;
        let p = &self.shape_patterns[i];
        Some(PatternTest::Shape {
            subject: p.subject,
            shape: p.shape,
        })
    }

    /// The class or classes the `except` clause whose test is `test` compares the exception with
    /// ([`Self::except_tests`]).
    pub fn except_types(&self, test: VarId) -> Option<VarId> {
        let i = (self.except_tests)
            .binary_search_by_key(&test, |t| t.test)
            .ok()?;
        Some(self.except_tests[i].types)
    }
}
