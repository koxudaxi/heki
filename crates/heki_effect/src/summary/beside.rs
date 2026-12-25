//! The local facts of a function that are kept beside its summary ([`crate::beside`]).

use super::{Extractor, func_qualname, inspecting_builtin};
use crate::beside::LocalBeside;
use crate::relation_reads::{self, Finder, ProjectCall};
use crate::{Callee, FuncKey, Val, fresh};
use heki_ir::walk::Def;
use heki_ir::{BlockId, FunctionId, InstKind, VarId, comprehension_id};

impl Extractor<'_> {
    pub(super) fn beside(&self) -> LocalBeside {
        LocalBeside {
            fresh: (self.opt_in.fresh_returns)
                .then(|| self.fresh_return())
                .flatten(),
            relations: (self.opt_in.relation_reads)
                .then(|| self.relation_reads())
                .flatten(),
        }
    }

    /// The local fact of [`crate::OptInTables::fresh_returns`] of the visited function, from
    /// the callees its calls and property reads resolve to.
    fn fresh_return(&self) -> Option<fresh::FreshReturn> {
        let shape = self.shape;
        let class_of = |v: VarId| match self.types.get(&v).map(Val::closed) {
            Some(Val::Inst(class, _)) => Some(class.as_str()),
            _ => None,
        };
        let source_of = |v: VarId| {
            let Def::Inst(b, i) = shape.def(v) else {
                return None;
            };
            let at = (b, i as usize);
            let callee = self.callees.get(&at);
            let complete =
                matches!(callee, Some(Callee::Project(..))) && self.targets_complete_at(at);
            let made = self.types.get(&v);
            let inst = &shape.inst(v)?.kind;
            match fresh::source(inst, callee, complete, made, class_of, self.cx.kb)? {
                // What an open callee gives may be another object, as a copy may.
                fresh::Source::Built(kind) if matches!(made, Some(Val::Open(_))) => {
                    Some(fresh::Source::Copied(kind))
                }
                source => Some(source),
            }
        };
        let inspects = |b: BlockId, i: u32| {
            matches!(
                self.callees.get(&(b, i as usize)),
                Some(Callee::External(s)) if inspecting_builtin(s, true)
            )
        };
        fresh::fresh_return(shape, &self.summary, &self.live, source_of, inspects)
    }

    fn relation_reads(&self) -> Option<relation_reads::LocalReads> {
        let mut calls: Vec<ProjectCall> = (self.project_calls.iter())
            .map(|c| {
                let mut callees = c.params.clone();
                for (key, binds) in &mut callees {
                    let decl = self.cx.project.function_decl(key);
                    let takes = decl.is_none_or(|d| !d.is_staticmethod && !d.is_classmethod);
                    binds.extend(c.recv.filter(|_| takes).map(|recv| (0, recv)));
                }
                ProjectCall {
                    at: c.at,
                    span: self.sites[c.site].span,
                    callees,
                }
            })
            .collect();
        // The body of a generator expression that something uses takes the items of its first
        // iterable, as that of a comprehension does which is a function of its own (before Python
        // 3.12).
        for b in &self.f.blocks {
            for (i, inst) in b.insts.iter().enumerate() {
                let body = match &inst.kind {
                    InstKind::MakeGenExpr { dst, func_id, .. } => {
                        func_id.filter(|_| !self.never_runs(Some(*dst), false))
                    }
                    InstKind::Call {
                        callee_var, callee, ..
                    } => comprehension_id(*callee_var, callee).map(FunctionId),
                    _ => None,
                };
                let taken = inst.kind.comprehension_operands();
                if let (Some(id), Some((iterable, _))) = (body, taken) {
                    let key = FuncKey {
                        module: self.key.module.clone(),
                        qualname: func_qualname(self.cx.ir().function(id)).to_owned(),
                    };
                    calls.push(ProjectCall {
                        at: (b.id, i),
                        span: inst.span,
                        callees: vec![(key, vec![(0, iterable)])],
                    });
                }
            }
        }
        calls.sort_by_key(|c| c.at);
        let finder = Finder {
            shape: self.shape,
            cx: self.cx,
            inferred: &self.inferred,
            callees: &self.callees,
            calls,
            needs: &|b| {
                let mut needs = self.guards.facts_at(&self.guard_inputs(), b);
                needs.retain(|g| g.subject.attr.is_none());
                needs
            },
        };
        finder.local_reads()
    }
}
