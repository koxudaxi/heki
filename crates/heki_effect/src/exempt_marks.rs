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

/// The marks of `listed` decorators `f` (of the module `ir`, whose declarations are `decls`)
/// carries, nearest first. A decorator whose head heki cannot resolve marks nothing.
pub(crate) fn marks_of(
    ir: &ModuleIr,
    f: &IrFunction,
    decls: &ModuleDecls,
    listed: &FxHashSet<String>,
) -> Vec<ExemptMark> {
    let mut written: Vec<(&str, Mark)> = own(f).collect();
    let mut scope = f;
    while let Some(id) = scope.enclosing {
        scope = ir.function(id);
        if scope.is_class_body {
            written.extend(own(scope));
        } else if !scope.is_module_body {
            break;
        }
        if scope.is_class_body || scope.is_module_body {
            written.extend(scope.pytestmark.iter().map(|(text, m)| (text.as_str(), *m)));
        }
    }
    written
        .into_iter()
        .filter_map(|(text, mark)| {
            let decorator = decls.decorator_symbol(text)?;
            listed.contains(&decorator).then_some(ExemptMark {
                decorator,
                span: mark.span,
                states_reason: mark.states_reason,
            })
        })
        .collect()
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
