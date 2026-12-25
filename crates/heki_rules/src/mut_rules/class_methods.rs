//! The methods of the project's classes and of their families, as the rules over class families
//! read them.

use super::{StaleWrite, private_methods_called_from_init, private_methods_named_in_initializers};
use crate::{CheckContext, ModuleUnit};
use heki_effect::{Asker, DeclKeys, FuncKey, MethodsByClass, ProjectDecls, ProjectIndex};
use heki_ir::IrFunction;
use heki_ir::walk::{Budget, Metered, SharedMemo};
use heki_semantic::mangling;
use rustc_hash::FxHashSet;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;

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

/// Checked methods by the fqn of the class defining them (nested classes stay separate).
type ByClass<'a> = BTreeMap<String, Vec<Method<'a>>>;

heki_ir::tally! {
    /// The tally of [`ClassMethods::checked`].
    CheckedClasses = "class_methods::ClassMethods::checked";
}

/// The methods of every indexed file, from the summaries: the checks of one state of the index
/// share them ([`crate::SharedTables`]).
pub(crate) struct IndexedMethods<'a> {
    by_class: MethodsByClass<Method<'a>>,
    families: Families,
}

/// What the whole family of a class decides for each of its members, whichever files are checked:
/// found once for the checks that share it, so that a check of one member's file walks no other
/// member.
#[derive(Default)]
struct Families {
    /// The classes with methods whose families a class is in ([`ClassMethods::family`]).
    near: SharedMemo<String, Arc<[String]>, DeclKeys>,
    kin: SharedMemo<String, Arc<Kin>, DeclKeys>,
    stale: SharedMemo<String, Arc<[StaleWrite]>, DeclKeys>,
}

/// The classes of the family of a class, and what its initializers run.
pub(super) struct Kin {
    /// The project subclasses of the class, sorted, and its project ancestors, nearest first.
    subclasses: Vec<String>,
    ancestors: Vec<String>,
    /// The private methods the family's `__init__`s call on `self`.
    pub(super) init_called: FxHashSet<FuncKey>,
    /// The private methods the family's initialization methods call by name on any receiver.
    pub(super) init_named: FxHashSet<FuncKey>,
}

impl<'a> IndexedMethods<'a> {
    /// The rules reading them.
    pub(crate) const RULES: [&'static str; 5] = ["MUT101", "MUT107", "MUT111", "MUT112", "MUT113"];

    pub(crate) fn of(index: &'a ProjectIndex) -> Self {
        Self {
            by_class: index.methods_by_class(|key, path| Method::new(key.clone(), path, None)),
            families: Families::default(),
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
    checked: Metered<ByClass<'a>, CheckedClasses>,
    /// The checked files, whose summaries hold their methods too.
    paths: FxHashSet<&'a Path>,
    /// `None` when every indexed file is checked.
    indexed: Option<Indexed<'a>>,
    /// What a check of every file finds of the families for itself.
    own_families: Families,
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
        let others = !cx.index.is_all_of(&paths);
        let shared = cx.tables.and_then(|tables| tables.methods.as_ref());
        Self {
            checked: Metered::new(checked),
            paths,
            indexed: others.then(|| match shared {
                Some(shared) => Indexed::Shared(shared),
                None => Indexed::Own(IndexedMethods::of(cx.index)),
            }),
            own_families: Families::default(),
        }
    }

    /// The classes with methods whose families may have a checked one, in order.
    pub(super) fn near_checked(&self, decls: &ProjectDecls) -> BTreeSet<String> {
        let mut out: BTreeSet<String> = self.checked.keys().cloned().collect();
        if let Some(indexed) = &self.indexed {
            let near = |class: &String| {
                (indexed.get().families.near).ask(decls, class.clone(), || {
                    let below = decls.subclasses_of(class, Asker::Tests);
                    let mut near = [below, decls.classes_above(class)].concat();
                    near.retain(|relative| self.of(relative).next().is_some());
                    near.into()
                })
            };
            out.extend((self.checked.keys()).flat_map(|class| near(class).to_vec()));
        }
        out
    }

    /// The methods `class` defines.
    pub(super) fn of(&self, class: &str) -> impl Iterator<Item = &Method<'a>> + Clone {
        let indexed = (self.indexed.as_ref()).map_or(&[][..], |all| all.get().by_class.of(class));
        let others = (indexed.iter()).filter(|m| !self.paths.contains(m.path));
        self.checked.get(class).into_iter().flatten().chain(others)
    }

    /// The classes with checked methods, in order.
    pub(super) fn checked(&self) -> impl Iterator<Item = &str> {
        self.checked.keys().map(String::as_str)
    }

    /// The family of `class`: its own methods, those of every project subclass, and the methods
    /// it inherits from its project ancestors that no class before them in the MRO overrides
    /// (they run on its instances too). A family spans modules: what a checked method is
    /// reported for does not depend on which other files are checked with it (the language
    /// server checks one).
    pub(super) fn family(&self, decls: &ProjectDecls, class: &str) -> Vec<&Method<'a>> {
        let (subclasses, ancestors) = relatives(decls, class);
        self.members(class, subclasses.iter().map(String::as_str), &ancestors)
    }

