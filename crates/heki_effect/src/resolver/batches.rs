//! The project functions that cut their input into batches (`def chunked(xs, n)`): each item a
//! call gives stands for several items of the data ([`super::ReturnFact::batches`]), as the items of a
//! `range` with a step do where a loop steps through one itself. Pass 1 records the fact, and a
//! rule asks it of a call ([`TypeCtx::gives_batches`]).

use super::binding::{Arguments, Bound, own_param};
use super::returns::returned_values;
use super::{ModuleDecls, TypeCtx, is_generator_function};
use crate::FuncKey;
use crate::fs_paths::call_operands;
use crate::infer::Passed;
use crate::lambdas::name_path;
use heki_ir::walk::{Answer, Budget};
use heki_ir::{
    BasicBlock, BinOpKind, BlockId, BuiltinKind, ConstLiteral, FnIndex, FunctionId, Inst, InstKind,
    IrFunction, ItemOrigins, ItemSource, ModuleIr, NaturalLoop, Terminator, UnaryOpKind, VarId,
    comprehension_id,
};
use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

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

/// The size of the batches the call `inst` of the library function `symbol` gives, `None` inside
/// where the call unpacks it, unless `fixed_int`, the integers the calling function fixes, says
/// they hold one item each.
pub fn batch_size(
    symbol: &str,
    inst: &Inst,
    fixed_int: impl Fn(VarId) -> Option<i64>,
) -> Option<Option<VarId>> {
    let (_, args, kwargs, star_from) = call_operands(&inst.kind)?;
    let size = Passed::new(args, kwargs, star_from).bound_argument(1, |name| name == "n");
    let one_each = size.and_then(fixed_int).is_some_and(is_one);
    (BATCHING_CALLS.contains(&symbol) && !one_each).then_some(size)
}

/// A step or a size with which the items come one by one.
fn is_one(n: i64) -> bool {
    matches!(n, 1 | -1)
}

