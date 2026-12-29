//! The variables a nested scope takes from the function it is made in.

use super::{FnBuilder, LazyRead, lazy_reads, type_param_names};
use crate::{CellSource, FreeVar, FunctionId, VarId};
use heki_ast::Span;
use heki_ast::raw_ast::{self as ast, Expr};
use heki_semantic::mangling;
use rustc_hash::FxHashSet;

/// The names in the making function of those of `free_vars` that are its own variables.
pub(super) fn own_cell_names(free_vars: &[FreeVar]) -> impl Iterator<Item = &str> {
    free_vars.iter().filter_map(|var| match &var.cell {
        CellSource::Own { name, .. } => Some(name.as_str()),
        CellSource::Enclosing => None,
    })
}

impl FnBuilder<'_, '_> {
    /// The free variables of the scope `child_id` made here (those it forwards to its own nested
    /// scopes included), but those its PEP 695 type parameters `shadowed` bind.
    /// [`Self::read_own_cells`] fills in their values.
    pub(super) fn free_vars_of_child(
        &mut self,
        child_id: FunctionId,
        shadowed: &FxHashSet<String>,
    ) -> Vec<FreeVar> {
        let names: Vec<String> = (self.module.free_names[child_id.0 as usize].iter())
            .filter(|n| !shadowed.contains(*n))
            .cloned()
            .collect();
        names
            .into_iter()
            .filter_map(|name| {
                let cell = self.cell_of(&name)?;
                Some(FreeVar { name, cell })
            })
            .collect()
    }

    /// The names a nested scope reads from enclosing function scopes that are cells of this
    /// frame, by their SSA names; the others are free here too.
    pub(super) fn capture_free_names(&mut self, names: Vec<String>) -> Vec<String> {
        (names.iter())
            .filter_map(|name| match self.cell_of(name)? {
                CellSource::Own { name, .. } => Some(name),
                CellSource::Enclosing => None,
            })
            .collect()
    }

    /// The names the lazily evaluated scopes of PEP 695 type parameters read (bounds,
    /// constraints, defaults), captured like a nested function's free names.
    pub(super) fn capture_type_param_reads(
        &mut self,
        params: Option<&ast::TypeParams>,
    ) -> Vec<String> {
        let declared = type_param_names(params);
        self.module
            .type_param_names
            .extend(declared.iter().cloned());
        let exprs: Vec<&Expr> = params
            .into_iter()
            .flat_map(|tp| &tp.type_params)
            .flat_map(|p| match p {
                ast::TypeParam::TypeVar(tv) => vec![tv.bound.as_deref(), tv.default.as_deref()],
                ast::TypeParam::ParamSpec(ps) => vec![ps.default.as_deref()],
                ast::TypeParam::TypeVarTuple(tvt) => vec![tvt.default.as_deref()],
            })
            .flatten()
            .collect();
        self.capture_lazy_reads(&lazy_reads(&exprs), &declared)
    }

    /// [`Self::capture_free_names`] of the [`LazyRead`]s of a lazily evaluated scope defined
    /// here: a name `shadowed` binds (the type parameters around the scope) is not read from
    /// here, and neither is a name this class body binds that the scope reads itself, which it
    /// looks up in the class namespace and then in the module's.
    pub(super) fn capture_lazy_reads(
        &mut self,
        reads: &[LazyRead],
        shadowed: &FxHashSet<String>,
    ) -> Vec<String> {
        let mut names: Vec<String> = Vec::new();
        for r in reads.iter().filter(|r| self.reads_from_here(r, shadowed)) {
            if !names.contains(&r.name) {
                names.push(r.name.clone());
            }
        }
        self.capture_free_names(names)
    }

    /// Whether the lazily evaluated scope that makes the read `read` looks the name up in the
    /// scopes around this one ([`Self::capture_lazy_reads`]).
    pub(super) fn reads_from_here(&self, read: &LazyRead, shadowed: &FxHashSet<String>) -> bool {
        let class_binds = || {
            let class = self.private_class.as_deref().unwrap_or_default();
            let name = mangling::mangle(class, &read.name);
            let scope = &self.scope;
            scope.globals.contains(&*name)
                || scope.locals.contains(&*name) && !scope.nonlocals.contains(&*name)
        };
        !shadowed.contains(&read.name) && !(read.in_scope && self.is_class_body && class_binds())
    }

    /// Where a scope nested here takes the cell of `name` from, which it reads from the scopes
    /// around it: `None` when no function around it binds the name.
    fn cell_of(&mut self, name: &str) -> Option<CellSource> {
        let own = self.resolve_comp_rename(name).or_else(|| {
            // Module names are globals, and a class body's names are not visible to the scopes
            // nested in it.
            let visible = !self.is_module_body && !self.is_class_body;
            (visible && self.scope.locals.contains(name)).then(|| name.to_owned())
        });
        if let Some(name) = own {
            self.captured_by_children.insert(name.clone());
            return Some(CellSource::Own { name, value: None });
        }
        if !self.outer_locals.contains(name) {
            return None;
        }
        self.free_reads.insert(name.to_owned());
        Some(CellSource::Enclosing)
    }

    /// Read those of `free_vars` that are variables of this function, and return the values.
    pub(super) fn read_own_cells(&mut self, free_vars: &mut [FreeVar], span: Span) -> Vec<VarId> {
        let mut values = Vec::new();
        for var in free_vars {
            if let CellSource::Own { name, value } = &mut var.cell {
                *value = self.read_captured_var(name, span);
                values.extend(*value);
            }
        }
        values
    }

    pub(super) fn read_captured_vars(&mut self, names: &[String], span: Span) -> Vec<VarId> {
        (names.iter())
            .filter_map(|name| self.read_captured_var(name, span))
            .collect()
    }

    fn read_captured_var(&mut self, name: &str, span: Span) -> Option<VarId> {
        (self.current_def.keys())
            .any(|(_, bound)| bound == name)
            .then(|| self.read_local_ssa(name, self.cur_bb, span))
    }

    /// Record the cells of the object `object` made here ([`crate::ModuleIr::object_cells`]).
    pub(super) fn note_object_cells(&mut self, object: VarId, free_vars: Vec<FreeVar>) {
        if !free_vars.is_empty() {
            self.object_cells.push((object, free_vars));
        }
    }
}
