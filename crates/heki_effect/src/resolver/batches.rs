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
    BasicBlock, BuiltinKind, ConstLiteral, FnIndex, FunctionId, Inst, InstKind, IrFunction,
    ItemOrigins, ItemSource, ModuleIr, NaturalLoop, Terminator, UnaryOpKind, VarId,
    comprehension_id,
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
    /// [`super::ReturnFact::batches`] of the definition: each `yield` gives a slice of a batch
    /// ([`Self::slices`]), or each `return` a list or a generator expression of them, or the
    /// batches of a library call, all of one size. Any other form gives no fact.
    pub(super) fn read(&self) -> Option<Batches> {
        let budget = Budget::of_function("resolver::batches", self.f);
        let mut sizes = Vec::new();
        if is_generator_function(self.f, self.decls) {
            sizes = self.slices(&budget, self.f.id, None)?;
        } else {
            let returned = returned_values(self.decls, self.f)?;
            for (g, value) in returned.into_iter().flat_map(|v| self.collected(v)) {
                let ix = self.origins.index(g);
                let root = ix.shape.copy_root(value);
                let inst = ix.shape.inst(root)?;
                match &inst.kind {
                    InstKind::MakeGenExpr { func_id, .. } => {
                        sizes.extend(self.slices(&budget, (*func_id)?, None)?);
                    }
                    InstKind::AllocBuiltin {
                        kind: BuiltinKind::List,
                        elems,
                        ..
                    } if elems.is_empty() => sizes.extend(self.slices(&budget, g, Some(root))?),
                    _ => {
                        let callee = self.imported_callee(&ix, inst)?;
                        let size = batch_size(&callee, inst, |v| ix.fixed_int(v))?;
                        sizes.push(self.size_param(g, size));
                    }
                }
            }
        }
        let (size, rest) = sizes.split_first()?;
        rest.iter()
            .all(|s| s == size)
            .then_some(Batches { size: *size })
    }

    /// `value` of the definition, or what a comprehension with a function of its own (before
    /// Python 3.12) gives for it.
    fn collected(&self, value: VarId) -> Vec<(FunctionId, VarId)> {
        let shape = &self.origins.index(self.f.id).shape;
        let own = match shape.inst(shape.copy_root(value)).map(|i| &i.kind) {
            Some(InstKind::Call {
                callee_var, callee, ..
            }) => comprehension_id(*callee_var, callee).map(FunctionId),
            _ => None,
        };
        let Some(own) = own else {
            return vec![(self.f.id, value)];
        };
        let returned = |b: &BasicBlock| match b.terminator {
            Terminator::Return(value) => Some((own, value?)),
            _ => None,
        };
        (self.ir.function(own).blocks.iter())
            .filter_map(returned)
            .collect()
    }

    /// The sizes of the batches the function `g` yields, or appends to `list`, which it does
    /// nothing else to: each a slice cut where the loop around it steps through a `range` with a
    /// step, or yielded as [`Self::taken`] says. `None` when it gives anything else.
    fn slices(
        &self,
        budget: &Budget,
        g: FunctionId,
        list: Option<VarId>,
    ) -> Option<Vec<Option<(u8, bool)>>> {
        let ix = self.origins.index(g);
        let sources = |v| match self.origins.bounds_of(budget, g, v) {
            Answer::Known(sources) => Some(sources),
            _ => None,
        };
        if let Some(list) = list {
            sources(list)?;
        }
        let mut sizes = Vec::new();
        for block in &ix.f.blocks {
            for inst in &block.insts {
                let item = match (&inst.kind, list) {
                    (InstKind::Yield { value, .. }, None) => (*value)?,
                    (InstKind::YieldFrom { .. }, None) => return None,
                    (
                        InstKind::MethodCall {
                            recv, method, args, ..
                        },
                        Some(list),
                    ) if ix.shape.copy_root(*recv) == list => {
                        *args.first().filter(|_| method == "append")?
                    }
                    _ => continue,
                };
                let batch = ix.shape.copy_root(item);
                let around = ix.shape.innermost(block.id)?;
                let made = &ix.shape.inst(batch)?.kind;
                if !matches!(made, InstKind::SubscriptLoad { is_slice: true, .. }) {
                    let size = self.taken(&ix, batch, around).filter(|_| list.is_none())?;
                    sizes.push(self.size_param(g, size));
                    continue;
                }
                for o in sources(ix.loop_iterable(around)?)? {
                    let ItemSource::Call { block, index } = o.source else {
                        return None;
                    };
                    let range = &self.ir.function(o.function).block(block).insts[index as usize];
                    let step = self.origins.batch_step(o.function, range)?;
                    sizes.push(self.size_param(o.function, step));
                }
            }
        }
        Some(sizes)
    }

    /// The size `n` of `batch`, a list or a tuple of `islice(items, n)`, where the loop `lp` takes
    /// each from the same `items` and ends on an empty one.
    fn taken(&self, ix: &FnIndex<'_>, batch: VarId, lp: &NaturalLoop) -> Option<VarId> {
        let shape = &ix.shape;
        let InstKind::Call { callee, args, .. } = &shape.inst(batch)?.kind else {
            return None;
        };
        let copied = (args.first()).filter(|_| matches!(callee.as_str(), "list" | "tuple"))?;
        let cut = shape.inst(shape.copy_root(*copied))?;
        let [items, size] = *call_operands(&cut.kind)?.1 else {
            return None;
        };
        let made_inside =
            (shape.defining(shape.copy_root(items))).is_some_and(|(b, _)| shape.in_body(lp, b));
        let ends = (ix.f.blocks.iter().filter(|b| shape.in_body(lp, b.id))).any(|b| {
            let Terminator::Branch {
                cond,
                then_bb,
                else_bb,
            } = b.terminator
            else {
                return false;
            };
            let (test, empty) = match shape.inst(shape.copy_root(cond)).map(|i| &i.kind) {
                Some(InstKind::UnaryOp {
                    op: UnaryOpKind::Not,
                    operand,
                    ..
                }) => (*operand, then_bb),
                _ => (cond, else_bb),
            };
            shape.copy_root(test) == batch && shape.repeats(lp, empty) == Answer::Known(false)
        });
        (self.imported_callee(ix, cut)? == "itertools.islice"
            && ends
            && !made_inside
            && !ix.fixed_int(size).is_some_and(is_one))
        .then_some(size)
    }

    /// The import the call `inst` calls (`batched(...)`, `itertools.batched(...)`).
    fn imported_callee(&self, ix: &FnIndex<'_>, inst: &Inst) -> Option<String> {
        let global = |v: VarId| match &ix.shape.inst(ix.shape.copy_root(v))?.kind {
            InstKind::LoadGlobal { name, .. } => self.decls.fixed_import(name),
            _ => None,
        };
        match &inst.kind {
            InstKind::Call { callee_var, .. } => global((*callee_var)?).cloned(),
            InstKind::MethodCall { recv, method, .. } => {
                Some(format!("{}.{method}", global(*recv)?))
            }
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