/// What a function yields (under `None`) and appends to each list (under the root of its copies),
/// each in its block. An item is `None` where the function gives no single one.
type Given = FxHashMap<Option<VarId>, Vec<(BlockId, Option<VarId>)>>;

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
            sizes = self.slices(&budget, self.f.id, None, &self.given(self.f.id))?;
        } else {
            let returned: BTreeSet<(FunctionId, VarId)> = returned_values(self.decls, self.f)?
                .into_iter()
                .flat_map(|v| self.collected(v))
                .collect();
            let mut appended: FxHashMap<FunctionId, Given> = FxHashMap::default();
            for (g, root) in returned {
                let ix = self.origins.index(g);
                let inst = ix.shape.inst(root)?;
                match &inst.kind {
                    InstKind::MakeGenExpr { func_id, .. } => {
                        let g = (*func_id)?;
                        sizes.extend(self.slices(&budget, g, None, &self.given(g))?);
                    }
                    InstKind::AllocBuiltin {
                        kind: BuiltinKind::List,
                        elems,
                        ..
                    } if elems.is_empty() => {
                        let given = appended.entry(g).or_insert_with(|| self.given(g));
                        sizes.extend(self.slices(&budget, g, Some(root), given)?);
                    }
                    _ => {
                        let callee = self.imported_callee(&ix, inst)?;
                        let size = batch_size(&callee, inst, |v| ix.fixed_int(v))?;
                        sizes.push(size.and_then(|size| self.size_param(g, size)));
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
    /// Python 3.12) gives for it, each the root of its copies.
    fn collected(&self, value: VarId) -> Vec<(FunctionId, VarId)> {
        let shape = &self.origins.index(self.f.id).shape;
        let root = shape.copy_root(value);
        let own = match shape.inst(root).map(|i| &i.kind) {
            Some(InstKind::Call {
                callee_var, callee, ..
            }) => comprehension_id(*callee_var, callee).map(FunctionId),
            _ => None,
        };
        let Some(own) = own else {
            return vec![(self.f.id, root)];
        };
        let shape = &self.origins.index(own).shape;
        let returned = |b: &BasicBlock| match b.terminator {
            Terminator::Return(value) => Some((own, shape.copy_root(value?))),
            _ => None,
        };
        (self.ir.function(own).blocks.iter())
            .filter_map(returned)
            .collect()
    }

    fn given(&self, g: FunctionId) -> Given {
        let ix = self.origins.index(g);
        let mut given = Given::default();
        for block in &ix.f.blocks {
            for inst in &block.insts {
                let (to, item) = match &inst.kind {
                    InstKind::Yield { value, .. } => (None, *value),
                    InstKind::YieldFrom { .. } => (None, None),
                    InstKind::MethodCall {
                        recv, method, args, ..
                    } => (
                        Some(ix.shape.copy_root(*recv)),
                        args.first().copied().filter(|_| method == "append"),
                    ),
                    _ => continue,
                };
                given.entry(to).or_default().push((block.id, item));
            }
        }
        given
    }

    /// The sizes of the batches among what `given` says the function `g` yields, or appends to
    /// `list`, which it does nothing else to: each cut as [`Self::cut`] says, or yielded as
    /// [`Self::taken`] says. `None` when it gives anything else.
    fn slices(
        &self,
        budget: &Budget,
        g: FunctionId,
        list: Option<VarId>,
        given: &Given,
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
        for (block, item) in given.get(&list).into_iter().flatten() {
            let batch = ix.shape.copy_root((*item)?);
            let around = ix.shape.innermost(*block)?;
            let Some(step) = self.cut(&ix, batch, around) else {
                let size = self.taken(&ix, batch, around).filter(|_| list.is_none())?;
                sizes.push(self.size_param(g, size));
                continue;
            };
            for o in sources(ix.loop_iterable(around)?)? {
                let ItemSource::Call { block, index } = o.source else {
                    return None;
                };
                let range = &self.ir.function(o.function).block(block).insts[index as usize];
                let size = self.origins.batch_step(o.function, range)?;
                if !self.same((g, step), (o.function, size)) {
                    return None;
                }
                sizes.push(self.size_param(o.function, size));
            }
        }
        Some(sizes)
    }

    /// `n` of `batch`, a slice `xs[i : i + n]` or `xs[i : min(i + n, len(xs))]` where `i` is the
    /// variable of the loop `lp` and `xs` no item of another collection.
    fn cut(&self, ix: &FnIndex<'_>, batch: VarId, lp: &NaturalLoop) -> Option<VarId> {
        let shape = &ix.shape;
        let made = |v| Some(&shape.inst(shape.copy_root(v))?.kind);
        let InstKind::SubscriptLoad {
            obj: xs,
            index,
            is_slice: true,
            ..
        } = made(batch)?
        else {
            return None;
        };
        let [lower, upper, step] = *made(*index)?.operands().first_chunk::<3>()?;
        let is_item = |v| match ix.f.block(lp.header).insts.first().map(|i| &i.kind) {
            Some(InstKind::IterNext { dst, .. }) => *dst == shape.copy_root(v),
            _ => false,
        };
        let builtin = |v, name| match made(v)? {
            InstKind::Call {
                callee_var,
                callee,
                args,
                ..
            } => (ix.builtin(*callee_var, callee) == Some(name)).then_some(&args[..]),
            _ => None,
        };
        let is_len = |v| matches!(builtin(v, "len"), Some([of]) if self.same((ix.f.id, *of), (ix.f.id, *xs)));
        let end = match builtin(upper, "min") {
            Some([end, len] | [len, end]) if is_len(*len) => *end,
            _ => upper,
        };
        let InstKind::BinOp {
            op: BinOpKind::Add,
            lhs,
            rhs,
            ..
        } = made(end)?
        else {
            return None;
        };
        let part = matches!(
            made(*xs),
            Some(
                InstKind::IterNext { .. }
                    | InstKind::SubscriptLoad {
                        is_slice: false,
                        ..
                    }
            )
        );
        let whole = matches!(
            made(step)?,
            InstKind::Const {
                literal: ConstLiteral::None,
                ..
            }
        );
        let size = if is_item(*lhs) { rhs } else { lhs };
        (is_item(lower) && (is_item(*lhs) || is_item(*rhs)) && whole && !part).then_some(*size)
    }

    /// Whether the value `a` of one function and `b` of another, or of the same, are one: a
    /// variable, a name both load, an attribute of one, or an integer the code fixes.
    fn same(&self, (f, a): (FunctionId, VarId), (g, b): (FunctionId, VarId)) -> bool {
        let (x, y) = (self.origins.index(f), self.origins.index(g));
        let fixed = x.fixed_int(a);
        if fixed.is_some() && fixed == y.fixed_int(b) {
            return true;
        }
        let read = |ix: &FnIndex<'_>, v: VarId| {
            let (value, attrs) = name_path(&ix.shape, v)?;
            let root = ix.shape.copy_root(value);
            let name = match ix.shape.inst(root).map(|i| &i.kind) {
                Some(
                    InstKind::LoadGlobal { name, .. }
                    | InstKind::LoadDeref { name, .. }
                    | InstKind::LoadCell { name, .. },
                ) => Ok(name.clone()),
                _ if f == g => Err(root),
                _ => Ok((ix.f.var_name(value).or_else(|| ix.f.var_name(root)))?.to_owned()),
            };
            Some((name, attrs.join(".")))
        };
        let (a, b) = (read(&x, a), read(&y, b));
        a.is_some() && a == b
    }

    /// The size `n` of `batch`, a list or a tuple of `islice(items, n)`, where the loop `lp` takes
    /// each from the same `items` and ends on an empty one.
    fn taken(&self, ix: &FnIndex<'_>, batch: VarId, lp: &NaturalLoop) -> Option<VarId> {
        let shape = &ix.shape;
        let InstKind::Call {
            callee_var,
            callee,
            args,
            ..
        } = &shape.inst(batch)?.kind
        else {
            return None;
        };
        let copies = matches!(ix.builtin(*callee_var, callee), Some("list" | "tuple"));
        let copied = args.first().filter(|_| copies)?;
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
            let decl = self.project.function_decl(key)?;
            let batches = decl.returns.as_ref()?.batches?;
            let Some((param, defaults_to_one)) = batches.size else {
                return Some(true);
            };
            let call = Arguments {
                positional: star_from.map_or(args.len(), usize::from),
                first: u8::from(binds_recv && !decl.is_staticmethod),
                keywords: kwargs,
                unpacked: star_from.is_some() || kwargs.iter().any(|(k, _)| k.is_none()),
            };
            let passed = match call.bound(decl, param) {
                Bound::Position(at) => args[at],
                Bound::Keyword(at) => kwargs[at].1,
                Bound::Unbound => return Some(!defaults_to_one),
                Bound::Unpacked | Bound::Twice => return Some(true),
            };
            Some(!fixed_int(passed).is_some_and(is_one))
        };
        !keys.is_empty() && keys.iter().all(|key| several(key) == Some(true))
    }
}