    /// The checked members of the family of `class`, whose classes `kin` holds, in the order of
    /// [`Self::family`]: the fewer of the subclasses and the checked classes are looked up among
    /// the others.
    pub(super) fn checked_family(&self, class: &str, kin: &Kin) -> Vec<&Method<'a>> {
        let below = &kin.subclasses;
        let subclasses: Vec<&str> = if below.len() < self.checked.len() {
            (below.iter().map(String::as_str))
                .filter(|c| self.checked.get(*c).is_some())
                .collect()
        } else {
            self.checked()
                .filter(|c| below.binary_search_by(|s| s.as_str().cmp(c)).is_ok())
                .collect()
        };
        let mut members = self.members(class, subclasses.into_iter(), &kin.ancestors);
        members.retain(|m| m.checked.is_some());
        members
    }

    fn members<'c>(
        &self,
        class: &str,
        subclasses: impl Iterator<Item = &'c str>,
        ancestors: &[String],
    ) -> Vec<&Method<'a>> {
        let mut family: Vec<&Method<'a>> = self.of(class).collect();
        let mut defined: FxHashSet<&str> = self.of(class).map(Method::name).collect();
        for sub in subclasses {
            family.extend(self.of(sub));
        }
        for ancestor in ancestors {
            let inherited = self.of(ancestor);
            family.extend(inherited.clone().filter(|m| !defined.contains(m.name())));
            defined.extend(inherited.map(Method::name));
        }
        Budget::unmetered("class_families").take(family.len());
        family
    }

    fn families(&self) -> &Families {
        (self.indexed.as_ref()).map_or(&self.own_families, |indexed| &indexed.get().families)
    }

    /// What the family of `class` decides for each of its members.
    pub(super) fn kin(&self, index: &ProjectIndex, decls: &ProjectDecls, class: &str) -> Arc<Kin> {
        (self.families().kin).ask(decls, class.to_owned(), || {
            let (subclasses, ancestors) = relatives(decls, class);
            let family = self.members(class, subclasses.iter().map(String::as_str), &ancestors);
            Arc::new(Kin {
                init_called: private_methods_called_from_init(index, &family),
                init_named: private_methods_named_in_initializers(index, &family),
                subclasses,
                ancestors,
            })
        })
    }

    /// The writes that leave a cached property of `class` stale, from every member of its family
    /// (`find`).
    pub(super) fn stale(
        &self,
        decls: &ProjectDecls,
        class: &str,
        find: impl FnOnce() -> Vec<StaleWrite>,
    ) -> Arc<[StaleWrite]> {
        (self.families().stale).ask(decls, class.to_owned(), || find().into())
    }
}
