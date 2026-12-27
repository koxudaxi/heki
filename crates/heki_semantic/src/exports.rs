//! What a module says of the names others can take from it: its `__all__`, and the names it takes
//! from other modules itself.

use crate::name_uses::NameUses;
use crate::{GuardKind, ModuleImport, ScopeId, SemanticModel, mangling};
use heki_ast::ParsedModule;
use heki_ast::raw_ast::{Expr, Operator, Stmt};
use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};

/// The names others can take from a module, as far as its own source tells
/// ([`SemanticModel::exports`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Exports {
    /// The strings that the statements at the top level of the module body give `__all__` in list
    /// and tuple displays (`=`, `+=`, and `+` between displays), in order. `None` when no such
    /// statement assigns it: `from module import *` then takes every name of the module without a
    /// leading underscore.
    pub all_names: Option<Vec<String>>,
    /// The module may hold other names than its source tells, so that neither [`Self::all_names`]
    /// nor, without an `__all__`, the names the module body binds are sure to be all of them, or
    /// to be there. So it is with a `__getattr__` in the module (PEP 562), a `from other import *`
    /// that runs, any other use of `__all__` (`__all__.append(...)`, `__all__ += other.__all__`,
    /// an assignment in a branch, `del`, or only a read, after which another name may change the
    /// list), and code that changes the namespace or the module itself (`globals()`, `exec`,
    /// `sys.modules`).
    ///
    /// `false` does not prove that a name of `__all__` is bound, nor that no module sets a name of
    /// this one from outside, or through an import of it in itself.
    pub all_is_open: bool,
    /// The names the module body takes from other modules with `from other import name`, in order.
    pub reexports: Vec<Reexport>,
}

/// A name that a module takes from another one and others can take from it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Reexport {
    /// The module holds [`ModuleImport::imported_name`] of [`ModuleImport::module`] under
    /// [`ModuleImport::bound_name`]; [`crate::imported_name`] resolves a relative one.
    pub import: ModuleImport,
    /// The name may hold something else, or nothing: the import stands in a branch or a `try`,
    /// other code binds a variable of that name, wherever it is, a later `from other import *` or
    /// `from .name import x` (which binds a module below a package) may replace it, or the module
    /// changes its namespace ([`Exports::all_is_open`]).
    pub is_open: bool,
}

/// Builtins that give the namespace of the module, or run any code in it, wherever they are used.
const NAMESPACE_BUILTINS: [&str; 3] = ["eval", "exec", "globals"];
/// Those that do so in the module body.
const MODULE_BODY_BUILTINS: [&str; 2] = ["locals", "vars"];

impl SemanticModel {
    /// The names others can take from the module that this model was built from. Computed by a
    /// walk over the whole module.
    ///
    /// Code that does not run when the module is imported counts for nothing, under
    /// `if TYPE_CHECKING:` and `if __name__ == "__main__":`. A re-export is each
    /// `from other import name` of the module body, whether or not the name has an underscore or
    /// is in `__all__`, except those the module body always rebinds or deletes later, and those of
    /// `__future__`. Not listed are an `import other` and an import in a function that declares
    /// the name `global`.
    pub fn exports(&self, module: &ParsedModule) -> Exports {
        let uses = NameUses::of(module.suite(), |body| {
            self.guards_body(GuardKind::TypeChecking, body)
                || self.guards_body(GuardKind::MainGuard, body)
        });
        let mut all = All::default();
        module.suite().iter().for_each(|stmt| all.run(stmt));

        let stars = self.star_imports.iter().map(|star| star.span.start);
        let last_star = stars.filter(|at| self.runs_on_import(*at)).max();
        let changed = self.changes_its_namespace(&uses);
        let loads = self.loads_by_part();
        let is_open = |import: &ModuleImport| {
            let name = import.bound_name.as_str();
            let loaded_it = || module_path(import).any(|part| part == name);
            changed
                || (loads.get(name)).is_some_and(|load| {
                    load.last > import.span.start && !(load.module.is_some() && loaded_it())
                })
                || uses.bindings_of(name) != 1
                // `global __x` in the class `C` declares `_C__x`.
                || mangling::unmangled(name).next().is_some()
                || !self.top_level.holds_import(import.span)
                || last_star > Some(import.span.start)
        };
        let reexported = |import: &&ModuleImport| {
            import.is_from
                && import.scope == ScopeId(0)
                && (import.level > 0 || import.module.as_deref() != Some("__future__"))
                && self.runs_on_import(import.span.start)
                && import.rebound_at.is_none()
        };
        Exports {
            all_is_open: changed
                || all.is_open
                || last_star.is_some()
                || uses.bindings_of("__all__") != all.statements
                || uses.bindings_of("__getattr__") > 0 && self.binds("__getattr__")
                || uses.reads.contains_key("__all__"),
            all_names: all.names,
            reexports: (self.imports.iter().filter(reexported))
                .map(|import| Reexport {
                    import: import.clone(),
                    is_open: is_open(import),
                })
                .collect(),
        }
    }

