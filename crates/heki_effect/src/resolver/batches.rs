//! The project functions that cut their input into batches (`def chunked(xs, n)`): each item a
//! call gives stands for several items of the data ([`super::ReturnFact::batches`]), as the items of a
//! `range` with a step do where a loop steps through one itself. Pass 1 records the fact, and a
//! rule asks it of a call ([`TypeCtx::gives_batches`]).

use super::binding::own_param;
use super::returns::returned_values;
use super::{ModuleDecls, TypeCtx, is_generator_function};
use crate::FuncKey;
use crate::fs_paths::call_operands;
use crate::infer::Passed;
use heki_ir::walk::{Answer, Budget};
use heki_ir::{
    ConstLiteral, FnIndex, FunctionId, Inst, InstKind, IrFunction, ItemOrigin, ItemOrigins,
    ItemSource, ModuleIr, VarId,
};
use serde::{Deserialize, Serialize};

/// The library calls whose items are batches of the items they are passed, `n` in each.
const BATCHING_CALLS: &[&str] = &[
    "itertools.batched",
    "more_itertools.batched",
    "more_itertools.chunked",
    "more_itertools.chunked_even",
    "more_itertools.ichunked",
    "more_itertools.sliced",
];

/// Each item every definition of a function gives is a batch of its input.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Batches {
    /// The parameter that is the size of a batch, by position, and whether it defaults to 1: a
    /// call passing 1 gets the items one by one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<(u8, bool)>,
}

/// The size of the batches the call `inst` of the library function `symbol` gives, unless
/// `fixed_int`, the integers the calling function fixes, says they hold one item each.
pub fn batch_size(
    symbol: &str,
    inst: &Inst,
    fixed_int: impl Fn(VarId) -> Option<i64>,
) -> Option<VarId> {
    let (_, args, kwargs, star_from) = call_operands(&inst.kind)?;
    let size = Passed::new(args, kwargs, star_from).bound_argument(1, |name| name == "n")?;
    (BATCHING_CALLS.contains(&symbol) && !fixed_int(size).is_some_and(is_one)).then_some(size)
}

/// A step or a size with which the items come one by one.
fn is_one(n: i64) -> bool {
    matches!(n, 1 | -1)
}

/// What one definition gives, read with the origins of the items its module's functions return.
pub(super) struct Batching<'r, 'i> {
    pub f: &'i IrFunction,
    pub ir: &'i ModuleIr,
    pub decls: &'r ModuleDecls,
    pub origins: &'r ItemOrigins<'i>,
}

impl Batching<'_, '_> {
    /// [`super::ReturnFact::batches`] of the definition: each returned value steps through batches, or
    /// each `yield` gives one, all of one size. A single item (`yield xs[0]`, `[xs[i] for i in
    /// range(0, len(xs), n)]`) or the items of a batch (`yield from xs[i : i + n]`) give no fact.
    pub(super) fn read(&self) -> Option<Batches> {
        let budget = Budget::of_function("resolver::batches", self.f);
        let ix = self.origins.index(self.f.id);
        let mut sizes = Vec::new();
        if is_generator_function(self.f, self.decls) {
            for block in &self.f.blocks {
                for inst in &block.insts {
                    match &inst.kind {
                        InstKind::Yield { value, .. } => {
                            let inst = copied(&ix, (*value)?)?;
                            let around = ix.shape.innermost(block.id).filter(|_| is_cut(inst));
                            match around.and_then(|lp| ix.loop_iterable(lp)) {
                                Some(items) => sizes.extend(self.steps_through(&budget, items)?),
                                None => sizes.push(self.takes_several(&ix, inst)?),
                            }
                        }
                        InstKind::YieldFrom { value, .. } => {
                            sizes.extend(self.steps_through(&budget, *value)?);
                        }
                        _ => {}
                    }
                }
            }
        } else {
            for value in returned_values(self.decls, self.f)? {
                let by = match copied(&ix, value).map(|i| &i.kind) {
                    Some(InstKind::MakeGenExpr { func_id, .. }) => (*func_id)?,
                    _ => self.f.id,
                };
                if !self.gathers_cuts(by) {
                    return None;
                }
                sizes.extend(self.steps_through(&budget, value)?);
            }
        }
        let (size, rest) = sizes.split_first()?;
        rest.iter()
            .all(|s| s == size)
            .then_some(Batches { size: *size })
    }

    /// Whether each item the function `g` appends to a list, as a list comprehension does, or a
    /// generator expression gives is a batch where the loop around it steps through batches.
    fn gathers_cuts(&self, g: FunctionId) -> bool {
        let ix = self.origins.index(g);
        let mut insts = ix.f.blocks.iter().flat_map(|b| &b.insts);
        insts.all(|inst| {
            let item = match &inst.kind {
                InstKind::Yield { value, .. } => *value,
                InstKind::MethodCall { method, args, .. } if method == "append" => {
                    args.first().copied()
                }
                _ => return true,
            };
            item.and_then(|v| copied(&ix, v)).is_some_and(is_cut)
        })
    }

