//! The decorators an `exempt-decorators` entry lists that each function carries
//! ([`crate::OptInTables::exempt_marks`]): its own, and the marks pytest applies to it from the
//! class bodies around it (their decorators and `pytestmark`) and from its module's
//! `pytestmark`. A function nested in another function's body carries only its own: pytest
//! collects no test there, and the contract's path rules judge it with the function it runs in.

use crate::ModuleDecls;
use heki_ast::Span;
use heki_env::ExemptDecorator;
use heki_ir::{IrFunction, Mark, ModuleIr};
use rustc_hash::FxHashSet;
use serde::{Deserialize, Serialize};
use std::rc::Rc;

/// A listed decorator a function carries.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExemptMark {
    /// The object the decorator's head is bound to (`pytest.mark.allow_fail`).
    pub decorator: String,
    /// Where it is written, in the function's file: on the function, on a class around it, or
    /// in a `pytestmark` assignment.
    pub span: Span,
    /// It is a call passing one non-empty string literal and nothing else.
    pub states_reason: bool,
}

/// The marks of `listed` decorators the functions of one module carry. What each class or
/// module body passes on to the functions in it is decided once, in one pass over the module's
/// functions from its scope's answer ([`heki_ir::IrFunction::enclosing`] is an earlier function),
/// so a function reads the answer of the scope it is defined in instead of walking the scopes
/// around it.
pub(crate) struct ScopeMarks<'m> {
    decls: &'m ModuleDecls,
    listed: &'m FxHashSet<String>,
    /// By [`heki_ir::FunctionId`]: the marks pytest applies from the body of that scope to the functions
    /// defined in it: a class body's decorators and `pytestmark` and those its own scope passes
    /// on, a module body's `pytestmark`. A function body passes on none: pytest collects no test
    /// there, and the contract's path rules judge a function nested in it with the function it
    /// runs in.
    passed_on: Vec<Rc<[ExemptMark]>>,
}

impl<'m> ScopeMarks<'m> {
    pub(crate) fn new(
        ir: &'m ModuleIr,
        decls: &'m ModuleDecls,
        listed: &'m FxHashSet<String>,
    ) -> Self {
        let mut scopes = Self {
            decls,
            listed,
            passed_on: Vec::with_capacity(ir.functions.len()),
        };
        for body in &ir.functions {
            let passed = if body.is_class_body || body.is_module_body {
                let written = body.pytestmark.iter().map(|(text, m)| (text.as_str(), *m));
                // A module body has no decorators.
                let mut marks = scopes.resolved(own(body).chain(written));
                marks.extend(scopes.around(body).iter().cloned());
                marks.into()
            } else {
                Rc::default()
            };
            scopes.passed_on.push(passed);
        }
        scopes
    }

    /// The marks `f` carries, nearest first. A decorator whose head heki cannot resolve marks
    /// nothing.
    pub(crate) fn of(&self, f: &IrFunction) -> Vec<ExemptMark> {
        let mut marks = self.resolved(own(f));
        marks.extend(self.around(f).iter().cloned());
        marks
    }

    /// What the scope `f` is defined in passes on to it.
    fn around(&self, f: &IrFunction) -> Rc<[ExemptMark]> {
        let scope = f.enclosing.and_then(|s| self.passed_on.get(s.0 as usize));
        scope.cloned().unwrap_or_default()
    }

    fn resolved<'f>(&self, written: impl Iterator<Item = (&'f str, Mark)>) -> Vec<ExemptMark> {
        written
            .filter_map(|(text, mark)| {
                let decorator = self.decls.decorator_symbol(text)?;
                self.listed.contains(&decorator).then_some(ExemptMark {
                    decorator,
                    span: mark.span,
                    states_reason: mark.states_reason,
                })
            })
            .collect()
    }
}

/// The positions of the `entries` (one contract's `exempt-decorators`) that exempt a function
/// carrying `marks`: the entry names a mark's decorator, and the mark states a reason or the
/// entry asks for none.
pub fn exempting<'e>(
    entries: &'e [ExemptDecorator],
    marks: &'e [ExemptMark],
) -> impl Iterator<Item = usize> + 'e {
    let exempts = |e: &ExemptDecorator, m: &ExemptMark| {
        m.decorator == e.name && (m.states_reason || !e.requires_reason())
    };
    (entries.iter().enumerate())
        .filter(move |(_, e)| marks.iter().any(|m| exempts(e, m)))
        .map(|(i, _)| i)
}

fn own(f: &IrFunction) -> impl Iterator<Item = (&str, Mark)> {
    (f.decorators.iter().map(String::as_str)).zip(f.decorator_marks.iter().copied())
}