    /// Whether the module may hold a variable of this name.
    fn binds(&self, name: &str) -> bool {
        self.scopes[0].bindings.iter().any(|b| b.name == name)
            || self
                .scopes
                .iter()
                .any(|s| s.global_decls.iter().any(|n| n == name))
    }

    /// The imports that load a module with a name in its path, by that name. In a package,
    /// `from .name import x` binds `name` to that module, unless it was loaded before.
    fn loads_by_part(&self) -> FxHashMap<&str, Load> {
        let mut loads: FxHashMap<&str, Load> = FxHashMap::default();
        let mut modules: FxHashMap<(usize, &str), usize> = FxHashMap::default();
        for import in &self.imports {
            if !self.runs_on_import(import.span.start) {
                continue;
            }
            let is_later = import.scope != ScopeId(0);
            let at = if is_later {
                u32::MAX
            } else {
                import.span.start
            };
            let mut module = usize::MAX - import.level as usize;
            for part in module_path(import) {
                let next = modules.len();
                module = *modules.entry((module, part)).or_insert(next);
                let load = loads.entry(part).or_insert(Load {
                    last: at,
                    module: Some(module),
                });
                load.last = load.last.max(at);
                load.module = load.module.filter(|one| *one == module);
            }
        }
        loads
    }

    /// Whether code may bind names of the module that no statement binds, or replace the module.
    fn changes_its_namespace<S>(&self, uses: &NameUses<'_, S>) -> bool {
        let sys = |import: &ModuleImport| {
            let from = import.module.as_deref();
            !import.is_from && import.imported_name == "sys" && uses.attributes.contains("modules")
                || from == Some("sys") && import.imported_name == "modules"
        };
        let mut imports = self.imports.iter();
        imports.any(|import| self.runs_on_import(import.span.start) && sys(import))
            || (NAMESPACE_BUILTINS.iter()).any(|name| uses.reads.contains_key(name))
            || (MODULE_BODY_BUILTINS.iter()).any(|name| uses.reads.get(name) == Some(&true))
    }
}

/// The imports of a module that load modules with one name in their paths.
struct Load {
    /// Where the last of them runs.
    last: u32,
    /// The number of the module with that name, when they spell its path alike.
    module: Option<usize>,
}

/// The names in the path of the module that `import` loads.
fn module_path(import: &ModuleImport) -> impl Iterator<Item = &str> {
    let whole = (!import.is_from).then_some(&import.imported_name);
    let module = whole.or(import.module.as_ref());
    module.into_iter().flat_map(|module| module.split('.'))
}

/// `__all__` as the statements at the top level of the module body build it.
#[derive(Default)]
struct All {
    names: Option<Vec<String>>,
    is_open: bool,
    /// The statements that were read.
    statements: u32,
}

impl All {
    fn run(&mut self, stmt: &Stmt) {
        let is_all = |target: &Expr| {
            (target.as_name_expr()).is_some_and(|name| name.id.as_str() == "__all__")
        };
        let value = match stmt {
            Stmt::Assign(assign) if matches!(&*assign.targets, [target] if is_all(target)) => {
                (self.names, self.is_open) = (Some(Vec::new()), false);
                Some(&assign.value)
            }
            Stmt::AnnAssign(assign) if is_all(&assign.target) => {
                if assign.value.is_some() {
                    (self.names, self.is_open) = (Some(Vec::new()), false);
                }
                assign.value.as_ref()
            }
            Stmt::AugAssign(assign) if is_all(&assign.target) && assign.op == Operator::Add => {
                Some(&assign.value)
            }
            _ => return,
        };
        self.statements += 1;
        if let Some(value) = value {
            // A `+=` without a list before it adds to one that heki does not see.
            self.is_open |= self.names.is_none();
            self.is_open |= !add_names(value, self.names.get_or_insert_default());
        }
    }
}

