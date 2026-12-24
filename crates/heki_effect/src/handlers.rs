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
//! - **`with` exits**: an exception leaving a `with` body meets the statement's exit block, and
//!   unless a context manager suppresses it there it goes on to the handler around the statement
//!   ([`with_exit`]). A `contextlib.suppress(C)` manager takes `C` as a clause would
//!   ([`WithExit::suppressed`]).

use crate::types::Ty;
use crate::{ProjectDecls, TypeCtx};
use heki_ast::Span;
use heki_ir::walk::FnShape;
use heki_ir::{BlockId, BuiltinKind, CaughtTypes, Inst, InstKind, IrFunction, Terminator, VarId};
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

impl Takes {
    /// What a clause naming a class bound to one of several classes by the path the module took
    /// does, from what each of them does: it takes the exception when every one does, and lets
    /// it through when none does.
    pub fn on_every_path(answers: impl IntoIterator<Item = Takes>) -> Takes {
        (answers.into_iter())
            .reduce(|a, b| if a == b { a } else { Takes::Unknown })
            .unwrap_or(Takes::Unknown)
    }
}

/// The builtin classes of every exception a program is meant to handle.
pub const ANY_EXCEPTION: &[&str] = &["Exception", "BaseException"];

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

    /// Whether the clause takes whatever a call may raise, by the classes it is written with: a
    /// bare `except`, or one naming [`ANY_EXCEPTION`].
    pub fn takes_any(&self) -> bool {
        self.types.is_none() || self.names_any(ANY_EXCEPTION)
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
        let answer = match classes_named(shape, tcx, decls, clause.test, class).as_slice() {
            [] => of_class(class, None),
            named => Takes::on_every_path(named.iter().map(|fqn| of_class(class, Some(fqn)))),
        };
        match answer {
            Takes::Yes => return Takes::Yes,
            Takes::No => {}
            Takes::Unknown => takes = Takes::Unknown,
        }
    }
    takes
}

/// The fqn of the object the value `v` of a clause's class expression (computed in block
/// `test`) names ([`classes_named`]), when it is one.
pub fn class_named(
    shape: &FnShape<'_>,
    tcx: &TypeCtx<'_>,
    decls: &ProjectDecls,
    test: BlockId,
    v: VarId,
) -> Option<String> {
    one_named(classes_named(shape, tcx, decls, test, v))
}

/// The fqns of the objects the value `v` of a clause's class expression (computed in block
/// `test`) names, through re-exports and module aliases: a module-level name, or an attribute of
/// one naming a module or a class (`builtins.RuntimeError`, `errors.Base` for `Base =
/// Exception`), each object a name bound on several paths may hold
/// ([`crate::resolver::NamedObject::on_paths`]), and none for anything else (a local variable, a
/// call).
pub fn classes_named(
    shape: &FnShape<'_>,
    tcx: &TypeCtx<'_>,
    decls: &ProjectDecls,
    test: BlockId,
    v: VarId,
) -> Vec<String> {
    match defined_in(shape, test, v) {
        Some(InstKind::AttrLoad { obj, attr, .. }) => {
            member_named(shape, tcx, decls, test, *obj, attr)
        }
        kind => (kind.and_then(|kind| global_named(tcx, kind)))
            .map_or_else(Vec::new, |named| named.named().to_vec()),
    }
}

/// The fqn of the one object of `named`, when there is one.
fn one_named(mut named: Vec<String>) -> Option<String> {
    (named.len() == 1).then(|| named.pop()).flatten()
}

/// The fqns of the objects `obj.attr` names when the value `obj` (computed in block `at`) names
/// modules or classes ([`classes_named`]): per object `obj` may be, each object of a name bound
/// on several paths ([`crate::resolver::NamedObject::on_paths`]).
fn member_named(
    shape: &FnShape<'_>,
    tcx: &TypeCtx<'_>,
    decls: &ProjectDecls,
    at: BlockId,
    obj: VarId,
    attr: &str,
) -> Vec<String> {
    let Some(owners) = defined_in(shape, at, obj).and_then(|kind| global_named(tcx, kind)) else {
        return Vec::new();
    };
    (owners.named().iter())
        .flat_map(|owner| {
            let name = format!("{owner}.{attr}");
            let named = decls.object_or_paths(&name, tcx.asker());
            (named.on_paths)
                .unwrap_or(Ty::Ref(named.object))
                .named()
                .to_vec()
        })
        .collect()
}

