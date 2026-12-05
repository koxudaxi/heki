//! What a function takes from outside the project, and the names of project module namespaces
//! it reads or writes, that the contracts name (`FileSummary::external_accesses`): the calls of
//! external functions, the reads and writes of external module and class attributes an effect
//! boundary or an owner contract names, the reads and writes of module namespace names an owner
//! contract names with a module part (`pkg.api:LIMIT`), the modules reached by value an import
//! contract counts (`module-reads`), and the imports a boundary probes. Only
//! the names some contract names are kept
//! ([`crate::Contracts::external_call`], [`crate::Contracts::external_read`],
//! [`crate::Contracts::import_probes`]), so a project without such a contract keeps none.

use crate::imports::Timing;
use crate::resolver::resolve_relative_module;
use crate::{ReadKind, WriteKind};
use heki_ast::Span;
use heki_ir::walk::FnShape;
use heki_ir::{BlockId, InstKind, Terminator};
use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};

/// What an [`ExternalAccess`] does with its name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccessKind {
    /// Calls the external function (`os.getenv`).
    Call,
    /// Reads the attribute of a module outside the project (`sys.platform`), also through a
    /// name imported from it (`from sys import platform`).
    Read,
    /// Imports the module inside a `try` an `except` clause of which names `ImportError` or
    /// `ModuleNotFoundError`: the import finds out whether the module is installed.
    ImportProbe,
    /// Binds or deletes the attribute of a module or class outside the project (`sys.stdin =
    /// f`, `del pathlib.Path.home`, `setattr(sys, "stdin", f)`), or an entry of a constant key
    /// of a value there (`sys.modules["pkg.api"] = m`, [`ExternalAccess::key`]).
    Write(WriteKind),
    /// Reads a name of a project module's namespace ([`ExternalAccess::name`] is
    /// `module:name`) through the module object (`pkg.api.LIMIT`, `getattr(m, "LIMIT")`,
    /// `vars(m)["LIMIT"]`), or, `None`, through an import of the name: at the import and at each
    /// load of the name it binds.
    NamespaceRead(Option<ReadKind>),
    /// Loads a name of its own module's namespace (`module:name`) in a function or lambda of
    /// the module binding it (`REGISTRY` in a function of `pkg.tables`), not to call it there,
    /// when an effect boundary's read entry names it. A `read-owners` contract counts no read
    /// of a module's own code.
    OwnGlobalRead,
    /// Binds or deletes a name of a project module's namespace through the module object, or,
    /// `None`, in a function declaring it `global`. The module body's own bindings define the
    /// name and are no access.
    NamespaceWrite(Option<WriteKind>),
    /// Reaches the module [`ExternalAccess::name`] by value, without an import of it: an
    /// attribute (`pkg._impl`), `getattr(pkg, "_impl")`, `sys.modules["pkg._impl"]`, or a call
    /// giving the module that imports nothing by name, when it runs as an import there would.
    /// Kept for an `import-boundaries` contract with `module-reads = "report"`.
    ModuleRead(Timing),
}

impl AccessKind {
    /// The kind in words, for report messages.
    pub fn describe(self) -> &'static str {
        match self {
            Self::Call => "calls",
            Self::Read => "as a module attribute",
            Self::ImportProbe => "as an import probe",
            Self::Write(kind) | Self::NamespaceWrite(Some(kind)) => kind.describe(),
            Self::NamespaceRead(Some(kind)) => kind.describe(),
            Self::NamespaceRead(None) => "through an import",
            Self::OwnGlobalRead => "as a global of its module",
            Self::NamespaceWrite(None) => "under `global`",
            Self::ModuleRead(_) => "by value",
        }
    }

    /// Whether the access reads its name: a read outside the project or of a module's name.
    pub fn reads(self) -> bool {
        matches!(self, Self::Read | Self::NamespaceRead(_))
    }

    /// Whether the access binds or deletes its name (or an entry under it).
    pub fn writes(self) -> bool {
        matches!(self, Self::Write(_) | Self::NamespaceWrite(_))
    }
}