    /// The sizes of the batches a loop over `items` steps through, when each of its items is one.
    fn steps_through(&self, budget: &Budget, items: VarId) -> Option<Vec<Option<(u8, bool)>>> {
        let Answer::Known(sources) = self.origins.bounds_of(budget, self.f.id, items) else {
            return None;
        };
        sources.iter().map(|o| self.source_size(o)).collect()
    }

    /// The size of the batches `source` gives: a `range` with a step, or a library call.
    fn source_size(&self, source: &ItemOrigin) -> Option<Option<(u8, bool)>> {
        let ItemSource::Call { block, index } = source.source else {
            return None;
        };
        let g = self.ir.function(source.function);
        let inst = &g.block(block).insts[index as usize];
        if let Some(step) = self.origins.batch_step(g.id, inst) {
            return Some(self.size_param(g.id, step));
        }
        let ix = self.origins.index(g.id);
        let (callee, _) = self.imported_call(&ix, inst)?;
        let size = batch_size(&callee, inst, |v| ix.fixed_int(v))?;
        Some(self.size_param(g.id, size))
    }

    /// The size of the batch `inst` gives: `islice(items, n)` with another `n` than 1.
    fn takes_several(&self, ix: &FnIndex<'_>, inst: &Inst) -> Option<Option<(u8, bool)>> {
        let (callee, args) = self.imported_call(ix, inst)?;
        let [_, size] = *args else {
            return None;
        };
        (callee == "itertools.islice" && !ix.fixed_int(size).is_some_and(is_one))
            .then(|| self.size_param(self.f.id, size))
    }

    /// The import the call `inst` calls (`islice(...)`, `itertools.islice(...)`), and its
    /// positional arguments.
    fn imported_call<'c>(&self, ix: &FnIndex<'_>, inst: &'c Inst) -> Option<(String, &'c [VarId])> {
        let global = |v: VarId| match &ix.shape.inst(ix.shape.copy_root(v))?.kind {
            InstKind::LoadGlobal { name, .. } => self.decls.fixed_import(name),
            _ => None,
        };
        match &inst.kind {
            InstKind::Call {
                callee_var, args, ..
            } => Some((global((*callee_var)?)?.clone(), args)),
            InstKind::MethodCall {
                recv, method, args, ..
            } => Some((format!("{}.{method}", global(*recv)?), args)),
            _ => None,
        }
    }

    /// The parameter of the definition `size`, a value of the function `of`, holds as passed,
    /// and whether it defaults to 1.
    fn size_param(&self, of: FunctionId, size: VarId) -> Option<(u8, bool)> {
        let root = self.origins.index(of).shape.copy_root(size);
        let at = own_param(self.f, root).filter(|_| of == self.f.id)?;
        let default = self.f.params[usize::from(at)].default.as_ref();
        Some((
            at,
            matches!(default, Some(ConstLiteral::Int(n)) if is_one(*n)),
        ))
    }
}

/// Whether `inst` gives a slice, or the item of a loop.
fn is_cut(inst: &Inst) -> bool {
    matches!(
        inst.kind,
        InstKind::SubscriptLoad { is_slice: true, .. } | InstKind::IterNext { .. }
    )
}

/// What makes `value`, or the value a list or tuple of its items copies (`while chunk :=
/// list(islice(items, n))`).
fn copied<'i>(ix: &FnIndex<'i>, value: VarId) -> Option<&'i Inst> {
    let made = |v: VarId| ix.shape.inst(ix.shape.copy_root(v));
    match &made(value)?.kind {
        InstKind::Call { callee, args, .. } if matches!(callee.as_str(), "list" | "tuple") => {
            made(*args.first()?)
        }
        _ => made(value),
    }
}

impl TypeCtx<'_> {
    /// Whether each item the call `inst` of one of the project functions `keys` gives is a batch
    /// ([`Batches`]) of more than one item. `binds_recv` when the call binds a receiver, and
    /// `fixed_int` gives the integers the calling function fixes.
    pub fn gives_batches(
        &self,
        (keys, binds_recv): (&[FuncKey], bool),
        inst: &Inst,
        fixed_int: impl Fn(VarId) -> Option<i64>,
    ) -> bool {
        let several = |key: &FuncKey| {
            let (_, args, kwargs, star_from) = call_operands(&inst.kind)?;
            let passed = Passed::new(args, kwargs, star_from);
            let decl = self.project.function_decl(key)?;
            let batches = decl.returns.as_ref()?.batches?;
            let Some((param, defaults_to_one)) = batches.size else {
                return Some(true);
            };
            let param = usize::from(param);
            let bound = usize::from(binds_recv && !decl.is_staticmethod);
            let named = |name: &str| decl.keyword_param(name) == Some(param);
            Some(
                match passed.bound_argument(param.checked_sub(bound)?, named) {
                    Some(size) => !fixed_int(size).is_some_and(is_one),
                    None => !defaults_to_one,
                },
            )
        };
        !keys.is_empty() && keys.iter().all(|key| several(key) == Some(true))
    }
}