/// The instruction computing `v` in block `at`.
fn defined_in<'f>(shape: &FnShape<'f>, at: BlockId, v: VarId) -> Option<&'f InstKind> {
    (shape.defining(v)).and_then(|(b, i)| (b == at).then_some(&i.kind))
}

/// What a load of a module-level name names: one of several objects for a name bound on
/// several paths.
fn global_named(tcx: &TypeCtx<'_>, kind: &InstKind) -> Option<Ty> {
    match kind {
        InstKind::LoadGlobal { name, .. } | InstKind::LoadName { name, .. } => {
            Some(tcx.global(name))
        }
        _ => None,
    }
}

/// The exit block of a `with` statement ([`with_exit`]): an exception its body raises goes
/// there first. Python calls the context managers' `__exit__` in it, the innermost first, and
/// one that returns a true value suppresses the exception: the block then runs on into the code
/// after the statement. An exception no manager suppresses goes on to [`Self::onward`].
pub struct WithExit<'f> {
    /// The `ExitWith` instructions the block starts with, in the order Python runs them.
    exits: &'f [Inst],
    /// The handler block an exception the managers let through is raised into: the exit
    /// block's own, `None` when the exception leaves the function.
    pub onward: Option<BlockId>,
}

impl WithExit<'_> {
    /// The classes each `contextlib.suppress(...)` manager of the statement takes, each by the
    /// fqns its name holds on the paths the module may take ([`classes_named`]), one list per
    /// manager: none for a class heki cannot name, and for every argument from a `*` one on.
    /// Python tests the exception against them as an `except` clause of those classes would, a
    /// tuple of classes included. The other managers are taken to let it through.
    pub fn suppressed(
        &self,
        shape: &FnShape<'_>,
        tcx: &TypeCtx<'_>,
        decls: &ProjectDecls,
    ) -> Vec<Vec<Vec<String>>> {
        let suppress = |mgr: VarId| {
            let (at, made) = shape.defining(mgr)?;
            let (callee, args, star_from) = match &made.kind {
                InstKind::Call {
                    callee_var: Some(callee),
                    args,
                    star_from,
                    ..
                } => (class_named(shape, tcx, decls, at, *callee), args, star_from),
                InstKind::MethodCall {
                    recv,
                    method,
                    args,
                    star_from,
                    ..
                } => (
                    one_named(member_named(shape, tcx, decls, at, *recv, method)),
                    args,
                    star_from,
                ),
                _ => return None,
            };
            (callee.as_deref() == Some("contextlib.suppress")).then(|| {
                let known = star_from.map_or(args.len(), usize::from);
                let named = |class: VarId| classes_named(shape, tcx, decls, at, class);
                (args.iter().enumerate())
                    .flat_map(|(i, &arg)| match defined_in(shape, at, arg) {
                        _ if i >= known => vec![Vec::new()],
                        Some(InstKind::AllocBuiltin {
                            kind: BuiltinKind::Tuple,
                            elems,
                            ..
                        }) => elems.iter().map(|&class| named(class)).collect(),
                        _ => vec![named(arg)],
                    })
                    .collect()
            })
        };
        (self.exits.iter().filter_map(exited))
            .filter_map(suppress)
            .collect()
    }
}

/// The context manager whose `__exit__` the instruction calls, when it is an `ExitWith`.
fn exited(inst: &Inst) -> Option<VarId> {
    match inst.kind {
        InstKind::ExitWith { mgr, .. } => Some(mgr),
        _ => None,
    }
}

/// Block `b` as the exit block of a `with` statement, `None` for any other block.
pub fn with_exit<'f>(shape: &FnShape<'f>, b: BlockId) -> Option<WithExit<'f>> {
    let block = shape.f.block(b);
    let managers = block.insts.iter().map_while(exited).count();
    (managers > 0).then(|| WithExit {
        exits: &block.insts[..managers],
        onward: block.exc_target,
    })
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
