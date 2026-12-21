//! Scope patterns for effect-boundary candidates `heki recommend` generates.

use crate::census::ModuleUse;
use heki_env::{FunctionEntry, FunctionTable};

/// The `scopes` of a boundary around `members`, the modules at or below `scope`: `scope.*`, the
/// package with every module below it and their bodies, also those added later, or, when test
/// code lives below the package, the package and each member by its name, which names its own
/// code and not its submodules. `bodies` says whether a member's body keeps the wall: a body that
/// does what the wall forbids (reads the environment, or blocks as the module is imported) is
/// left out by the `exclude` of a function table (`{ modules = ["pkg.*"], exclude =
/// ["pkg.settings.<module>"] }`), which keeps the functions added to its module later inside.
pub(super) fn scope_patterns(
    scope: &str,
    members: &[&ModuleUse<'_>],
    holding_tests: bool,
    bodies: fn(&&ModuleUse<'_>) -> bool,
) -> Vec<FunctionEntry> {
    let modules: Vec<String> = if holding_tests {
        let below = (members.iter().map(|m| m.module)).filter(|&module| module != scope);
        std::iter::once(scope)
            .chain(below)
            .map(str::to_owned)
            .collect()
    } else if members.iter().any(|m| m.module != scope) {
        vec![format!("{scope}.*")]
    } else {
        vec![scope.to_owned()]
    };
    let bodies_out: Vec<String> = (members.iter())
        .filter(|m| !bodies(m))
        .map(|m| format!("{}.<module>", m.module))
        .collect();
    if bodies_out.is_empty() {
        return modules.into_iter().map(FunctionEntry::from).collect();
    }
    let table = FunctionTable::of_modules(&modules, &bodies_out);
    vec![FunctionEntry::Table(Box::new(table))]
}
