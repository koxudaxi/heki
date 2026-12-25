//! The methods of the project's classes and of their families, as the rules over class families
//! read them.

use crate::{CheckContext, ModuleUnit};
use heki_effect::{Asker, FuncKey, ProjectDecls, ProjectIndex};
use heki_ir::IrFunction;
use heki_ir::walk::ReadLog;
use heki_semantic::mangling;
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// A method of a project class. Its summaries and `MUT101` facts are in the index; a method of
/// a checked file also carries its IR, one per definition (only checked methods are reported).
pub(super) struct Method<'a> {
    pub(super) key: FuncKey,
    /// [`Self::name`].
    name: String,
    /// The file defining it.
    pub(super) path: &'a Path,
    pub(super) checked: Option<Checked<'a>>,
}

/// A method of a checked file: its unit and IR.
#[derive(Clone, Copy)]
pub(super) struct Checked<'a> {
    pub(super) unit: &'a ModuleUnit<'a>,
    pub(super) f: &'a IrFunction,
}

impl<'a> Method<'a> {
    fn new(key: FuncKey, path: &'a Path, checked: Option<Checked<'a>>) -> Self {
        let name = mangling::member_name(&key.qualname).into_owned();
        Self {
            key,
            name,
            path,
            checked,
        }
    }

    /// The name its class holds the method under: the last component of its qualname,
    /// mangled for a private name (`_Parser__run` of `Parser.__run`), which no method of
    /// another class overrides.
    pub(super) fn name(&self) -> &str {
        &self.name
    }

    /// The fqn of the class defining the method.
    pub(super) fn class(&self) -> String {
        let owner = self.key.qualname.rsplit_once('.').map_or("", |(c, _)| c);
        format!("{}.{owner}", self.key.module)
    }
}

/// Methods by the fqn of the class defining them (nested classes stay separate).
type ByClass<'a> = BTreeMap<String, Vec<Method<'a>>>;

/// The methods of every indexed file, from the summaries: the checks of one state of the index
/// share them ([`crate::SharedTables`]).
pub(crate) struct IndexedMethods<'a> {
    by_class: ByClass<'a>,
    /// By class, the classes with methods whose families it is in ([`ClassMethods::family`]).
    in_family_of: FxHashMap<String, Vec<String>>,
}

impl<'a> IndexedMethods<'a> {
    /// The rules reading them.
    pub(crate) const RULES: [&'static str; 5] = ["MUT101", "MUT107", "MUT111", "MUT112", "MUT113"];

    /// A recording takes none of what this reads of the declarations: a check reads the
    /// hierarchy of each family it looks at itself, and the one of each class it checks, which
    /// changes when the class enters or leaves another family.
    pub(crate) fn of(index: &'a ProjectIndex, decls: &ProjectDecls) -> Self {
        let mut methods: Vec<(&FuncKey, &Path, &str)> = Vec::new();
        for (path, file) in &index.files {
            methods.extend(file.local_functions.iter().filter_map(|(key, s)| {
                let owner = s.owner_class_qualname.as_deref()?;
                (index.file_of(key) == Some(path.as_path())).then_some((key, path.as_path(), owner))
            }));
        }
        methods.sort();
        let mut by_class = ByClass::new();
        for (key, path, owner) in methods {
            by_class
                .entry(format!("{}.{owner}", key.module))
                .or_default()
                .push(Method::new(key.clone(), path, None));
        }
        let (in_family_of, _) = decls.isolated(|| {
            let mut out: FxHashMap<String, Vec<String>> = FxHashMap::default();
            for class in by_class.keys() {
                let (subclasses, ancestors) = relatives(decls, class);
                for relative in subclasses.into_iter().chain(ancestors) {
                    out.entry(relative).or_default().push(class.clone());
                }
            }
            out
        });
        Self {
            by_class,
            in_family_of,
        }
    }
}

/// The project subclasses of `class`, and its project ancestors, nearest first.
fn relatives(decls: &ProjectDecls, class: &str) -> (Vec<String>, Vec<String>) {
    (
        decls.subclasses_of(class, Asker::Tests),
        decls.ancestors_of(class),
    )
}

/// The methods of the project's classes: from the IR of the checked files, and from the
/// summaries of the other indexed files.
pub(super) struct ClassMethods<'a> {
    checked: ByClass<'a>,
    /// The checked files, whose summaries hold their methods too.
    paths: FxHashSet<&'a Path>,
    /// `None` when every indexed file is checked.
    indexed: Option<Indexed<'a>>,
}

