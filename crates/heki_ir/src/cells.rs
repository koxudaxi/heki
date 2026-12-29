//! The cells the object of a nested scope is made with, as a caller that lays out closures
//! needs them: every free variable of the scope, not only those with a value to keep.

use crate::{FunctionId, ModuleIr, VarId};
use serde::{Deserialize, Serialize};

/// A variable of an enclosing function that a nested scope, or a scope nested in it, reads or
/// binds. `co_freevars` can have more names, which no code of the scope uses: one only declared
/// `nonlocal`, and before Python 3.14 one only the annotation of a local variable names. PEP 695
/// type parameters ([`ModuleIr::type_param_names`]) and `__class__` are missing too: the IR reads
/// them as globals, and nothing shows that a `super()` without arguments reads `__class__`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FreeVar {
    /// The name the scope loads and stores it by (`LoadDeref`, `StoreDeref`).
    pub name: String,
    pub cell: CellSource,
}

/// Where the cell of a [`FreeVar`] comes from, seen from the scope that makes the object.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CellSource {
    /// A variable of that scope, which `captured_vars` lists by `name`: another name than the
    /// nested scope's for the target of an inlined comprehension
    /// ([`crate::comprehension_target_source`]). `captured` is the entry the object's captures
    /// have for it, what the scope itself last bound the variable to, or `None` when no binding
    /// stands before the object in the source. It is not always what the cell holds: another
    /// nested scope may have bound the variable since (the scope reads it by `LoadCell` then), an
    /// earlier iteration of a loop may have, and the cell is empty after `del` and on a path
    /// without a binding.
    Own {
        name: String,
        captured: Option<VarId>,
    },
    /// A free variable of that scope too, by the same name: the scope hands its own cell on.
    Enclosing,
}

impl FreeVar {
    /// The entry the object's captures have for the variable ([`CellSource::Own`]).
    pub fn captured(&self) -> Option<VarId> {
        match self.cell {
            CellSource::Own { captured, .. } => captured,
            CellSource::Enclosing => None,
        }
    }
}

/// The cells of one object ([`ModuleIr::object_cells`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObjectCells {
    /// The function whose instruction makes the object.
    pub function: FunctionId,
    /// The `dst` of that instruction.
    pub object: VarId,
    /// The free variables of the scope, sorted by name.
    pub free_vars: Vec<FreeVar>,
}

impl ModuleIr {
    /// The free variables of the scope whose object the instruction of function `id` defining
    /// `object` makes ([`Self::object_cells`]). Empty for a scope without any.
    pub fn free_vars_of(&self, id: FunctionId, object: VarId) -> &[FreeVar] {
        (self.object_cells)
            .binary_search_by_key(&(id, object), |c| (c.function, c.object))
            .map_or(&[], |at| &self.object_cells[at].free_vars)
    }
}
