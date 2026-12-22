//! The modules a call importing or finding a module by name names, as far as the code fixes
//! them: the import sites of `importlib.import_module` and `__import__`
//! ([`crate::imports::ImportSite`]), and the project's own modules, which `reads-environment`
//! effect boundaries forbid no import of.

use super::statements::{Text, Walk};
use super::{Call, Extractor, Passed, Val, is_dotted_name};
use crate::environment::{AccessKind, ExternalAccess, absolute_module_name};
use crate::imports::{
    ImportForm, ImportHandlers, ImportSite, ImportedName, Named, STATEMENT, Spelling, Timing,
};
use crate::{patches, resolver};
use heki_ast::Span;
use heki_ir::walk::{Answer, Budget, Closure, Def, Or, Use, Visit, reach};
use heki_ir::{
    BinOpKind, BlockId, CompareOpKind, DictEntry, InstKind, LastBindings, Terminator, VarId,
};
use heki_kb::ArgSlot;
use rustc_hash::FxHashMap;
use std::cell::{OnceCell, RefCell};
use std::collections::BTreeSet;
use std::rc::Rc;
use std::sync::Arc;

type StarShadowMap = FxHashMap<(String, String), bool>;

/// Shared per-module star-shadow lookup cache and graph budget.
#[derive(Clone)]
pub(super) struct StarShadowCache(Rc<RefCell<(Budget, StarShadowMap)>>);

impl StarShadowCache {
    pub(super) fn new(decls: &resolver::ProjectDecls) -> Self {
        Self(Rc::new(RefCell::new((
            decls.star_shadow_budget(),
            FxHashMap::default(),
        ))))
    }
}

/// Per-function memoized hook-provenance closures and shared star-shadow lookup cache.
pub(super) struct HookWalks {
    derived: OnceCell<(Budget, Closure<VarId, Or>)>,
    arg: OnceCell<(Budget, Closure<VarId, Or>)>,
    pub(super) star_shadow: StarShadowCache,
}

impl HookWalks {
    pub(super) fn new(decls: &resolver::ProjectDecls) -> Self {
        Self {
            derived: OnceCell::new(),
            arg: OnceCell::new(),
            star_shadow: StarShadowCache::new(decls),
        }
    }
}

/// An argument by position and keyword ([`resolver::passed_var`]).
type Slot<'s> = (Option<u8>, Option<&'s str>);

/// `importlib`'s arguments: the name, and the package a relative one is anchored at.
const IMPORTLIB_NAME: Slot<'static> = (Some(0), Some("name"));
const IMPORTLIB_PACKAGE: Slot<'static> = (Some(1), Some("package"));

fn slot(arg: &ArgSlot) -> Slot<'_> {
    (arg.arg, arg.param.as_deref())
}

/// Any module: every name starts with the empty text.
const ANY_MODULE: Named = Named::Under(String::new());

/// The table of the modules imports find, by name.
const SYS_MODULES: &str = "sys.modules";

/// The directories a package's submodules are searched in: `__path__` of the module, or `.__path__`
/// of a package.
const PACKAGE_PATH: &str = "__path__";

/// The import system's tables: the modules imports find, the finders and path hooks they ask,
/// the directories they search, and the finders kept per directory.
const IMPORT_TABLES: &[&str] = &[
    SYS_MODULES,
    "sys.meta_path",
    "sys.path_hooks",
    "sys.path",
    "sys.path_importer_cache",
];

/// The functions importing a module by name, which the import graph follows where code calls
/// them, and loses where code hands them on or replaces them.
const IMPORTERS: &[&str] = &["builtins.__import__", "importlib.import_module"];

/// The modules whose attributes are the tables, the loaders, and the importers.
const IMPORT_MODULES: &[&str] = &[
    "sys",
    "builtins",
    "importlib",
    "importlib.util",
    "importlib.machinery",
    "imp",
    "pkgutil",
    "runpy",
];

/// The functions that load, run, or reload a module without an import statement or a by-name
/// import the import graph follows, change a table themselves, run code heki does not see, or
/// change when the imports of every module run (PEP 810: `sys.set_lazy_imports("all")` makes
/// each import lazy, and a filter decides which are), and the modules all of whose functions may
/// ([`crate::imports::ModuleImports::loads_dynamically`]).
const DYNAMIC_LOADERS: &[&str] = &[
    "builtins.exec",
    "builtins.eval",
    "importlib.reload",
    "importlib.__import__",
    "importlib.metadata.EntryPoint.load",
    "importlib_metadata.EntryPoint.load",
    "pkgutil.resolve_name",
    "pkgutil.walk_packages",
    "runpy.run_module",
    "runpy.run_path",
    "site.addsitedir",
    "sys.set_lazy_imports",
    "sys.set_lazy_imports_filter",
];
const DYNAMIC_LOADER_MODULES: &[&str] = &["importlib.util.", "importlib.machinery.", "imp."];

/// The methods of a table, a dict or a list, that only read it.
const TABLE_READ_METHODS: &[&str] = &[
    "get",
    "keys",
    "values",
    "items",
    "copy",
    "index",
    "count",
    "__contains__",
    "__getitem__",
    "__len__",
    "__iter__",
];

/// The builtins that, handed a table or an import module first, only read it: its size, a
/// copy, an iterator, its text, its type, or its names.
const TABLE_READERS: &[&str] = &[
    "builtins.len",
    "builtins.list",
    "builtins.tuple",
    "builtins.set",
    "builtins.frozenset",
    "builtins.dict",
    "builtins.frozendict",
    "builtins.sorted",
    "builtins.iter",
    "builtins.reversed",
    "builtins.enumerate",
    "builtins.bool",
    "builtins.repr",
    "builtins.str",
    "builtins.id",
    "builtins.isinstance",
    "builtins.type",
    "builtins.dir",
];

/// The builtins that copy a table into a new container of the same values.
const TABLE_COPIERS: &[&str] = &[
    "builtins.dict",
    "builtins.frozendict",
    "builtins.list",
    "builtins.tuple",
    "builtins.set",
    "builtins.frozenset",
];

/// Whether a call of the function outside the project `symbol` may load, run, or reload a
/// module the import graph does not follow ([`DYNAMIC_LOADERS`]).
pub(super) fn loads_dynamically(symbol: &str) -> bool {
    DYNAMIC_LOADERS.contains(&symbol)
        || (DYNAMIC_LOADER_MODULES.iter()).any(|module| symbol.starts_with(module))
}