/// The methods the checks of a state share, or those one check made for itself.
enum Indexed<'a> {
    Shared(&'a IndexedMethods<'a>),
    Own(IndexedMethods<'a>),
}

impl<'a> Indexed<'a> {
    fn get(&self) -> &IndexedMethods<'a> {
        match self {
            Self::Shared(methods) => methods,
            Self::Own(methods) => methods,
        }
    }
}

impl<'a> ClassMethods<'a> {
    pub(super) fn new(cx: &CheckContext<'a>) -> Self {
        let mut checked = ByClass::new();
        for unit in cx.units {
            for f in &unit.input.ir.functions {
                if f.is_class_body || f.is_module_body {
                    continue;
                }
                let Some(owner) = &f.owner_class_qualname else {
                    continue;
                };
                checked
                    .entry(format!("{}.{owner}", unit.input.module_name))
                    .or_default()
                    .push(Method::new(
                        CheckContext::key(unit, f),
                        &unit.input.path,
                        Some(Checked { unit, f }),
                    ));
            }
        }
        let paths: FxHashSet<&Path> = cx.units.iter().map(|u| u.input.path.as_path()).collect();
        let others = !(cx.index.files.keys()).all(|path| paths.contains(path.as_path()));
        let shared = cx.tables.and_then(|tables| tables.methods.as_ref());
        Self {
            checked,
            paths,
            indexed: others.then(|| match shared {
                Some(shared) => Indexed::Shared(shared),
                None => Indexed::Own(IndexedMethods::of(cx.index, cx.decls)),
            }),
        }
    }

    /// The methods of every indexed file, with none of them checked.
    pub(super) fn of_index(index: &'a ProjectIndex, decls: &ProjectDecls) -> Self {
        Self {
            checked: ByClass::new(),
            paths: FxHashSet::default(),
            indexed: Some(Indexed::Own(IndexedMethods::of(index, decls))),
        }
    }

    /// Every class with methods, in order.
    pub(super) fn all(&self) -> BTreeSet<&str> {
        let indexed = (self.indexed.iter()).flat_map(|indexed| indexed.get().by_class.keys());
        (self.checked.keys().chain(indexed))
            .map(String::as_str)
            .collect()
    }

    /// The classes with methods whose families may have a checked one, in order.
    pub(super) fn near_checked(&self) -> BTreeSet<&str> {
        let mut out: BTreeSet<&str> = self.checked.keys().map(String::as_str).collect();
        if let Some(indexed) = &self.indexed {
            let families = |class| indexed.get().in_family_of.get(class).into_iter().flatten();
            out.extend((self.checked.keys()).flat_map(families).map(String::as_str));
        }
        out
    }

    /// The methods `class` defines.
    pub(super) fn of(&self, class: &str) -> impl Iterator<Item = &Method<'a>> + Clone {
        let indexed = (self.indexed.as_ref()).and_then(|indexed| indexed.get().by_class.get(class));
        let others = (indexed.into_iter().flatten()).filter(|m| !self.paths.contains(m.path));
        self.checked.get(class).into_iter().flatten().chain(others)
    }

    /// The family of `class`: its own methods, those of every project subclass, and the methods
    /// it inherits from its project ancestors that no class before them in the MRO overrides
    /// (they run on its instances too). A family spans modules: what a checked method is
    /// reported for does not depend on which other files are checked with it (the language
    /// server checks one).
    pub(super) fn family(&self, decls: &ProjectDecls, class: &str) -> Vec<&Method<'a>> {
        let (subclasses, ancestors) = relatives(decls, class);
        let mut family: Vec<&Method<'a>> = self.of(class).collect();
        let mut defined: FxHashSet<&str> = self.of(class).map(Method::name).collect();
        for sub in subclasses {
            family.extend(self.of(&sub));
        }
        for ancestor in ancestors {
            let inherited = self.of(&ancestor);
            family.extend(inherited.clone().filter(|m| !defined.contains(m.name())));
            defined.extend(inherited.map(Method::name));
        }
        family
    }
}