/// One access of a function outside the project, in its own body (a local fact).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ExternalAccess {
    pub kind: AccessKind,
    /// The function called, the attribute read (`sys.platform`), or the module imported.
    pub name: String,
    pub span: Span,
    /// The call imports or finds a module of the project (a function the catalog tags
    /// `environment = "import"`: `importlib.import_module("pkg.config")`), which reads nothing
    /// of the environment.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub imports_project_module: bool,
    /// The constant key of the entry an [`AccessKind::Write`] binds or deletes under `name`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// For a call: what it passes for the parameters and positions the argument lists
    /// of call targets name ([`crate::CallSite::arguments`]; boxed: few calls have any).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arguments: Option<Box<crate::ArgumentValues>>,
}

impl ExternalAccess {
    /// An access of `kind` of `name` at `span`, of no entry.
    pub(crate) fn new(kind: AccessKind, name: String, span: Span) -> Self {
        Self {
            kind,
            name,
            span,
            imports_project_module: false,
            key: None,
            arguments: None,
        }
    }

    /// What the call passes for the parameter or position `key` ([`Self::arguments`]).
    pub fn argument(&self, key: &str) -> Option<&crate::ArgValue> {
        self.arguments.as_deref()?.get(key)
    }

    /// The name as a report shows it: a module's name with a dot (`pkg.api.LIMIT`), an entry
    /// with its key (`sys.modules["pkg.api"]`).
    pub fn shown(&self) -> String {
        let name = self.name.replacen(':', ".", 1);
        match &self.key {
            Some(key) => format!("{name}[\"{key}\"]"),
            None => name,
        }
    }
}

/// The absolute name of the module that `name`, passed to a function the catalog tags
/// `environment = "import"` with `package`, names, or with `head`, the text that name starts
/// with (`pkg.parser.` of `f"pkg.parser.{name}"`). A name starting with a dot is anchored at
/// `package`, one package up for each further dot, as `importlib` resolves it
/// (`importlib.import_module("..base", "pkg.parser")` imports `pkg.base`). `None` when a
/// relative name has no package or climbs past its top-level package, where `importlib`
/// raises, and for a head of dots only: more dots may follow, climbing further.
pub(crate) fn absolute_module_name(
    name: &str,
    package: Option<&str>,
    head: bool,
) -> Option<String> {
    let rest = name.trim_start_matches('.');
    let level = name.len() - rest.len();
    if level == 0 {
        return Some(name.to_owned());
    }
    if head && rest.is_empty() {
        return None;
    }
    let package = package.filter(|p| !p.is_empty())?;
    resolve_relative_module(
        package,
        true,
        u32::try_from(level).ok()?,
        Some(rest).filter(|r| !r.is_empty()),
        false,
    )
}

/// The `Import` instructions of `f` that probe their module (`AccessKind::ImportProbe`): their
/// spans, and the `from` module and the name each imports. A lazy import runs where its name is
/// first used, not inside the `try`.
pub(crate) fn import_probes<'f>(
    shape: &'f FnShape<'f>,
) -> impl Iterator<Item = (Span, Option<&'f str>, &'f str)> + 'f {
    // The blocks of one `try` body share their handler: each handler is walked once.
    let mut catches: FxHashMap<BlockId, bool> = FxHashMap::default();
    shape.f.blocks.iter().flat_map(move |bb| {
        let mut imports = bb
            .insts
            .iter()
            .filter_map(|i| match &i.kind {
                InstKind::Import {
                    module,
                    name,
                    is_lazy: false,
                    ..
                } => Some((i.span, module.as_deref(), name.as_str())),
                _ => None,
            })
            .peekable();
        let probing = imports.peek().is_some()
            && bb.exc_target.is_some_and(|handler| {
                *catches
                    .entry(handler)
                    .or_insert_with(|| catches_import_error(shape, handler))
            });
        imports.filter(move |_| probing)
    })
}

/// Whether a call in block `bb` of `f` runs inside a `try` that takes an `ImportError`
/// ([`catches_import_error`]): the code expects what it imports to be missing.
pub(crate) fn guarded_against_import_errors(shape: &FnShape<'_>, bb: BlockId) -> bool {
    (shape.f.block(bb).exc_target).is_some_and(|handler| catches_import_error(shape, handler))
}

