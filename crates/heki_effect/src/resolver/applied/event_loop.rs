//! Where a decorator runs the body of the coroutine function it is handed: on the thread of an
//! event loop, or on a worker's (`loop.run_in_executor(None, lambda: asyncio.run(fn()))`).

use self::Holds::{Coroutine, Function, Runner};
use super::{Known, TypeCtx, call_operands, callee, decorator_value};
use crate::ThroughDecorators::{self, RunsOnLoop, RunsOnWorker};
use crate::consumption::resolve_inst;
use crate::decorators::REGISTERS;
use crate::resolver::{BoundArg, Callee, Chase, InstReach, Val, bound_arg, forwarded::Cells};
use heki_ir::walk::{Budget, FnShape, Use, Visit, reach};
use heki_ir::{FunctionId, FunctionKind, InstKind, IrFunction, Terminator, VarId};
use std::sync::Arc;

/// What a value is that comes from the function a decorator is handed.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Holds {
    /// A function whose calls give an awaitable that runs the body.
    Function,
    /// A function whose calls run the body, on the caller's thread.
    Runner,
    /// An awaitable that runs the body.
    Coroutine,
}

type Node = (FunctionId, VarId, Holds);
type Runs = Option<ThroughDecorators>;

impl<'a> TypeCtx<'a> {
    /// Where the body of `f` runs under its decorators, when it is a coroutine function.
    pub(super) fn coroutine_runs(&self, f: &IrFunction) -> Runs {
        // A conditional decorator is several ones here.
        let one_each = self.applied(f).len() == f.decorators.len();
        let is_async = matches!(f.kind, FunctionKind::Async | FunctionKind::AsyncGenerator);
        let holder = f.enclosing.filter(|_| one_each && is_async)?;
        let scope = FnShape::new(self.ir.function(holder));
        let mut scopes = self.applied.get()?.1.borrow_mut();
        let types = (scopes.entry(holder)).or_insert_with(|| self.infer_types(scope.f));
        // The innermost is handed the function itself.
        for (at, d) in self.applied(f).iter().enumerate().rev() {
            let row = (d.as_ref()).is_some_and(|d| matches!(d.known, Some(Known::Library(..))));
            let value = decorator_value(self.ir, f, at)?;
            let (of, member) = callee(&scope.inst(value)?.kind).unwrap_or((value, None));
            let (recv, value) = (types.seen_val(of), types.seen_val(value));
            let (recv, value) = (recv.as_ref(), value.as_ref());
            if row || member.is_some_and(|m| self.registers(recv, m)) {
                continue;
            }
            let applied = self.resolve_call(value);
            let gives = |m| self.runs_alone(recv, m, &self.resolve_method(recv, m));
            if !member.is_none_or(gives) || !self.runs_alone(value, "__call__", &applied) {
                return None;
            }
            let (keys, bound) = applied.into_project()?;
            let key = keys.first().filter(|_| keys.len() == 1)?;
            let itself = Some((bound.into(), None));
            if self.project.function_decl(key)?.returns_param != itself
                && self.project.wrapper(&key.fqn())?.coroutine? == RunsOnWorker
            {
                return Some(RunsOnWorker);
            }
        }
        Some(RunsOnLoop)
    }

    /// Whether `method` of `recv` is that of a library class of [`REGISTERS`].
    fn registers(&self, recv: Option<&Val>, method: &str) -> bool {
        let project = self.project;
        let listed = |c: &str| (REGISTERS.split_whitespace().any(|l| l == c)).then_some(());
        let along = |mro: &Arc<[String]>| {
            !project.hooks_attribute_reads(mro)
                && project.row_along(mro, method, listed, |_| None).is_some()
        };
        let paths = |c: &str| project.mros_on_paths(c, Chase::Reexports);
        recv.is_some_and(|v| self.on_every_class(v, |c| paths(c).all().iter().all(along)))
    }

