//! The scopes that may list the names they hold, where a rewrite that binds a new name would show.

use crate::interpreter::term_use;
use heki_ir::{FunctionId, InstKind, IrFunction, ModuleIr, VarId};
use rustc_hash::FxHashSet;

/// The scopes that may call `dir()`, which lists the names of the scope it is called in. Every
/// read of the name `dir` counts: that heki cannot establish the builtin behind it (a file of the
/// project touches `builtins`, the module may rebind it) does not make it another function.
#[derive(Default)]
pub(crate) struct ListedNames {
    scopes: FxHashSet<FunctionId>,
    /// `dir` may be called by another name (`lister = dir`, `builtins.dir()`), in any scope.
    anywhere: bool,
}

impl ListedNames {
    pub fn of(ir: &ModuleIr) -> Self {
        let mut listed = Self {
            anywhere: crate::module_patches_builtins(ir),
            ..Self::default()
        };
        for f in &ir.functions {
            listed.read(f);
        }
        listed
    }

    pub fn may_be_listed(&self, scope: FunctionId) -> bool {
        self.anywhere || self.scopes.contains(&scope)
    }

    fn read(&mut self, f: &IrFunction) {
        let insts = || f.blocks.iter().flat_map(|b| &b.insts);
        let loaded: FxHashSet<VarId> = insts()
            .filter_map(|inst| match &inst.kind {
                InstKind::LoadGlobal { dst, name, .. } | InstKind::LoadName { dst, name }
                    if name == "dir" =>
                {
                    Some(*dst)
                }
                _ => None,
            })
            .collect();
        for inst in insts() {
            let mut called = 0;
            if let InstKind::Call {
                callee,
                callee_var: Some(held),
                args,
                kwargs,
                ..
            } = &inst.kind
            {
                called = usize::from(loaded.contains(held));
                // `dir(obj)` lists the attributes of `obj`. An import or a local named `dir` may
                // hold the builtin as well.
                if (called == 1 || callee == "dir") && args.is_empty() && kwargs.is_empty() {
                    self.scopes.insert(f.id);
                }
            }
            if !loaded.is_empty() {
                let reads = f.reads(&inst.kind);
                self.anywhere |= reads.iter().filter(|v| loaded.contains(v)).count() > called;
            }
        }
        if loaded.is_empty() {
            return;
        }
        let mut passed_on = f.blocks.iter().flat_map(|b| {
            let incoming = b.phis.iter().flat_map(|phi| &phi.incoming);
            (incoming.map(|(_, v)| *v)).chain(term_use(&b.terminator))
        });
        self.anywhere |= passed_on.any(|v| loaded.contains(&v));
    }
}