/// Whether the exception handler `handler` takes an `ImportError`: one of the `except` clauses
/// it tests in turn names it, or, when none does and it raises the exception again, an
/// enclosing handler takes it (also after a `finally` body, and past the `except*` clauses of
/// a group, which raise again what none of them took). Any other shape of handler (the exit of
/// a `with` block, which may suppress the exception) is not followed.
fn catches_import_error(shape: &FnShape<'_>, handler: BlockId) -> bool {
    let f = shape.f;
    let mut handler = Some(handler);
    let mut seen: FxHashSet<BlockId> = FxHashSet::default();
    while let Some(start) = handler
        .map(|b| shape.raised_into(b))
        .filter(|b| seen.insert(*b))
    {
        let mut clause = f.block(start);
        handler = loop {
            if let Some(raise) = shape.group_rest(clause.id) {
                clause = f.block(raise);
                continue;
            }
            match &clause.terminator {
                // Each clause tests its types and branches to its body, which starts by
                // binding the exception.
                Terminator::Branch {
                    then_bb, else_bb, ..
                } => {
                    let Some(InstKind::CatchException { exc_types, .. }) =
                        f.block(*then_bb).insts.first().map(|i| &i.kind)
                    else {
                        return false;
                    };
                    if exc_types.iter().any(|t| names_import_error(t)) {
                        return true;
                    }
                    clause = f.block(*else_bb);
                }
                // No clause took it: it is raised to the enclosing handler.
                Terminator::Raise(None) => break clause.exc_target,
                _ => return false,
            }
        };
    }
    false
}

/// Whether the source text of an `except` clause's types names `ImportError` or
/// `ModuleNotFoundError` (`ImportError`, `(ImportError, OSError)`, `builtins.ImportError`).
fn names_import_error(types: &str) -> bool {
    types
        .trim()
        .trim_start_matches('(')
        .trim_end_matches(')')
        .split(',')
        .map(|t| t.trim().rsplit('.').next().unwrap_or(t))
        .any(|name| name == "ImportError" || name == "ModuleNotFoundError")
}

#[cfg(test)]
mod tests {
    use super::{absolute_module_name, names_import_error};

    #[test]
    fn module_names_passed_to_importlib() {
        for (name, package, head, absolute) in [
            ("pkg.config", None, false, Some("pkg.config")),
            ("pkg.config", Some("other"), false, Some("pkg.config")),
            ("pkg.parser.", None, true, Some("pkg.parser.")),
            ("", None, true, Some("")),
            (".config", Some("pkg"), false, Some("pkg.config")),
            (".", Some("pkg.parser"), false, Some("pkg.parser")),
            ("..base", Some("pkg.parser"), false, Some("pkg.base")),
            ("..", Some("pkg.parser"), false, Some("pkg")),
            ("...base", Some("pkg.parser"), false, None),
            (".config", None, false, None),
            (".config", Some(""), false, None),
            (".parser.", Some("pkg"), true, Some("pkg.parser.")),
            (".p", Some("pkg"), true, Some("pkg.p")),
            (".", Some("pkg.parser"), true, None),
            ("..", Some("pkg.parser"), true, None),
        ] {
            assert_eq!(
                absolute_module_name(name, package, head).as_deref(),
                absolute,
                "{name:?} {package:?} {head}"
            );
        }
    }

    #[test]
    fn except_clauses_naming_import_errors() {
        for (types, named) in [
            ("ImportError", true),
            ("ModuleNotFoundError", true),
            ("builtins.ImportError", true),
            ("(ImportError, OSError)", true),
            ("(\n    OSError,\n    ModuleNotFoundError,\n)", true),
            ("(ImportError,)", true),
            ("OSError", false),
            ("Exception", false),
            ("MyImportError", false),
            ("ImportErrors", false),
            ("", false),
        ] {
            assert_eq!(names_import_error(types), named, "{types}");
        }
    }
}
