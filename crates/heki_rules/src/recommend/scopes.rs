//! Scope patterns and ambiguity checks for contract candidates `heki recommend` generates.

use crate::census::ModuleUse;
use crate::has_glob_syntax;
use heki_effect::ProjectDecls;
use heki_effect::resolver::FromImport;
use heki_env::{FunctionEntry, FunctionTable, ScopeEntry};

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

/// Whether `entry` has two readings in `decls`, matching the ambiguity check in
/// [`crate::unmatched`]. Generated entries never contain item subscripts, so `entry` is checked
/// as a dotted name or glob directly.
pub(super) fn is_ambiguous(decls: &ProjectDecls, entry: &str) -> bool {
    let literal = |part: &str| !has_glob_syntax(part) && !part.contains([':', '(', '<']);
    let ends = (entry.match_indices('.').map(|(i, _)| i)).chain([entry.len()]);
    let mut start = 0;
    for end in ends {
        let part = &entry[start..end];
        if !literal(part) {
            return false;
        }
        let package = &entry[..start.saturating_sub(1)];
        if start > 0
            && decls.module(&entry[..end]).is_some()
            && let Some(module) = decls.module(package)
            && !matches!(decls.from_import(package, part), FromImport::Submodule)
            && (end == entry.len() || module.classes.contains_key(part))
        {
            return true;
        }
        start = end + 1;
    }
    false
}

/// Whether any text entry in `entries` is ambiguous in `decls`.
pub(super) fn any_text<'a>(
    decls: &ProjectDecls,
    entries: impl IntoIterator<Item = &'a str>,
) -> bool {
    entries.into_iter().any(|text| is_ambiguous(decls, text))
}

/// Whether any pattern inside `entries` (including a function table's `exclude` list) is
/// ambiguous in `decls`.
pub(super) fn any_function_entry(decls: &ProjectDecls, entries: &[FunctionEntry]) -> bool {
    entries.iter().any(|entry| match entry {
        FunctionEntry::Pattern(text) => is_ambiguous(decls, text),
        FunctionEntry::Table(table) => any_function_entry(decls, &table.exclude),
    })
}

/// Whether any code entry inside `entries` is ambiguous in `decls`.
pub(super) fn any_scope_entry(decls: &ProjectDecls, entries: &[ScopeEntry]) -> bool {
    entries.iter().any(|entry| {
        matches!(entry, ScopeEntry::Code(f) if any_function_entry(decls, std::slice::from_ref(f)))
    })
}