    /// Whether calling `method` on `recv` runs nothing but `callee`, also on a subclass.
    fn runs_alone(&self, recv: Option<&Val>, method: &str, callee: &Callee) -> bool {
        let (project, kb, asker) = (self.project, self.kb, self.asker());
        let on = |c: &str| project.exact_targets_complete(c, method, callee, kb, asker);
        match recv {
            Some(recv @ Val::Inst(..)) => self.on_every_class(recv, on),
            _ if method == "__call__" => self.call_targets_complete(recv, callee),
            _ => self.method_targets_complete(recv, method, callee),
        }
    }

    /// Whether `each` holds for every class of the project the object `recv` may be of, but those
    /// made with a value as a base: one of them anywhere would open every decorator.
    fn on_every_class(&self, recv: &Val, each: impl Fn(&str) -> bool) -> bool {
        let known = !self.of_unknown_construction(Some(recv));
        match recv {
            Val::Inst(class, InstReach::Exact) => known && each(class),
            Val::Inst(class, InstReach::Subclasses(out)) => {
                known && (self.project).every_instance_class(class, out, self.asker(), each)
            }
            _ => false,
        }
    }

    /// Where `d` runs a coroutine function it decorates and hands to the functions it defines.
    pub(super) fn runs_given(&self, d: &'a IrFunction, cells: &mut Cells<'a>) -> Runs {
        let first = usize::from(d.owner_class_qualname.is_some());
        let handed = (d.params.get(first)).filter(|p| d.captured_vars.contains(&p.name))?;
        let nested = |g: &IrFunction| self.ir.enclosing_functions(g).any(|o| o.id == d.id);
        let functions = self.ir.functions[d.id.0 as usize..].iter();
        let family = functions.take_while(|g| g.id == d.id || nested(g));
        let family: Vec<_> = family.map(FnShape::new).collect();
        let budget = Budget::of_functions("resolver::event_loop", family.iter().map(|s| s.f));
        let mut uses = Uses {
            cx: self,
            cells,
            family,
            runs: None,
        };
        let mut known = true;
        let walked = reach(
            &budget,
            [(d.id, handed.var, Function)],
            |node, out| known &= uses.goes_to(node, out).is_some(),
            |_| Visit::<()>::Expand,
        );
        uses.runs.filter(|_| known && !walked.is_open())
    }
}

/// The uses of the function a decorator is handed.
struct Uses<'u, 'a> {
    cx: &'u TypeCtx<'a>,
    cells: &'u mut Cells<'a>,
    /// The decorator, then the functions nested in it.
    family: Vec<FnShape<'a>>,
    runs: Runs,
}

impl Uses<'_, '_> {
    /// Where a value goes in one step, `None` at a use heki does not know.
    fn goes_to(&mut self, (id, v, holds): Node, out: &mut Vec<Node>) -> Option<()> {
        let f = self.cx.ir.function(id);
        let name = f.var_name(v);
        let captures = |o: &&IrFunction| o.captured_vars.iter().any(|c| Some(&**c) == name);
        let shape = self.family.iter().find(|s| s.f.id == id)?;
        for r in shape.readers(v).to_vec() {
            match r {
                Use::Phi(b, i) => out.push((id, f.block(b).phis[i as usize].dst, holds)),
                Use::Inst(b, i) => match &f.block(b).insts[i as usize].kind {
                    // The function made reads the variable below; a default it does not capture.
                    InstKind::MakeClosure { .. } if captures(&f) => {}
                    kind => self.via((id, v, holds), kind, out)?,
                },
                Use::Terminator(b) if !matches!(f.block(b).terminator, Terminator::Return(_)) => {}
                Use::Terminator(_) if holds == Coroutine => self.runs_in(id, Function, out)?,
                // What the decorator gives is called where the function would be.
                Use::Terminator(_) if id == self.family[0].f.id => self.run(RunsOnLoop)?,
                Use::Terminator(_) => return None,
            }
        }
        for g in (self.family.iter().map(|s| s.f)).filter(|_| captures(&f)) {
            let holder = self.cx.ir.enclosing_functions(g).find(captures);
            for inst in g.blocks.iter().flat_map(|b| &b.insts) {
                if let InstKind::LoadDeref { dst, name: read } = &inst.kind
                    && Some(&**read) == name
                    && holder.is_some_and(|o| o.id == id)
                {
                    self.cells.binding(g, read).filter(|found| found.0 == v)?;
                    out.push((g.id, *dst, holds));
                }
            }
        }
        Some(())
    }

