//! Which exceptions an `except` clause takes: the one home of the question for the rules and
//! facts that ask it (`EFF114`, `EFF118`, the guards of one function).
//!
//! - **Clauses**: the clauses of a `try` in the order Python tests them ([`clause_chain`]), from
//!   each dispatch block ([`dispatch_blocks`]).
//! - **Resolved classes**: [`clause_takes`] asks a rule's question of each class a clause names,
//!   through the names the module binds ([`class_named`]), and answers `Yes`, `No` or `Unknown`
//!   ([`Takes`]). What a class means for the rule (a `RecursionError`, a cancellation) stays in
//!   the rule.
//! - **Written classes**: [`Clause::written`] gives the dotted names as written, for readers that
//!   resolve no names ([`Clause::names_any`], [`Clause::names_only`]).

use crate::{ProjectDecls, TypeCtx};
use heki_ast::Span;
use heki_ir::walk::FnShape;
use heki_ir::{BlockId, BuiltinKind, CaughtTypes, InstKind, IrFunction, Terminator, VarId};
use rustc_hash::FxHashSet;

/// Whether an `except` clause takes the exception a rule asks about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Takes {
    Yes,
    No,
    /// Its classes are not all known (a name bound to a tuple, a name from outside the project
    /// and the builtins, a class of unknown value).
    Unknown,
}

/// One `except` clause of a `try`: the block testing its classes, the block its body starts in
/// (with the `CatchException`), its classes (none for a bare `except`), the
/// variable it binds the exception to, whether it is an `except*` clause, and its span.
#[derive(Debug, Clone, Copy)]
pub struct Clause<'f> {
    pub test: BlockId,
    pub body: BlockId,
    pub types: Option<&'f CaughtTypes>,
    pub caught: Option<VarId>,
    pub is_star: bool,
    pub span: Span,
}

impl<'f> Clause<'f> {
    /// The clause tested in block `test` whose body starts in block `body`, when `body` starts
    /// by binding an exception.
    pub fn at(f: &'f IrFunction, test: BlockId, body: BlockId) -> Option<Self> {
        let inst = f.block(body).insts.first()?;
        match &inst.kind {
            InstKind::CatchException {
                dst,
                exc_types,
                is_star,
            } => Some(Self {
                test,
                body,
                types: exc_types.as_ref(),
                caught: *dst,
                is_star: *is_star,
                span: inst.span,
            }),
            _ => None,
        }
    }

    /// The keyword the clause is written with, for messages.
    pub fn keyword(&self) -> &'static str {
        if self.is_star { "except*" } else { "except" }
    }

    /// The classes the clause is written with, by their dotted names as written (`None` for one
    /// that is no name), or `None` for a bare `except`. A reader that resolves no names (a fact
    /// of one function, built before the project's names are known) asks these.
    pub fn written(&self) -> Option<&'f [Option<String>]> {
        self.types.map(|t| t.classes.as_slice())
    }

    /// Whether one of the classes the clause is written with is one of the builtin exceptions
    /// `names` (with or without a `builtins.` prefix). `false` for a bare `except`.
    pub fn names_any(&self, names: &[&str]) -> bool {
        self.written()
            .is_some_and(|classes| classes.iter().any(|c| written_as(c, names)))
    }

    /// Whether every class the clause is written with is one of the builtin exceptions `names`.
    /// A clause that takes another type runs its body for that one too. `false` for a bare
    /// `except`.
    pub fn names_only(&self, names: &[&str]) -> bool {
        self.written()
            .is_some_and(|classes| classes.iter().all(|c| written_as(c, names)))
    }
}

/// The clauses a dispatch block tests in turn, and the block that raises the exception again
/// when none takes it (for `except*` clauses, the one raising the group again).
/// `None` when the chain ends otherwise.
pub fn clause_chain<'f>(
    shape: &FnShape<'f>,
    dispatch: BlockId,
) -> (Vec<Clause<'f>>, Option<BlockId>) {
    let f = shape.f;
    let mut clauses = Vec::new();
    let mut test = dispatch;
    // Each clause's test block comes after the previous one's, so the chain has fewer links
    // than the function has blocks.
    for _ in 0..f.blocks.len() {
        if let Some(raise) = shape.group_rest(test) {
            return (clauses, Some(raise));
        }
        match f.block(test).terminator {
            Terminator::Branch {
                then_bb, else_bb, ..
            } => {
                let Some(clause) = Clause::at(f, test, then_bb) else {
                    break;
                };
                clauses.push(clause);
                test = else_bb;
            }
            Terminator::Raise(None) if !clauses.is_empty() => return (clauses, Some(test)),
            _ => break,
        }
    }
    (clauses, None)
}