/// Adds the strings in the displays of `value` to `names`. Returns whether it holds nothing else.
fn add_names(value: &Expr, names: &mut Vec<String>) -> bool {
    let elements = match value {
        Expr::List(list) => &list.elts,
        Expr::Tuple(tuple) => &tuple.elts,
        Expr::BinOp(sum) if sum.op == Operator::Add => {
            return add_names(&sum.left, names) & add_names(&sum.right, names);
        }
        _ => return false,
    };
    elements.iter().fold(true, |known, element| {
        known
            & match element {
                Expr::StringLiteral(name) => {
                    names.push(name.value.to_str().to_owned());
                    true
                }
                Expr::Starred(more) => add_names(&more.value, names),
                _ => false,
            }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analyze_module;
    use heki_ast::parse_module;
    use heki_env::{PythonVersion, RuntimeProfile};

    /// The exports of a module that defines `TYPE_CHECKING` first.
    fn exports(source: &str) -> Exports {
        let source = &format!("TYPE_CHECKING = False\n{source}");
        let module = parse_module(source).unwrap();
        let profile = RuntimeProfile::from(PythonVersion::PY315);
        analyze_module(&module, source, profile).exports(&module)
    }

    #[test]
    fn the_strings_of_all_are_its_names() {
        for (source, names) in [
            ("", None),
            ("def f(): pass", None),
            ("__all__: list[str]", None),
            ("__all__ = []", Some("")),
            ("__all__ = ['a', \"b\" 'c']", Some("a bc")),
            ("__all__ = 'a', 'b'", Some("a b")),
            ("__all__: list[str] = ['a']", Some("a")),
            (
                "__all__ = ['a']\n__all__ += ['b']\n__all__ += ('c',)",
                Some("a b c"),
            ),
            ("__all__ = ['a'] + ['b'] + ['c']", Some("a b c")),
            ("__all__ = ['a', *('b', 'c')]", Some("a b c")),
            ("__all__ = other\n__all__ = ['a']", Some("a")),
            // Code that an import does not run.
            (
                "__all__ = ['a']\nif TYPE_CHECKING: __all__ += ['b']",
                Some("a"),
            ),
            (
                "if TYPE_CHECKING:\n    from m import *\n    def __getattr__(name): pass",
                None,
            ),
            ("if __name__ == '__main__':\n    from m import *", None),
            ("import sys\ndef f(): return sys.path", None),
            ("def f(): return vars()", None),
            (
                "if __name__ == '__main__': print(__all__, vars(), globals())",
                None,
            ),
            (
                "import sys\nif __name__ == '__main__': sys.modules['a'] = x",
                None,
            ),
            ("class C:\n    def __getattr__(self, name): pass", None),
        ] {
            let exports = exports(source);
            let all = exports.all_names.map(|names| names.join(" "));
            assert_eq!(all.as_deref(), names, "{source}");
            assert!(!exports.all_is_open, "{source}");
        }
    }

    #[test]
    fn names_that_the_source_does_not_tell_are_open() {
        for (rest, names) in [
            ("__all__.append('b')", "a"),
            ("__all__.extend(['b'])", "a"),
            ("__all__ += other.__all__", "a"),
            ("__all__ += ['b'] + other.__all__", "a b"),
            ("__all__ += ['b', c]", "a b"),
            ("__all__ += [*other]", "a"),
            ("__all__ += 'bc'", "a"),
            ("__all__ -= ['a']", "a"),
            ("__all__ = [n for n in dir()]", ""),
            ("__all__ = sorted(['b'])", ""),
            ("__all__ = names = ['b']", "a"),
            ("names = __all__", "a"),
            ("del __all__", "a"),
            ("if x: __all__ = ['b']", "a"),
            ("try: __all__ += ['b']\nexcept E: pass", "a"),
            ("from m import __all__", "a"),
            ("def f():\n    global __all__\n    __all__ = []", "a"),
            ("def f(): __all__.append('b')", "a"),
            ("from m import *", "a"),
            ("try: from m import *\nexcept E: pass", "a"),
            ("def __getattr__(name): pass", "a"),
            ("from m import hook as __getattr__", "a"),
            ("if x:\n    def __getattr__(name): pass", "a"),
            (
                "def f():\n    global __getattr__\n    def __getattr__(name): pass",
                "a",
            ),
            ("globals().update(x)", "a"),
            ("def f(): globals()['b'] = 1", "a"),
            ("vars()['b'] = 1", "a"),
            ("def f(): exec(x)", "a"),
            ("import sys\nsys.modules[__name__] = x", "a"),
            ("from sys import modules as m", "a"),
            ("import sys\ngetattr(sys, 'modules')[__name__] = x", "a"),
        ] {
            let exports = exports(&format!("__all__ = ['a']\n{rest}\n"));
            let all = exports.all_names.unwrap().join(" ");
            assert!(exports.all_is_open, "{rest}");
            assert_eq!(all, names, "{rest}");
        }
        let added = exports("__all__ += ['a']");
        assert_eq!(
            (added.all_names, added.all_is_open),
            (Some(vec!["a".to_owned()]), true)
        );
    }

    #[test]
    fn a_name_taken_from_a_module_is_handed_on() {
        for (source, expected) in [
            ("from .sub import a", "a"),
            ("from .sub import a as b, c", "b c"),
            ("from . import sub", "sub"),
            ("from m import _a", "_a"),
            ("lazy from m import a", "a"),
            ("import m, m.a", ""),
            ("from __future__ import annotations", ""),
            ("from .__future__ import a", "a"),
            ("if TYPE_CHECKING: from m import a", ""),
            ("if __name__ == '__main__': from m import a", ""),
            ("def f(): from m import a", ""),
            ("class C: from m import a", ""),
            ("from m import a\ndef a(): pass", ""),
            ("from m import a\ndel a", ""),
            // The name may hold something else.
            ("if x: from m import a", "a?"),
            ("try: from m import a\nexcept ImportError: a = None", "a?"),
            ("from m import a\nif x: a = 1", "a?"),
            ("from m import a\ndef f():\n    global a\n    a = 1", "a?"),
            ("from m import a\ndef f(): a = 1", "a?"),
            ("from m import a as _C__a", "_C__a?"),
            ("a = 1\nfrom m import a", "a?"),
            ("from m import a\nfrom n import *", "a?"),
            ("from n import *\nfrom m import a", "a"),
            ("from .m import a\nfrom .a import b", "a? b"),
            ("from .m import a\nimport p.a.b", "a?"),
            ("def f(): from .a import b\nfrom .m import a", "a?"),
            ("from .a import b\nfrom .m import a", "b a"),
            ("from .a import a\nfrom .a import b", "a b"),
            ("from p.a import a\nfrom p.a.c import b", "a b"),
            ("from other.a import a\nfrom .a import b", "a? b"),
            ("from .x.a import a\nfrom .y.a import b", "a? b"),
            (
                "from m import a\nif __name__ == '__main__': from .a import b",
                "a",
            ),
            ("from .m import a\nif TYPE_CHECKING: from .a import b", "a"),
            ("from m import a\nglobals()['a'] = 1", "a?"),
            ("from m import a\nif TYPE_CHECKING: a = 1", "a"),
            (
                "from m import a\nif __name__ == '__main__': from n import *",
                "a",
            ),
        ] {
            let names: Vec<String> = (exports(source).reexports.iter())
                .map(|taken| {
                    let mark = if taken.is_open { "?" } else { "" };
                    format!("{}{mark}", taken.import.bound_name)
                })
                .collect();
            assert_eq!(names.join(" "), expected, "{source}");
        }
    }

    #[test]
    fn exports_are_read_back_as_they_were_written() {
        let exports = exports("from .m import a as b\n__all__ = ['b']\n__all__ += b.__all__\n");
        let written = serde_json::to_string(&exports).unwrap();
        assert_eq!(serde_json::from_str::<Exports>(&written).unwrap(), exports);
    }
}
