//! The variables a nested scope takes from the function it is made in.

use super::FnBuilder;
use crate::{FunctionId, VarId};
use heki_ast::Span;
use rustc_hash::FxHashSet;

impl FnBuilder<'_, '_> {
    /// [`Self::capture_free_names`] of the child's free variables (those it forwards to its own
    /// nested scopes included), but those its PEP 695 type parameters `shadowed` bind.
    pub(super) fn collect_child_captures(
        &mut self,
        child_id: FunctionId,
        shadowed: &FxHashSet<String>,
    ) -> Vec<String> {
        let names = (self.module.functions[child_id.0 as usize].free_vars.iter())
            .filter(|n| !shadowed.contains(*n))
            .cloned()
            .collect();
        self.capture_free_names(names)
    }

    /// The names a nested scope reads from enclosing function scopes that are cells of this
    /// frame, by their SSA names; the others are free here too.
    pub(super) fn capture_free_names(&mut self, names: Vec<String>) -> Vec<String> {
        let mut own_captures = Vec::new();
        for name in names {
            if let Some(cell) = self.resolve_comp_rename(&name) {
                self.captured_by_children.insert(cell.clone());
                own_captures.push(cell);
            } else if self.is_module_body || self.is_class_body {
                // Module names are globals, and a class body's names are not visible to the
                // scopes nested in it.
                if self.outer_locals.contains(&name) {
                    self.free_reads.insert(name);
                }
            } else if self.scope.locals.contains(&name) {
                self.captured_by_children.insert(name.clone());
                own_captures.push(name);
            } else if self.outer_locals.contains(&name) {
                self.free_reads.insert(name);
            }
        }
        own_captures
    }

    pub(super) fn read_captured_vars(&mut self, names: &[String], span: Span) -> Vec<VarId> {
        names
            .iter()
            .filter_map(|name| {
                if self.current_def.keys().any(|(_, n)| n == name) {
                    Some(self.read_local_ssa(name, self.cur_bb, span))
                } else {
                    None
                }
            })
            .collect()
    }
}