/// Whether the clause takes the exception a rule asks about: a bare `except` takes it, and
/// otherwise the classes the clause names (a tuple display of them included) are asked one by one
/// through `of_class`, given a class's value and the fqn it names ([`class_named`]). `Yes` for
/// one class decides the clause; `Unknown` for one makes it unknown unless another takes it.
pub fn clause_takes(
    shape: &FnShape<'_>,
    tcx: &TypeCtx<'_>,
    decls: &ProjectDecls,
    clause: &Clause<'_>,
    of_class: impl Fn(VarId, Option<&str>) -> Takes,
) -> Takes {
    if clause.types.is_none() {
        return Takes::Yes;
    }
    // A name the clause reads without an instruction (a parameter) is of no class heki knows.
    let Some(root) = type_expression(shape.f, clause.test) else {
        return Takes::Unknown;
    };
    let classes: Vec<VarId> = match type_expression_inst(shape.f, clause.test) {
        Some(InstKind::AllocBuiltin {
            kind: BuiltinKind::Tuple,
            elems,
            ..
        }) => elems.clone(),
        _ => vec![root],
    };
    let mut takes = Takes::No;
    for class in classes {
        let fqn = class_named(shape, tcx, decls, clause.test, class);
        match of_class(class, fqn.as_deref()) {
            Takes::Yes => return Takes::Yes,
            Takes::No => {}
            Takes::Unknown => takes = Takes::Unknown,
        }
    }
    takes
}

/// The fqn of the object the value `v` of a clause's class expression (computed in block
/// `test`) names, through re-exports and module aliases: a module-level name, or an attribute of
/// one naming a module (`builtins.RuntimeError`, `errors.Base` for `Base = Exception`); `None`
/// for anything else (a local variable, a call).
pub fn class_named(
    shape: &FnShape<'_>,
    tcx: &TypeCtx<'_>,
    decls: &ProjectDecls,
    test: BlockId,
    v: VarId,
) -> Option<String> {
    let defined = |v: VarId| {
        shape
            .defining(v)
            .filter(|(b, _)| *b == test)
            .map(|(_, i)| &i.kind)
    };
    let global = |kind: Option<&InstKind>| match kind? {
        InstKind::LoadGlobal { name, .. } | InstKind::LoadName { name, .. } => {
            tcx.named_object(name)
        }
        _ => None,
    };
    match defined(v)? {
        InstKind::AttrLoad { obj, attr, .. } => {
            let module = global(defined(*obj))?;
            Some(decls.object_named(&format!("{module}.{attr}"), tcx.asker()))
        }
        kind => global(Some(kind)),
    }
}

/// The instruction computing a clause's classes: the last one before the constant the clause's
/// test branches on (the test itself is not modeled).
pub fn type_expression_inst(f: &IrFunction, test: BlockId) -> Option<&InstKind> {
    let insts = &f.block(test).insts;
    let (_, before) = insts.split_last()?;
    before.last().map(|i| &i.kind)
}

/// The value of a clause's classes ([`type_expression_inst`]).
pub fn type_expression(f: &IrFunction, test: BlockId) -> Option<VarId> {
    type_expression_inst(f, test)?.dst()
}

/// The dispatch blocks of a function's `try` statements: the blocks an exception raised in a
/// `try` body goes to first. A block an `except*` clause raises into is no dispatch: no clause of
/// its `try` takes what the clause raised.
pub fn dispatch_blocks(shape: &FnShape<'_>) -> FxHashSet<BlockId> {
    (shape.f.blocks.iter())
        .filter_map(|b| b.exc_target.map(|h| shape.raised_into(h)))
        .collect()
}

/// Whether a class a clause is written with is one of the builtin exceptions `names` (with or
/// without a `builtins.` prefix).
fn written_as(class: &Option<String>, names: &[&str]) -> bool {
    class
        .as_deref()
        .is_some_and(|c| names.contains(&c.strip_prefix("builtins.").unwrap_or(c)))
}
