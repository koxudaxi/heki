//! The entries that name modules: whether a module pattern of `import-boundaries` names a module
//! of the analyzed files, and packages whose `__init__.py` is no code an entry may name.

use super::{Missing, ProjectNames};
use crate::{CheckContext, NamePart, RuleConfigError, has_glob_syntax};
use heki_effect::FileSummary;

impl ProjectNames<'_> {
    /// What an entry naming nothing names none of when it names a package whose `__init__.py`
    /// holds no code ([`Self::empty_packages`]): only that package, which leaves out the modules
    /// below it, so it guards or allows nothing.
    pub(super) fn names_only_empty_package(&self, entry: &str) -> Option<Missing> {
        if !self.empty_packages.contains(entry) {
            return None;
        }
        let below = format!("{entry}.");
        let hint = if self.modules.iter().any(|m| m.starts_with(&below)) {
            format!(": `{entry}.*` names the package and the modules below it")
        } else {
            String::new()
        };
        Some(Missing {
            selection: Some(format!(
                "names only the package `{entry}`, whose `__init__.py` holds no code{hint}"
            )),
            ..Missing::new("module".to_owned(), Vec::new())
        })
    }
}

/// Whether the module of `file` holds no code: it binds no name and imports none (under
/// `if TYPE_CHECKING:` either), calls nothing, and has no effect, as an empty `__init__.py`, or
/// one holding a docstring or comments, does. A module heki could not read may hold any.
pub(crate) fn holds_no_code(file: &FileSummary) -> bool {
    let d = &file.decls;
    !d.unread
        && d.imports.is_empty()
        && d.type_checking_imports.is_empty()
        && d.star_imports.is_none()
        && d.aliases.is_empty()
        && d.classes.is_empty()
        && d.functions.is_empty()
        && d.unknown_globals.is_empty()
        && file.call_sites.is_empty()
        && (file.functions.values()).all(|s| s.direct_exec_effects.is_empty())
}

/// [`judge`] of an `import-boundaries` module pattern: it must match a module of the analyzed
/// files or a package holding one, as `import` finds a namespace package too, or, where the list
/// takes names (`takes_names`), name a name a project module binds (`app.billing.Invoice`), as
/// the import of it reads it, or a glob of the names of one.
pub(super) fn judge_module(
    cx: &CheckContext<'_>,
    names: &ProjectNames<'_>,
    entry: &str,
    (context, takes_names): (&'static str, bool),
) -> Result<Option<Missing>, RuleConfigError> {
    let part = NamePart::new(entry, entry, context)?;
    let binds = |module: &str, name: &str| {
        has_glob_syntax(name) || cx.decls.module(module).is_some_and(|m| m.may_bind(name))
    };
    let named = names.modules.iter().any(|m| part.is_match(m))
        || takes_names
            && (entry.rsplit_once('.')).is_some_and(|(module, name)| {
                let module = NamePart::new(module, entry, context);
                module.is_ok_and(|p| {
                    names
                        .modules
                        .iter()
                        .any(|m| p.is_match(m) && binds(m, name))
                })
            });
    Ok((!named).then(|| Missing::new("module".to_owned(), Vec::new())))
}

/// An `entry-packages` entry naming no package of the analyzed files with a module below it.
pub(super) fn judge_package(
    names: &ProjectNames<'_>,
    entry: &str,
    context: &'static str,
) -> Result<Option<Missing>, RuleConfigError> {
    let part = crate::imp_rules::entry_package_part(entry, context)?;
    let named = (names.modules.iter())
        .any(|m| (m.match_indices('.')).any(|(end, _)| part.is_match(&m[..end])));
    let names_no = "package with modules below it".to_owned();
    Ok((!named).then(|| Missing::new(names_no, Vec::new())))
}
