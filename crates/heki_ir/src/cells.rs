//! The cells the object of a nested scope is made with, as a caller that lays out closures
//! needs them: every free variable of the scope, not only those with a value to keep.

use crate::{FunctionId, ModuleIr, VarId};
use serde::{Deserialize, Serialize};

/// A variable of an enclosing function that a nested scope, or a scope nested in it, reads or
/// binds (a name of `co_freevars`). Three kinds of names CPython has there are not listed: one
/// that is only declared `nonlocal`, which no analysis takes as a use of the variable, and the
/// PEP 695 type parameters ([`ModuleIr::type_param_names`]) and `__class__`, which the IR reads
/// as globals (nothing shows that a `super()` without arguments reads `__class__`).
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
    /// ([`crate::comprehension_target_source`]). `value` is what the variable holds when the
    /// object is made, or `None` when no binding of it stands before that in the source: the
    /// cell is empty then, unless an earlier iteration of a loop bound the variable.
    Own { name: String, value: Option<VarId> },
    /// A free variable of that scope too, by the same name: the scope hands its own cell on.
    Enclosing,
}

impl FreeVar {
    /// The value the variable holds when the object is made, for a variable of the scope that
    /// makes it.
    pub fn value(&self) -> Option<VarId> {
        match self.cell {
            CellSource::Own { value, .. } => value,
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