    /// [`Self::goes_to`] through the instruction `kind`, which reads the value.
    fn via(&mut self, (id, v, holds): Node, kind: &InstKind, out: &mut Vec<Node>) -> Option<()> {
        let called = |by| callee(kind) == Some((v, None)) && holds == by;
        match kind {
            InstKind::Copy { dst, .. } => out.push((id, *dst, holds)),
            InstKind::Await { .. } => self.runs_in(id, Function, out)?,
            InstKind::AttrLoad { .. } if holds != Coroutine => {}
            InstKind::AttrStore { value, .. } if *value != v => {}
            InstKind::Call { dst, .. } if called(Function) => out.push((id, *dst, Coroutine)),
            _ if called(Runner) => self.runs_in(id, Runner, out)?,
            _ => self.taken((id, v, holds), kind, out)?,
        }
        Some(())
    }

    /// [`Self::goes_to`] through the call `kind`, which is handed the value.
    fn taken(&mut self, (id, v, holds): Node, kind: &InstKind, out: &mut Vec<Node>) -> Option<()> {
        let (cx, kb) = (self.cx, self.cx.kb);
        let (_, args, kwargs, star) = call_operands(kind)?;
        let Callee::External(symbol) = resolve_inst(cx, &cx.infer(cx.ir.function(id)), kind) else {
            return None;
        };
        let worker = kb.lookup(&symbol).and_then(|entry| {
            let offloads = entry.offloads_blocking_arg.is_some();
            (kb.unawaited_callable(entry)).filter(|row| offloads || row.runs_on.is_some())
        });
        let called = worker.map(|r| bound_arg(args, kwargs, star, (r.arg, r.param.as_deref())));
        match (&*symbol, holds) {
            // They only read what they are handed.
            ("asyncio.iscoroutinefunction" | "functools.wraps" | "builtins.isinstance", _) => {}
            (looks, _) if looks.starts_with("inspect.") => {}
            // The worker makes a coroutine, which runs none of the body there.
            (_, Function) if called == Some(BoundArg::Var(v)) => {}
            (_, Runner) if called == Some(BoundArg::Var(v)) => self.run(RunsOnWorker)?,
            ("asyncio.run_coroutine_threadsafe", Coroutine) => self.run(RunsOnLoop)?,
            (runs, Coroutine) if runs.starts_with("asyncio.") && called.is_none() => {
                self.runs_in(id, Runner, out)?;
            }
            _ => return None,
        }
        Some(())
    }

    /// The calls of the function `id` run the body, as `holds` says of a plain `def`: goes on with
    /// its values where it is defined.
    fn runs_in(&mut self, id: FunctionId, holds: Holds, out: &mut Vec<Node>) -> Option<()> {
        let f = self.cx.ir.function(id);
        let maker = (f.enclosing).filter(|_| self.cx.all_keep(f, |row| row.keeps_call))?;
        let of_a_def = (f.kind == FunctionKind::Sync).then_some(holds);
        for inst in (self.cx.ir.function(maker).blocks.iter()).flat_map(|b| &b.insts) {
            if let InstKind::MakeClosure { dst, func_id, .. } = inst.kind
                && func_id == Some(id)
            {
                out.push((maker, dst, of_a_def.unwrap_or(Function)));
            }
        }
        Some(())
    }

    /// A run of the body, `None` when another one is elsewhere.
    fn run(&mut self, at: ThroughDecorators) -> Option<()> {
        (*self.runs.get_or_insert(at) == at).then_some(())
    }
}