/// A value of the import system: what code may do with it and still leave imports finding the
/// modules heki names ([`Extractor::import_system_changes`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum ImportObject {
    /// One of [`IMPORT_MODULES`].
    Module(&'static str),
    /// One of [`IMPORT_TABLES`], or [`PACKAGE_PATH`].
    Table(&'static str),
    /// A copy of `sys.modules` (`values` false) or its values or items (`values` true): the same
    /// module objects (`dict(sys.modules)["builtins"]`), which iterating `values` hands to code.
    Held { values: bool },
    /// A function [`loads_dynamically`] names.
    Loader,
    /// One of [`IMPORTERS`].
    Importer,
}

fn import_object(fqn: &str) -> Option<ImportObject> {
    if let Some(module) = IMPORT_MODULES.iter().find(|module| **module == fqn) {
        Some(ImportObject::Module(module))
    } else if let Some(table) = IMPORT_TABLES.iter().find(|table| **table == fqn) {
        Some(ImportObject::Table(table))
    } else if IMPORTERS.contains(&fqn) {
        Some(ImportObject::Importer)
    } else {
        loads_dynamically(fqn).then_some(ImportObject::Loader)
    }
}

/// The attribute `attr` of the import module `module`, when it is a value of the import system.
fn import_attribute(module: &str, attr: &str) -> Option<ImportObject> {
    import_object(&format!("{module}.{attr}"))
}

/// Whether storing or deleting the attribute `attr` of the import module `module` changes what
/// imports find: a table of `sys`, the importer of `builtins`, or anything of the other modules,
/// whose functions the import machinery and by-name imports call.
fn store_reaches_imports(module: &str, attr: &str) -> bool {
    match module {
        "sys" => matches!(import_attribute(module, attr), Some(ImportObject::Table(_))),
        "builtins" => attr == "__import__",
        _ => true,
    }
}

/// Whether storing or deleting the attribute `attr` of an object that may be a module changes
/// what imports find: its class, which may answer an import of a name its namespace lacks
/// (`sys.modules[__name__].__class__ = Lazy`), or a package's search path.
pub(super) fn module_store_reaches_imports(attr: &str) -> bool {
    matches!(attr, "__class__" | PACKAGE_PATH)
}

/// Whether a patch of the name `name` of the object a dotted string names (`named`) changes
/// what imports find: of an import module, [`store_reaches_imports`]; of a project module,
/// [`module_store_reaches_imports`].
pub(super) fn patch_reaches_imports(named: &patches::Named, name: &str) -> bool {
    match named {
        patches::Named::Outside(holder) => {
            IMPORT_MODULES.contains(&holder.as_str()) && store_reaches_imports(holder, name)
        }
        patches::Named::Module(_) => module_store_reaches_imports(name),
        patches::Named::Class(_) | patches::Named::Unknown => false,
    }
}

/// Whether the instruction `kind` changes the container `var` and hands none of its items on.
fn changes_only_itself(var: VarId, kind: &InstKind) -> bool {
    match kind {
        InstKind::SubscriptStore {
            obj, index, value, ..
        } => *obj == var && *index != var && *value != var,
        InstKind::SubscriptDelete { obj, index, .. } => *obj == var && *index != var,
        InstKind::MethodCall {
            recv,
            method,
            args,
            kwargs,
            ..
        } => {
            *recv == var
                && !passes(args, kwargs, var)
                && matches!(
                    method.as_str(),
                    "clear" | "update" | "__setitem__" | "__delitem__"
                )
        }
        _ => false,
    }
}

/// What one use of a value of the import system does with it.
enum ImportUse {
    /// The use leaves imports finding the modules heki names.
    Keeps,
    /// The use binds the value, or the attribute it reads, to another variable, whose uses
    /// decide.
    Follows(VarId, ImportObject),
    /// The use may change what imports find, or hands the value to code heki does not follow.
    Escapes,
}

/// Whether `var` is among the arguments of a call.
fn passes(args: &[VarId], kwargs: &[(Option<String>, VarId)], var: VarId) -> bool {
    args.contains(&var) || kwargs.iter().any(|(_, arg)| *arg == var)
}

impl Extractor<'_> {
    /// Whether code of the function may change what imports find
    /// ([`crate::imports::ModuleImports::loads_dynamically`]), and the names it may put a module
    /// under ([`crate::imports::ModuleImports::modules_placed`]): a use of a value of the import
    /// system ([`ImportObject`]) other than one that only reads it. A local alias or a merge of
    /// the value is followed to its own uses; anything else, an argument of a call heki does not
    /// know reads it, a store in a global, a class attribute, an attribute or a container, a
    /// return, leaves it to code heki does not follow, which may change it. One pass over the
    /// function, each variable once, on the function's walk budget.
    pub(super) fn import_system_changes(&self) -> (bool, BTreeSet<Named>) {
        let f = self.shape.f;
        let defined = (f.params.iter().map(|p| p.var))
            .chain(
                f.blocks
                    .iter()
                    .flat_map(|b| b.phis.iter().map(|phi| phi.dst)),
            )
            .chain(
                f.blocks
                    .iter()
                    .flat_map(|b| b.insts.iter().filter_map(|i| i.kind.dst())),
            );
        let valued = defined.filter_map(|var| match self.types.get(&var) {
            Some(Val::Ref(fqn)) => Some((var, import_object(fqn)?)),
            _ => None,
        });
        let insts = || f.blocks.iter().flat_map(|b| &b.insts);
        // A package that changes its search path gets submodules from directories heki does not
        // see; a store into another module's is a write of its attribute
        // ([`module_store_reaches_imports`]).
        let mut changes = insts().any(
            |inst| matches!(&inst.kind, InstKind::StoreGlobal { name, .. } if name == PACKAGE_PATH),
        );
        let mut placed = BTreeSet::new();
        let named_objects = insts().filter_map(|inst| match &inst.kind {
            InstKind::LoadGlobal { dst, name, .. } | InstKind::LoadName { dst, name }
                if name == "__builtins__" =>
            {
                Some((*dst, ImportObject::Module("builtins")))
            }
            InstKind::LoadGlobal { dst, name, .. } | InstKind::LoadName { dst, name }
                if name == PACKAGE_PATH =>
            {
                Some((*dst, ImportObject::Table(PACKAGE_PATH)))
            }
            InstKind::AttrLoad { dst, attr, .. } if attr == PACKAGE_PATH => {
                Some((*dst, ImportObject::Table(PACKAGE_PATH)))
            }
            _ => None,
        });
        let uses = |(var, object): (VarId, ImportObject)| {
            (self.shape.readers(var).iter()).map(move |&at| (at, self.import_use(var, object, at)))
        };
        let next = |value, out: &mut Vec<_>| {
            out.extend(uses(value).filter_map(|(_, used)| match used {
                ImportUse::Follows(next, object) => Some((next, object)),
                _ => None,
            }));
        };
        let visit = |(var, object)| {
            for (at, _) in
                uses((var, object)).filter(|(_, used)| matches!(used, ImportUse::Escapes))
            {
                changes = true;
                placed.extend(self.places(var, object, at));
            }
            Visit::<()>::Expand
        };
        // Past the budget the function may do anything with the values not yet visited.
        let open = reach(&self.walk_budget, valued.chain(named_objects), next, visit).is_open();
        placed.extend(open.then_some(ANY_MODULE));
        (changes || open, placed)
    }

    /// The names the use `at` of `object`, held by `var`, which leaves it changed or handed on
    /// ([`ImportUse::Escapes`]), may put a module under: the key of a store into `sys.modules`,
    /// and any name when heki cannot read it, where other code gets the table, or where the code
    /// changes the finders. The directories the import system searches are the question of
    /// [`crate::resolver::ProjectDecls::module_found`].
    fn places(&self, var: VarId, object: ImportObject, at: Use) -> Vec<Named> {
        let any = || vec![ANY_MODULE];
        let kind = match at {
            Use::Inst(b, i) => Some(&self.shape.f.block(b).insts[i as usize].kind),
            _ => None,
        };
        match object {
            ImportObject::Table(SYS_MODULES) => match kind {
                Some(InstKind::SubscriptStore {
                    obj, index, value, ..
                }) if *obj == var && *index != var && *value != var => self.placed_under(*index),
                Some(InstKind::MethodCall {
                    recv, method, args, ..
                }) if *recv == var && matches!(method.as_str(), "setdefault" | "__setitem__") => {
                    args.first().map_or_else(any, |&key| self.placed_under(key))
                }
                Some(InstKind::MethodCall {
                    recv,
                    method,
                    args,
                    kwargs,
                    ..
                }) if *recv == var && method == "update" => {
                    self.placed_by_update(args, kwargs).unwrap_or_else(any)
                }
                // Without its entry, the import looks for the module again.
                Some(InstKind::SubscriptDelete { .. }) => Vec::new(),
                Some(InstKind::MethodCall { recv, method, .. })
                    if *recv == var && matches!(method.as_str(), "pop" | "clear") =>
                {
                    Vec::new()
                }
                _ => any(),
            },
            ImportObject::Table("sys.meta_path" | "sys.path_hooks") => any(),
            // A new table in place of one of them (`sys.modules = {**sys.modules, name: module}`).
            ImportObject::Module("sys") => match kind {
                Some(InstKind::AttrStore { attr, .. })
                    if matches!(attr.as_str(), "modules" | "meta_path" | "path_hooks") =>
                {
                    any()
                }
                _ => Vec::new(),
            },
            _ => Vec::new(),
        }
    }

    /// The module names `sys.modules.update(*args, **kwargs)` may put a module under: each keyword,
    /// and the keys of a dict display nothing else reads, which no code then adds a key to. `None`
    /// for any other argument.
    fn placed_by_update(
        &self,
        args: &[VarId],
        kwargs: &[(Option<String>, VarId)],
    ) -> Option<Vec<Named>> {
        let keywords = (kwargs.iter()).map(|(name, _)| Some(vec![Named::Module(name.clone()?)]));
        let keys = args.iter().flat_map(|&arg| {
            let entries = match self.shape.inst(arg).map(|i| &i.kind) {
                Some(InstKind::DictLiteral { entries, .. })
                    if self.shape.readers(arg).len() == 1 =>
                {
                    &entries[..]
                }
                _ => return vec![None],
            };
            (entries.iter())
                .map(|entry| match entry {
                    DictEntry::KeyValue { key, .. } => Some(self.placed_under(*key)),
                    DictEntry::Unpack { .. } => None,
                })
                .collect()
        });
        let placed: Option<Vec<_>> = keywords.chain(keys).collect();
        placed.map(|placed| placed.concat())
    }

    /// The module names the key `key` of `sys.modules` may be.
    fn placed_under(&self, key: VarId) -> Vec<Named> {
        let Some(texts) = self.package_texts(key) else {
            return vec![ANY_MODULE];
        };
        (texts.into_iter())
            .map(|text| match text {
                Text::Whole(name) => Named::Module(name.to_string()),
                Text::Head(head) => Named::Under(head.to_string()),
            })
            .collect()
    }

    fn import_use(&self, var: VarId, object: ImportObject, at: Use) -> ImportUse {
        let f = self.shape.f;
        let kind = match at {
            Use::Phi(b, i) => return ImportUse::Follows(f.block(b).phis[i as usize].dst, object),
            Use::Terminator(b) => {
                return match f.block(b).terminator {
                    Terminator::Branch { .. } => ImportUse::Keeps,
                    _ => ImportUse::Escapes,
                };
            }
            Use::Inst(b, i) => &f.block(b).insts[i as usize].kind,
        };
        let keeps = |reads: bool| {
            if reads {
                ImportUse::Keeps
            } else {
                ImportUse::Escapes
            }
        };
        match (object, kind) {
            // A class body's binding is an attribute of the class, which any code may read.
            (_, InstKind::Copy { dst, .. }) if !f.is_class_body => ImportUse::Follows(*dst, object),
            (_, InstKind::Delete { .. }) => ImportUse::Keeps,
            // The copy holds the table's own modules: changing the copy leaves the table and them
            // as they are, and code the copy is handed to may change them.
            (ImportObject::Held { values }, kind) => {
                if values && self.iterates(var, kind) {
                    ImportUse::Escapes
                } else {
                    match self.table_use(SYS_MODULES, Some(values), var, kind) {
                        ImportUse::Escapes if changes_only_itself(var, kind) => ImportUse::Keeps,
                        used => used,
                    }
                }
            }
            (
                _,
                InstKind::Copy { .. } | InstKind::StoreGlobal { .. } | InstKind::StoreDeref { .. },
            ) => keeps(
                self.shape
                    .inst(var)
                    .is_some_and(|i| matches!(i.kind, InstKind::Import { .. })),
            ),
            (ImportObject::Table(table), kind) => self.table_use(table, None, var, kind),
            (ImportObject::Module(module), kind) => self.module_use(module, var, kind),
            (
                ImportObject::Importer,
                InstKind::Call {
                    callee_var,
                    args,
                    kwargs,
                    ..
                },
            ) => keeps(*callee_var == Some(var) && !passes(args, kwargs, var)),
            _ => ImportUse::Escapes,
        }
    }

    /// What the instruction `kind` does with the table `var`, `table`: a module `sys.modules`
    /// holds under a constant name is that module (`sys.modules["builtins"]`), whose own uses
    /// decide, and so do the uses of a copy, a merge, or a view of its values (`held`, [`ImportObject::Held`], and
    /// whether it is the values);
    /// any other use keeps imports finding the same modules when it only reads.
    fn table_use(&self, table: &str, held: Option<bool>, var: VarId, kind: &InstKind) -> ImportUse {
        let named = match kind {
            InstKind::SubscriptLoad {
                dst,
                obj,
                key_const: Some(key),
                ..
            } if *obj == var => Some((*dst, key.as_str())),
            InstKind::MethodCall {
                dst,
                recv,
                method,
                args,
                ..
            } if *recv == var && matches!(method.as_str(), "get" | "__getitem__") => (args.first())
                .and_then(|&key| self.shape.str_const(key))
                .map(|key| (*dst, key)),
            _ => None,
        };
        let copy = (table == SYS_MODULES).then(|| match kind {
            InstKind::MethodCall {
                dst,
                recv,
                method,
                args,
                ..
            } if *recv == var && args.is_empty() => match method.as_str() {
                "values" | "items" => Some((*dst, true)),
                "copy" => Some((*dst, held == Some(true))),
                _ => None,
            },
            InstKind::Call {
                dst,
                callee_var,
                args,
                kwargs,
                ..
            } if args.first() == Some(&var)
                && !passes(&args[1..], kwargs, var)
                && self.callee_among(*callee_var, TABLE_COPIERS) =>
            {
                Some((*dst, held == Some(true)))
            }
            // A merge holds the same modules (`sys.modules | {}`); one into the table changes it.
            InstKind::BinOp {
                dst,
                lhs,
                rhs,
                in_place,
                ..
            } if (*lhs == var || *rhs == var) && (held.is_some() || !in_place) => {
                Some((*dst, held == Some(true)))
            }
            _ => None,
        });
        if let Some(Some((dst, values))) = copy {
            ImportUse::Follows(dst, ImportObject::Held { values })
        } else if table == SYS_MODULES
            && let Some((dst, name)) = named
            && let Some(module @ ImportObject::Module(_)) = import_object(name)
        {
            ImportUse::Follows(dst, module)
        } else if self.reads_table(var, kind) {
            ImportUse::Keeps
        } else {
            ImportUse::Escapes
        }
    }

    /// Whether the instruction `kind` iterates `var` or runs a comprehension over it.
    fn iterates(&self, var: VarId, kind: &InstKind) -> bool {
        match kind {
            InstKind::MakeIter { iterable, .. } => *iterable == var,
            InstKind::MakeGenExpr { outer_iter, .. } => *outer_iter == var,
            InstKind::Call {
                callee_var: None,
                callee,
                args,
                ..
            } => callee.starts_with("__comp_") && args.first() == Some(&var),
            _ => false,
        }
    }

    /// Whether the instruction `kind` only reads the table `var`.
    fn reads_table(&self, var: VarId, kind: &InstKind) -> bool {
        match kind {
            InstKind::SubscriptLoad { obj, index, .. } => *obj == var && *index != var,
            InstKind::Compare { op, lhs, .. } => match op {
                CompareOpKind::In | CompareOpKind::NotIn => *lhs != var,
                _ => true,
            },
            InstKind::MakeIter { .. }
            | InstKind::UnaryOp { .. }
            | InstKind::Format { .. }
            | InstKind::Convert { .. }
            | InstKind::BuildString { .. } => true,
            InstKind::BinOp { in_place, .. } => !in_place,
            InstKind::MakeGenExpr {
                outer_iter,
                captured,
                ..
            } => *outer_iter == var && !captured.contains(&var),
            InstKind::AttrLoad { attr, .. } => TABLE_READ_METHODS.contains(&attr.as_str()),
            InstKind::MethodCall {
                recv,
                method,
                args,
                kwargs,
                ..
            } => {
                *recv == var
                    && TABLE_READ_METHODS.contains(&method.as_str())
                    && !passes(args, kwargs, var)
            }
            // Before Python 3.12 a comprehension is a function that receives its iterable.
            InstKind::Call {
                callee_var: None,
                callee,
                args,
                kwargs,
                ..
            } if callee.starts_with("__comp_") => {
                args.first() == Some(&var) && !passes(&args[1..], kwargs, var)
            }
            InstKind::Call {
                callee_var,
                args,
                kwargs,
                ..
            } => {
                self.callee_among(*callee_var, TABLE_READERS)
                    && args.first() == Some(&var)
                    && !passes(&args[1..], kwargs, var)
            }
            _ => false,
        }
    }

    /// What the instruction `kind` does with the import module `var`, `module`: an attribute
    /// read is followed when it is a value of the import system, and a store keeps imports
    /// finding the same modules unless [`store_reaches_imports`].
    fn module_use(&self, module: &'static str, var: VarId, kind: &InstKind) -> ImportUse {
        let attribute = |dst: VarId, attr: &str| match import_attribute(module, attr) {
            _ if attr == "__dict__" => ImportUse::Escapes,
            Some(object) => ImportUse::Follows(dst, object),
            None => ImportUse::Keeps,
        };
        let store = |attr: &str| {
            if store_reaches_imports(module, attr) {
                ImportUse::Escapes
            } else {
                ImportUse::Keeps
            }
        };
        match kind {
            InstKind::AttrLoad { dst, attr, .. } => attribute(*dst, attr),
            InstKind::AttrStore { obj, attr, value } if *obj == var && *value != var => store(attr),
            InstKind::AttrDelete { attr, .. } => store(attr),
            InstKind::MethodCall {
                recv,
                method,
                args,
                kwargs,
                ..
            } if *recv == var && !passes(args, kwargs, var) && !method.starts_with("__") => {
                match import_attribute(module, method) {
                    Some(ImportObject::Loader) => ImportUse::Escapes,
                    _ => ImportUse::Keeps,
                }
            }
            InstKind::Call {
                dst,
                callee_var,
                args,
                kwargs,
                ..
            } if args.first() == Some(&var) && !passes(&args[1..], kwargs, var) => {
                let name = args.get(1).and_then(|&name| self.shape.str_const(name));
                match (self.callee_symbol(*callee_var), name) {
                    (Some("builtins.hasattr"), _) => ImportUse::Keeps,
                    (Some(symbol), _) if TABLE_READERS.contains(&symbol) => ImportUse::Keeps,
                    (Some("builtins.getattr"), Some(name)) => attribute(*dst, name),
                    (Some("builtins.setattr" | "builtins.delattr"), Some(name)) => store(name),
                    _ => ImportUse::Escapes,
                }
            }
            InstKind::SubscriptLoad { obj, index, .. } => {
                if *obj == var && *index != var {
                    ImportUse::Keeps
                } else {
                    ImportUse::Escapes
                }
            }
            InstKind::Compare { .. } | InstKind::UnaryOp { .. } => ImportUse::Keeps,
            _ => ImportUse::Escapes,
        }
    }

    /// The function outside the project the callee `callee` is, by name.
    fn callee_symbol(&self, callee: Option<VarId>) -> Option<&str> {
        match self.types.get(&callee?)? {
            Val::Ref(symbol) => Some(symbol),
            _ => None,
        }
    }

    fn callee_among(&self, callee: Option<VarId>, among: &[&str]) -> bool {
        self.callee_symbol(callee)
            .is_some_and(|symbol| among.contains(&symbol))
    }

    /// Whether a call of a function the catalog tags `environment = "import"`, passed `passed`,
    /// imports or finds a module of the project: every module it may name
    /// ([`Self::imported_texts`]) is one that the import finds in the project (`"pkg.config"`, a
    /// module constant; `ProjectDecls::holds_module`), or starts with a package holding only
    /// the project's modules and a dot (`f"pkg.parser.{name}"`, `"pkg.parser." + name`;
    /// `ProjectDecls::holds_modules_starting_with`).
    pub(super) fn imports_project_module(&self, passed: &Passed<'_>) -> bool {
        let project = self.cx.project;
        self.imported_texts(passed, IMPORTLIB_NAME, Some(IMPORTLIB_PACKAGE), None)
            .is_some_and(|(names, _)| {
                names.iter().all(|name| match name {
                    Named::Under(head) => project.holds_modules_starting_with(head),
                    Named::Module(module) => project.holds_module(module),
                })
            })
    }

    /// Record the import site of a call of `symbol` in block `bb` when the catalog says it
    /// loads a module by name (`heki_kb::EcosystemEntry::loads_module`).
    pub(super) fn import_by_name(&mut self, bb: BlockId, symbol: &str, call: &Call<'_>) {
        let Some(loads) = self
            .cx
            .catalog(symbol)
            .and_then(|e| e.loads_module.as_deref())
        else {
            return;
        };
        // One of several values a call may run, an open callable/receiver, or an open attribute on
        // a project module receiver (`loader.import_module(...)` where `loader` rebinds it).
        let open_method_member = match &self.f.block(self.pos.0).insts[self.pos.1].kind {
            InstKind::MethodCall { method, .. } => call.recv_var.is_some_and(|rv| {
                matches!(self.val(rv).map(Val::closed), Some(Val::Ref(recv_mod))
                    if self.open_module_member(recv_mod, method))
            }),
            _ => false,
        };
        let open_callee = open_method_member
            || call.value.is_some_and(|v| self.open_import_callee(v))
            || call.recv_var.is_some_and(|v| self.open_import_callee(v));
        if self.alternative_calls.contains(&self.pos) || open_callee {
            self.push_import_site(
                bb,
                call,
                ImportForm::MaybeByName,
                (Answer::Open, Spelling::Absolute),
            );
            return;
        }
        let passed = call.passed();
        let name_var = passed.var(slot(&loads.name));
        let name_open = name_var.is_some_and(|v| self.arg_from_hook(v));
        let pkg_open = loads
            .package
            .as_ref()
            .and_then(|p| passed.var(slot(p)))
            .is_some_and(|v| {
                name_var
                    .and_then(|nv| self.package_texts(nv))
                    .is_some_and(|ts| ts.iter().any(|t| t.text().starts_with('.')))
                    && self.arg_from_hook(v)
            });
        let (modules, spelling) = if name_open || pkg_open {
            (Answer::Open, Spelling::Absolute)
        } else {
            match self.imported_texts(
                &passed,
                slot(&loads.name),
                loads.package.as_ref().map(slot),
                loads.level.as_ref().map(slot),
            ) {
                Some((names, spelling)) => (Answer::Known(names), spelling),
                None => (Answer::Open, Spelling::Absolute),
            }
        };
        self.push_import_site(bb, call, ImportForm::ByName, (modules, spelling));
    }

    /// Whether `member` on project module `recv_mod` may be rebound, conditionally bound, deleted,
    /// or intercepted by a hook/shadowed submodule.
    fn open_module_member(&self, recv_mod: &str, member: &str) -> bool {
        let Some(m) = self.cx.project.module(recv_mod) else {
            return false;
        };
        self.attr_from_hook(recv_mod, member, true)
            || self
                .cx
                .named(&format!("{recv_mod}.{member}"))
                .opening()
                .is_some()
            || (m.import_candidates.as_deref()).is_some_and(|s| s.contains(member))
            || m.alias_paths.contains_key(member)
            || m.deleted_names.contains(member)
            || m.rebound_imports
                .as_deref()
                .is_some_and(|s| s.contains(member))
            || m.rebound_definitions.contains(member)
            || self
                .cx
                .project
                .import_rebound_by_project(m, member, self.cx.asker())
    }

    /// Whether the callable or receiver `var` of a by-name import call may hold another object at
    /// run time: a hooked/shadowed value, a non-import `Val::Open`, or a module import explicitly
    /// rebound by code (excluding `globals()` / `exec` and external star imports alone).
    fn open_import_callee(&self, var: VarId) -> bool {
        if self.derived_from_hook(var) {
            return true;
        }
        let Some(Val::Open(_)) = self.val(var) else {
            return false;
        };
        let m = self.cx.module;
        let root = self.shape.copy_root(var);
        let bound_import = self.defs.get(&root).and_then(|i| match &i.kind {
            InstKind::LoadGlobal { name, .. } | InstKind::LoadName { name, .. } => {
                Some(name.as_str())
            }
            InstKind::Import { .. } => self.f.var_name(root),
            _ => None,
        });
        bound_import
            .filter(|name| m.imports.contains_key(*name))
            .is_none_or(|name| {
                let target_open = m
                    .imports
                    .get(name)
                    .is_some_and(|t| self.cx.named(t).opening().is_some());
                target_open
                    || (m.import_candidates.as_deref()).is_some_and(|s| s.contains(name))
                    || m.alias_paths.contains_key(name)
                    || m.deleted_names.contains(name)
                    || (!self.cx.ir().constants.dynamic
                        && (m.rebound_imports.as_deref()).is_some_and(|s| s.contains(name)))
                    || self
                        .cx
                        .project
                        .import_rebound_by_project(m, name, self.cx.asker())
            })
    }

    /// Record the import site of an unresolved call `name` in block `bb` that may be one
    /// importing a module by name: a function or method named like a catalog entry with
    /// `loads_module` (`loader.import_module(...)` on an object of unknown class), or a value
    /// that is one of several named objects, some of them such an entry
    /// (`load = importlib.import_module if flag else print`), also as one candidate
    /// ([`Val::Open`]: `importlib` may be bound again). Its modules are open: the call may be
    /// another function.
    pub(super) fn maybe_import_by_name(&mut self, bb: BlockId, name: &str, call: &Call<'_>) {
        let named = |fqn: &String| {
            self.cx
                .catalog(fqn)
                .is_some_and(|e| e.loads_module.is_some())
        };
        let held = match call.value.and_then(|v| self.val(v)).map(Val::closed) {
            Some(Val::OneOf(fqns)) => fqns.iter().any(named),
            _ => false,
        };
        let last = name.rsplit('.').next().unwrap_or(name);
        if held || (is_dotted_name(name) && self.cx.kb.may_load_module(last)) {
            self.push_import_site(
                bb,
                call,
                ImportForm::MaybeByName,
                (Answer::Open, Spelling::Absolute),
            );
        }
    }

    /// Record the module the import statement `inst` at `span` imports when the function runs
    /// ([`crate::EffectSummary::imported`]): one under `if TYPE_CHECKING:` never runs, and one
    /// of the module body runs when the module loads.
    pub(super) fn imported_by_statement(&mut self, inst: &InstKind, span: Span) {
        if let InstKind::Import { .. } = inst
            && self.timing_at(span) == Timing::Function
            && let Some(module) = self.cx.imported_module(span)
        {
            let name = ImportedName::Module(module.to_owned());
            self.imported_at(name, STATEMENT, span);
        }
    }

    /// Record the modules a call of `symbol` imports by name when the catalog says it loads
    /// one (`heki_kb::EcosystemEntry::loads_module`; [`crate::EffectSummary::imported`]): each
    /// one the code fixes for the name ([`Self::imported_texts`]), else the function's own
    /// parameter the name is, as itself, which each call of the function decides, else a
    /// module heki cannot tell.
    pub(super) fn imported_by_call(&mut self, symbol: &str, call: &Call<'_>) {
        let Some(loads) = (self.cx.catalog(symbol)).and_then(|e| e.loads_module.as_deref()) else {
            return;
        };
        let passed = call.passed();
        let fixed = self.imported_texts(
            &passed,
            slot(&loads.name),
            loads.package.as_ref().map(slot),
            loads.level.as_ref().map(slot),
        );
        let names: Vec<ImportedName> = match fixed {
            Some((names, _)) => (names.into_iter())
                .map(|named| match named {
                    Named::Module(module) => ImportedName::Module(module),
                    Named::Under(head) => ImportedName::Under(head),
                })
                .collect(),
            // A name the call imports relative to a package (`level` past 0) is no module a
            // caller's constant names by itself.
            None => {
                let absolute = match loads.level.as_ref().map(|l| passed.bound(slot(l))) {
                    None | Some(resolver::BoundArg::Unbound) => true,
                    Some(resolver::BoundArg::Var(level)) => self.shape.int_const(level) == Some(0),
                    Some(resolver::BoundArg::Unpacked) => false,
                };
                let param = (passed.var(slot(&loads.name)))
                    .and_then(|v| self.own_param(v))
                    .filter(|_| absolute);
                vec![param.map_or(ImportedName::Unknown, ImportedName::Param)]
            }
        };
        for name in names {
            self.imported_at(name, symbol, call.span);
        }
    }

    /// Add the module `name` that the import `by` at `span` imports to the function's fact.
    fn imported_at(&mut self, name: ImportedName, by: &str, span: Span) {
        let import = self.hop(by.to_owned(), span);
        let imported = self.summary.imported.get_or_insert_default();
        imported.add_own(name, import);
    }

    /// When code of the function at `span` runs, as an import statement there would: never
    /// under `if TYPE_CHECKING:` (`heki_semantic::SemanticModel::in_type_checking`), else while
    /// the module loads in its body, and when the function runs elsewhere.
    pub(super) fn timing_at(&self, span: Span) -> Timing {
        if self.cx.semantic.in_type_checking(span.start) {
            Timing::TypeChecking
        } else if self.key.qualname == "<module>" {
            Timing::Body
        } else {
            Timing::Function
        }
    }

    /// Record a call in block `bb` as an import site of `form`.
    fn push_import_site(
        &mut self,
        bb: BlockId,
        call: &Call<'_>,
        form: ImportForm,
        (modules, spelling): (Answer<Vec<Named>>, Spelling),
    ) {
        // A class body's own paths say nothing of whether its class statement runs.
        let unconditional =
            !self.f.is_class_body && LastBindings::of(self.shape).always_runs(self.shape, bb);
        let handlers = (self.import_handlers)
            .get_or_init(|| ImportHandlers::new(self.shape, &self.cx.ir().constants.shadowed));
        self.imports.push(ImportSite {
            span: call.span,
            qualname: self.key.qualname.clone(),
            form,
            modules,
            by_root_name: false,
            spelling,
            timing: Answer::Known(self.timing_at(call.span)),
            handled: handlers.taken_at(bb),
            raised_again: handlers.raised_again_at(bb),
            unconditional,
            lazy: false,
            lazy_allowed: false,
            read_while_loading: false,
            binds: None,
            read_by_annotations: false,
        });
    }

    /// Every module a call importing or finding a module by name may name, made absolute: each
    /// text the code fixes for its argument `name` (a module constant included), a relative
    /// one anchored at each text the argument `package` may hold
    /// ([`absolute_module_name`]); a text known only by how it starts names the modules under
    /// it. With them, how the call spells them: a module is named relatively when only relative
    /// texts anchored at the module's own name give it. `None` when a text is unknown, a
    /// relative name has no package to be anchored at or climbs past its top-level package, or
    /// the call passes a `level` other than `0`.
    /// Record `inst` when its value is a project module it reaches without importing it
    /// ([`AccessKind::ModuleRead`]): an attribute (`pkg._impl`, `pkg.helpers.impl` holding
    /// it), a subscript, or a call giving the module (`getattr(pkg, "_impl")`), and an import
    /// of a name holding another module than the one it names (`from pkg.helpers import
    /// impl`). `sys.modules["m"]` reaches any module heki can name. Preserves openness so an
    /// ambiguous conditional binding is never promoted to an exact report.
    pub(super) fn module_read(&mut self, inst: &InstKind, span: Span) {
        let Some(val) = inst.dst().and_then(|v| self.val(v)) else {
            return;
        };
        let mut open = matches!(val, Val::Open(_));
        let Val::Ref(module) = val.closed() else {
            return;
        };
        let held = |v: VarId| self.val(v).map(Val::closed);
        if let InstKind::AttrLoad { obj, .. } | InstKind::SubscriptLoad { obj, .. } = inst
            && matches!(self.val(*obj), Some(Val::Open(_)))
        {
            open = true;
        }
        let project = self.cx.project;
        let is_sys_modules = matches!(
            inst,
            InstKind::SubscriptLoad { obj, index, .. }
                if matches!(held(*obj), Some(Val::Ref(h)) if h == SYS_MODULES)
                    && !self.derived_from_hook(*obj)
                    && !self.arg_from_hook(*index)
        );
        // Any value derived from a package `__getattr__` hook (attribute access, `getattr`,
        // `from`-import, or module alias/re-export) stays open except for direct `sys.modules[...]`
        // lookups, which bypass package hooks.
        if !is_sys_modules
            && matches!(
                inst,
                InstKind::Import { .. }
                    | InstKind::AttrLoad { .. }
                    | InstKind::SubscriptLoad { .. }
                    | InstKind::Call { .. }
                    | InstKind::MethodCall { .. }
            )
            && inst.dst().is_some_and(|dst| self.derived_from_hook(dst))
        {
            open = true;
        }
        let of_project = || matches!(project.symbol(module), resolver::Symbol::Module);
        let reached = match inst {
            InstKind::SubscriptLoad { .. } if is_sys_modules => true,
            InstKind::Import { .. } => {
                self.cx
                    .import_target(span)
                    .is_some_and(|named| named != module)
                    && of_project()
            }
            InstKind::AttrLoad { .. } | InstKind::SubscriptLoad { .. } => of_project(),
            // A call that recorded an import site of its own (`Self::import_by_name`) is that
            // import, which its report already counts.
            InstKind::Call { .. } | InstKind::MethodCall { .. } => {
                !self.imports.last().is_some_and(|site| site.span == span) && of_project()
            }
            _ => false,
        };
        if reached {
            let timing = AccessKind::ModuleRead(self.timing_at(span));
            let mut read = ExternalAccess::new(timing, module.clone(), span);
            read.open = open;
            self.external.push(read);
        }
    }

    /// Whether looking up `attr` on project module `module` may be intercepted by a package
    /// `__getattr__` hook or a package attribute shadowing a sibling submodule, directly (when
    /// `check_first` is true; false for bare global reads inside `module` itself) or through
    /// re-exported `from`-imports and module-level aliases (conservatively returning `true` if
    /// alias resolution exceeds 8 hops).
    fn attr_from_hook(&self, module: &str, attr: &str, check_first: bool) -> bool {
        const MAX_HOPS: usize = 8;
        let project = self.cx.project;
        let mut stack: Vec<(&str, &str)> = vec![(module, attr)];
        let mut hops = 0usize;
        while let Some((cur_mod, cur_attr)) = stack.pop() {
            if check_first || hops > 0 {
                if project.package_hook_may_serve(cur_mod, cur_attr) {
                    return true;
                }
                let sub_fqn = if cur_mod == heki_semantic::RootPackage::FILE {
                    cur_attr.to_owned()
                } else {
                    format!("{cur_mod}.{cur_attr}")
                };
                if project.module(&sub_fqn).is_some()
                    && (self.star_may_shadow(cur_mod, cur_attr)
                        || project.module(cur_mod).is_some_and(|m| {
                            m.binds(cur_attr)
                                && m.fixed_import(cur_attr).map(String::as_str)
                                    != Some(sub_fqn.as_str())
                        }))
                {
                    return true;
                }
            }
            if hops >= MAX_HOPS {
                return true;
            }
            hops += 1;
            let Some(m) = project.module(cur_mod) else {
                continue;
            };
            if m.imports.contains_key(cur_attr)
                && project.import_rebound_by_project(m, cur_attr, self.cx.asker())
            {
                return true;
            }
            if let Some(stars) = m.star_imports.as_deref() {
                for src in stars {
                    if src != cur_mod && project.star_import_may_bind(cur_mod, src, cur_attr) {
                        stack.push((src.as_str(), cur_attr));
                    }
                }
            }
            if let Some(raw) = m.imports.get(cur_attr) {
                if let Some((parent, leaf)) = raw.rsplit_once('.') {
                    if project.module(raw).is_some()
                        && parent.match_indices('.').any(|(dot, _)| {
                            let rest = &parent[dot + 1..];
                            let seg = rest.split('.').next().unwrap_or(rest);
                            self.submodule_shadowed_on(&parent[..dot], seg)
                        })
                    {
                        return true;
                    }
                    if (parent, leaf) != (cur_mod, cur_attr) {
                        stack.push((parent, leaf));
                    }
                } else if project.module(raw).is_some()
                    && cur_mod != heki_semantic::RootPackage::FILE
                {
                    stack.push((heki_semantic::RootPackage::FILE, raw.as_str()));
                }
            }
            let aliases = m
                .aliases
                .get(cur_attr)
                .map(String::as_str)
                .into_iter()
                .chain(
                    m.alias_paths
                        .get(cur_attr)
                        .into_iter()
                        .flatten()
                        .map(String::as_str),
                );
            for raw in aliases {
                for (dot, _) in raw.match_indices('.') {
                    let rest = &raw[dot + 1..];
                    let leaf = rest.split('.').next().unwrap_or(rest);
                    stack.push((&raw[..dot], leaf));
                }
            }
        }
        false
    }

    fn submodule_shadowed_on(&self, pkg: &str, attr: &str) -> bool {
        let project = self.cx.project;
        let sub_fqn = format!("{pkg}.{attr}");
        project.module(&sub_fqn).is_some()
            && (self.star_may_shadow(pkg, attr)
                || project.module(pkg).is_some_and(|m| {
                    m.deleted_names.contains(attr)
                        || (m.binds(attr)
                            && m.fixed_import(attr).map(String::as_str) != Some(sub_fqn.as_str()))
                }))
    }

    fn star_may_shadow(&self, package: &str, name: &str) -> bool {
        let mut guard = self.hook_walks.star_shadow.0.borrow_mut();
        let (budget, cache) = &mut *guard;
        *cache
            .entry((package.to_owned(), name.to_owned()))
            .or_insert_with(|| {
                self.cx
                    .project
                    .package_star_may_shadow(budget, package, name)
            })
    }

    /// Whether `import a.b as c` (binding a dotted module path) walks through a package attribute
    /// that may be intercepted by a hook or shadowed by a package binding.
    fn dotted_import_from_hook(&self, v: VarId) -> bool {
        matches!(self.val(v).map(Val::closed), Some(Val::Ref(bound)) if bound
        .match_indices('.')
        .any(|(dot, _)| {
            let rest = &bound[dot + 1..];
            let leaf = rest.split('.').next().unwrap_or(rest);
            self.attr_from_hook(&bound[..dot], leaf, true)
        }))
    }

    /// Whether a `from`-import at `span` importing `name` may be intercepted by a hook or shadow.
    fn imported_attr_from_hook(&self, span: Span, name: &str, relative: bool) -> bool {
        let from_pkg = self.cx.import_target(span).and_then(|full| {
            full.strip_suffix(name)
                .and_then(|prefix| prefix.strip_suffix('.'))
                .or_else(|| (relative && full == name).then_some(heki_semantic::RootPackage::FILE))
        });
        from_pkg.is_some_and(|pkg| self.attr_from_hook(pkg, name, true))
    }

    /// Exact-by-construction provenance check: returns `false` only when `v` is directly
    /// established through a non-hooked, non-shadowed import, alias, attribute lookup, constant
    /// `getattr`, or `sys.modules[...]` subscript; returns `true` (open) for hooked/shadowed
    /// lookups and for any indirect container, call, iterator, parameter, or phi origin.
    fn inst_from_hook(&self, v: VarId) -> bool {
        let Some(inst) = self.defs.get(&v) else {
            return true;
        };
        if self.f.is_module_body
            && let Some(bound) = self.f.var_name(v)
            && self.cx.module.imports.contains_key(bound)
            && self
                .cx
                .project
                .import_rebound_by_project(self.cx.module, bound, self.cx.asker())
        {
            return true;
        }
        match &inst.kind {
            InstKind::Copy { .. } => false,
            InstKind::SubscriptLoad { obj, index, .. } => {
                !matches!(self.val(*obj).map(Val::closed), Some(Val::Ref(h)) if h == SYS_MODULES)
                    || self.arg_from_hook(*index)
            }
            InstKind::AttrLoad { obj, attr, .. } => !matches!(
                self.val(*obj).map(Val::closed),
                Some(Val::Ref(pkg)) if !self.attr_from_hook(pkg, attr, true)
            ),
            InstKind::Call {
                callee_var, args, ..
            } if self.callee_symbol(*callee_var) == Some("builtins.getattr") => !matches!(
                (
                    args.first().and_then(|o| self.val(*o).map(Val::closed)),
                    args.get(1)
                        .filter(|&&a| !self.arg_from_hook(a))
                        .and_then(|a| self.resolved_str(*a)),
                ),
                (Some(Val::Ref(pkg)), Some(attr)) if !self.attr_from_hook(pkg, &attr, true)
            ),
            InstKind::Import {
                module: None,
                relative: false,
                ..
            } => self.dotted_import_from_hook(v),
            InstKind::Import { name, relative, .. } => {
                self.imported_attr_from_hook(inst.span, name, *relative)
            }
            InstKind::LoadGlobal { name, .. } | InstKind::LoadName { name, .. } => {
                let m = self.cx.module;
                let direct = m.imports.contains_key(name)
                    || m.aliases.contains_key(name)
                    || m.alias_paths.contains_key(name)
                    || (!m.binds(name)
                        && matches!(
                            self.val(v).map(Val::closed),
                            Some(Val::Ref(s)) if s.starts_with("builtins.")
                        ));
                !direct || self.attr_from_hook(&m.module_name, name, false)
            }
            _ => true,
        }
    }

    /// Direct SSA predecessors of `v` along exact-provenance operations (`Copy`, `AttrLoad`,
    /// `builtins.getattr`, and `sys.modules[...]` subscript receivers).
    fn hook_predecessors(&self, v: VarId, out: &mut Vec<VarId>) {
        if let Def::Inst(b, idx) = self.shape.def(v) {
            match &self.f.block(b).insts[idx as usize].kind {
                InstKind::Copy { src, .. } | InstKind::AttrLoad { obj: src, .. } => {
                    out.push(*src);
                }
                InstKind::SubscriptLoad { obj, .. } if matches!(self.val(*obj).map(Val::closed), Some(Val::Ref(h)) if h == SYS_MODULES) =>
                {
                    out.push(*obj);
                }
                InstKind::Call {
                    callee_var, args, ..
                } if self.callee_symbol(*callee_var) == Some("builtins.getattr") => {
                    out.extend(callee_var.iter().copied());
                    out.extend(args.first().copied());
                }
                _ => {}
            }
        }
    }

    /// Whether `start` flows from an attribute access, `getattr`, `from`-import, or module alias
    /// that may be intercepted by a package `__getattr__` hook. Shares one `Closure` and one
    /// function-sized `Budget` across all queries in the function.
    fn derived_from_hook(&self, start: VarId) -> bool {
        let (budget, closure) = self.hook_walks.derived.get_or_init(|| {
            (
                Budget::of_function("heki_effect::summary::imports::derived_from_hook", self.f),
                Closure::new(),
            )
        });
        closure
            .ask(
                budget,
                start,
                |v| Or(u64::from(self.inst_from_hook(v))),
                |v, out| self.hook_predecessors(v, out),
            )
            .open_means(Rc::new(Or(1)))
            .0
            != 0
    }

    /// Whether an instruction defining a dynamic import's `name` or `package` argument (or an
    /// operand feeding it) reads a package attribute shadowed by a binding or `__getattr__` hook.
    fn arg_inst_from_hook(&self, v: VarId) -> bool {
        let Some(inst) = self.defs.get(&v) else {
            return false;
        };
        if self.f.is_module_body
            && let Some(bound) = self.f.var_name(v)
            && self.star_may_shadow(&self.cx.module.module_name, bound)
        {
            return true;
        }
        match &inst.kind {
            InstKind::AttrLoad { obj, attr, .. } => matches!(
                self.val(*obj).map(Val::closed),
                Some(Val::Ref(pkg)) if self.attr_from_hook(pkg, attr, true)
            ),
            InstKind::Call {
                callee_var, args, ..
            } if self.callee_symbol(*callee_var) == Some("builtins.getattr") => matches!(
                (
                    args.first().and_then(|o| self.val(*o).map(Val::closed)),
                    args.get(1).and_then(|a| self.resolved_str(*a)),
                ),
                (Some(Val::Ref(pkg)), Some(attr)) if self.attr_from_hook(pkg, &attr, true)
            ),
            InstKind::Import {
                module: None,
                relative: false,
                ..
            } => self.dotted_import_from_hook(v),
            InstKind::Import { name, relative, .. } => {
                self.imported_attr_from_hook(inst.span, name, *relative)
            }
            InstKind::LoadGlobal { name, .. } | InstKind::LoadName { name, .. } => {
                self.attr_from_hook(&self.cx.module.module_name, name, false)
                    || self.star_may_shadow(&self.cx.module.module_name, name)
            }
            _ => false,
        }
    }

    /// SSA predecessors for a dynamic import's string argument expression: every operand of the
    /// defining instruction (copies, attributes, containers, iterators, calls, and string
    /// operations) or every incoming phi value.
    fn arg_hook_predecessors(&self, v: VarId, out: &mut Vec<VarId>) {
        match self.shape.def(v) {
            Def::Inst(b, idx) => out.extend(self.f.block(b).insts[idx as usize].kind.operands()),
            Def::Phi(b, idx) => {
                for &(_, arg) in &self.f.block(b).phis[idx as usize].incoming {
                    out.push(arg);
                }
            }
            Def::None | Def::Param => {}
        }
    }

    /// Whether a dynamic import's `name` or `package` argument depends on a hooked or shadowed
    /// package attribute.
    fn arg_from_hook(&self, start: VarId) -> bool {
        let (budget, closure) = self.hook_walks.arg.get_or_init(|| {
            (
                Budget::of_function("heki_effect::summary::imports::arg_from_hook", self.f),
                Closure::new(),
            )
        });
        closure
            .ask(
                budget,
                start,
                |v| Or(u64::from(self.arg_inst_from_hook(v))),
                |v, out| self.arg_hook_predecessors(v, out),
            )
            .open_means(Rc::new(Or(1)))
            .0
            != 0
    }

    fn imported_texts(
        &self,
        passed: &Passed<'_>,
        name: Slot<'_>,
        package: Option<Slot<'_>>,
        level: Option<Slot<'_>>,
    ) -> Option<(Vec<Named>, Spelling)> {
        let at = |slot| passed.var(slot);
        if let Some(level_slot) = level {
            match passed.bound(level_slot) {
                resolver::BoundArg::Unbound => {}
                resolver::BoundArg::Var(v) if self.shape.int_const(v) == Some(0) => {}
                resolver::BoundArg::Var(_) | resolver::BoundArg::Unpacked => return None,
            }
        }
        let names = self.package_texts(at(name)?)?;
        let relative = names.iter().any(|t| t.text().starts_with('.'));
        let (packages, anchored_here): (Vec<Option<Arc<str>>>, bool) = if relative {
            let package = package.and_then(at)?;
            let texts = self.package_texts(package)?;
            let anchored_here = self.own_name_of(package).is_some();
            (texts.into_iter().map(Text::whole).collect(), anchored_here)
        } else {
            (vec![None], false)
        };
        let mut out = Vec::new();
        for name in &names {
            let head = matches!(name, Text::Head(_));
            let spelled_relative = anchored_here && name.text().starts_with('.');
            for package in &packages {
                let module = absolute_module_name(name.text(), package.as_deref(), head)?;
                let named = if head {
                    Named::Under(module)
                } else {
                    Named::Module(module)
                };
                out.push((named, spelled_relative));
            }
        }
        // Group by resolved module name while preserving whether both absolute and relative
        // spellings exist for the same module so `relative-imports` does not claim exactness when
        // a relative alternative exists.
        out.sort();
        let mut named: Vec<Named> = Vec::new();
        let mut spellings: Vec<(bool, bool)> = Vec::new();
        for (item, is_rel) in out {
            if named.last() == Some(&item) {
                let last = spellings.last_mut().expect("aligned with named");
                last.0 |= !is_rel;
                last.1 |= is_rel;
            } else {
                named.push(item);
                spellings.push((!is_rel, is_rel));
            }
        }
        Some((named, Spelling::of_spellings(spellings)))
    }

    /// Every text the `package` argument of an import, a name it imports, or a key of
    /// `sys.modules`, may hold: the texts the code fixes, the module's own name
    /// ([`Self::own_name_of`]), or the own name followed by text ([`Self::own_name_joined`]).
    fn package_texts(&self, package: VarId) -> Option<Vec<Text>> {
        if let Some(named) = self.own_name_of(package) {
            return Some(vec![Text::Whole(Arc::from(named))]);
        }
        if let Some(text) = self.own_name_joined(package) {
            return Some(vec![text]);
        }
        self.statement_texts(package, &mut Walk::exact())
    }

    /// The text of `__name__ + ".old"` and of `f"{__name__}.old"`: the own name and the literal
    /// text after it, or only how it starts when more follows or the text is not constant.
    fn own_name_joined(&self, value: VarId) -> Option<Text> {
        let def = self.defs.get(&self.shape.copy_root(value))?;
        let (own, tail) = match &def.kind {
            InstKind::BinOp {
                op: BinOpKind::Add,
                lhs,
                rhs,
                in_place: false,
                ..
            } => (self.own_name_of(*lhs)?, self.resolved_str(*rhs)),
            InstKind::BuildString { dst, parts }
                if self.f.str_head(*dst) == Some("") && !parts.is_empty() =>
            {
                let tail = (parts.len() == 1).then(|| self.f.str_tail(*dst).to_owned());
                // A field without a specification or conversion is its value as it is.
                let field = match &self.defs.get(&self.shape.copy_root(parts[0]))?.kind {
                    InstKind::Format {
                        value, spec: None, ..
                    } => *value,
                    _ => return None,
                };
                (self.own_name_of(field)?, tail)
            }
            _ => return None,
        };
        Some(match tail {
            Some(tail) => Text::Whole(Arc::from(format!("{own}{tail}"))),
            None => Text::Head(Arc::from(own)),
        })
    }

    /// The package `value` names when it reads the module's own `__name__` or `__package__`
    /// ([`crate::resolver::TypeCtx::own_name`]).
    fn own_name_of(&self, value: VarId) -> Option<&str> {
        let def = self.defs.get(&self.shape.copy_root(value)).copied();
        self.cx.own_name(def)
    }
}
