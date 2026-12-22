//! Which import statements load the one project file heki names for them, for the exact claims
//! about an import (`IMP201`). All of it is read off the statement, the paths of the project's
//! files, and what the package a `from` import names binds itself.

use super::{ImportForm, ImportGraph, ImportSite, ModuleRef, Named, Spelling, Target};
use crate::resolver::{ProjectDecls, dotted_prefixes};
use crate::{FileSummary, ModuleInput, is_stub};
use heki_ast::Span;
use heki_ir::walk::Answer;
use heki_semantic::{RootPackage, mangling::is_private};
use rustc_hash::{FxHashMap, FxHashSet};
use std::cell::{OnceCell, RefCell};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// Why heki does not establish that an import loads the project file it resolves to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unproved {
    /// A call imports the module by a name.
    ByName,
    /// The module is no file of the project.
    Outside,
    /// Python may find another file under the written name than the one heki takes.
    File,
    /// `from package import name`: the package may give the name another value than its
    /// submodule, or the submodule where heki reads a value of the package.
    Submodule,
}

/// What [`ImportGraph::unproved`] reads of the project's files, and keeps.
pub(super) struct Established<'i> {
    /// Every file, those whose module name another file has included.
    files: Vec<&'i Path>,
    /// The module names that several files have, a stub beside its module among them.
    shared: FxHashSet<&'i str>,
    /// Some file may make the imports of every module lazy.
    lazy_imports: bool,
    /// Where an import may find something of the project: the place of each file ([`place_of`])
    /// and each directory above one, up to the directory that holds them all.
    places: OnceCell<FxHashSet<PathBuf>>,
    /// The answers so far, by module and place: an import is a step of many chains.
    answers: RefCell<FxHashMap<(u32, Span), Option<Unproved>>>,
}

impl<'i> Established<'i> {
    pub(super) fn of(files: &[&'i FileSummary]) -> Self {
        let mut names = FxHashSet::default();
        let shared = (files.iter().map(|f| f.module_name.as_str()))
            .filter(|name| !names.insert(*name))
            .collect();
        Self {
            files: files.iter().map(|f| f.path.as_path()).collect(),
            shared,
            lazy_imports: (files.iter().filter_map(|f| f.imports()))
                .any(|imports| imports.switches_lazy_imports),
            places: OnceCell::new(),
            answers: RefCell::default(),
        }
    }

    fn holds(&self, place: &Path) -> bool {
        let places = self.places.get_or_init(|| {
            let directories = self.files.iter().filter_map(|file| file.parent());
            let top = directories.reduce(|top, directory| {
                (top.ancestors().find(|above| directory.starts_with(above))).unwrap_or(top)
            });
            let mut places = FxHashSet::default();
            for file in &self.files {
                let place = place_of(file);
                (place.ancestors().take_while(|above| Some(*above) != top))
                    .take_while(|above| places.insert(above.to_path_buf()))
                    .for_each(drop);
            }
            places
        });
        places.contains(place)
    }
}

/// Where an import finds the file at `path`: its path without the suffix, and for an `__init__`
/// file its directory.
fn place_of(path: &Path) -> PathBuf {
    let place = path.with_extension("");
    match place.parent() {
        Some(directory) if place.ends_with(RootPackage::FILE) => directory.to_path_buf(),
        _ => place,
    }
}

/// The submodule `from package import name` loads when `package` is a namespace package of the
/// project, a directory without `__init__.py` holding the project module `package.name`
/// (`from tests import helpers` beside `tests/helpers.py`): no code of the package binds `name`,
/// so the import loads the submodule.
pub(super) fn namespace_submodule(
    package: &str,
    name: &str,
    decls: &ProjectDecls,
) -> Option<String> {
    let submodule = format!("{package}.{name}");
    (decls.module(package).is_none() && decls.holds_module(&submodule)).then_some(submodule)
}

/// [`super::ModuleImports::guarded_names`] of `input`: a name that a package binds under a guard
/// only may be a directory or a file below it otherwise.
pub(super) fn guarded_names(input: &ModuleInput<'_>) -> BTreeSet<String> {
    if !input.is_package {
        return BTreeSet::new();
    }
    let declared = (input.semantic.scopes.iter()).flat_map(|scope| &scope.global_decls);
    let bound = (input.semantic.scopes[0].bindings.iter()).map(|binding| &binding.name);
    let top_level: FxHashSet<&String> = input.semantic.top_level.names().iter().collect();
    (bound
        .chain(declared)
        .filter(|name| !top_level.contains(name)))
    .cloned()
    .collect()
}

impl ImportGraph<'_> {
    /// What keeps heki from establishing that the import `site` of the project module `m` loads
    /// the project file of its `target`; `None` for a statement that loads it whenever it runs.
    pub fn unproved(
        &self,
        m: u32,
        import: (&ImportSite, &Target),
        decls: &ProjectDecls,
    ) -> Option<Unproved> {
        let place = (m, import.0.span);
        let known = self.established.answers.borrow().get(&place).copied();
        known.unwrap_or_else(|| {
            let answer = self.unproved_at(m, import, decls);
            (self.established.answers.borrow_mut()).insert(place, answer);
            answer
        })
    }

    fn unproved_at(
        &self,
        m: u32,
        (site, target): (&ImportSite, &Target),
        decls: &ProjectDecls,
    ) -> Option<Unproved> {
        if site.form.is_by_name() {
            return Some(Unproved::ByName);
        }
        let Some((module, written)) = self.module_written(site, target) else {
            let package = target.certain().and_then(ModuleRef::project);
            return Some(package.map_or(Unproved::Outside, |_| Unproved::Submodule));
        };
        decls.note_files();
        let changes_imports = self.established.lazy_imports
            || (self.facts(m)).is_none_or(|facts| facts.loads_dynamically);
        let one_file = (self.directory_of(module)).is_some_and(|directory| {
            !changes_imports
                && !writes_private_name(site, written)
                && (site.spelling != Spelling::Absolute
                    || self.is_found_first(m, module, &directory, decls))
        });
        if !one_file {
            return Some(Unproved::File);
        }
        let taken = match &site.form {
            ImportForm::From(name) if module == written => {
                let package = self.module_ids[module];
                let facts = self.imported[package as usize];
                !facts.is_some_and(|facts| facts.guarded_names.contains(name))
                    && !(self.established).holds(&place_of(self.path(package)).join(name))
            }
            ImportForm::From(name) if written.is_empty() => {
                decls.leaves_to_submodule(RootPackage::FILE, name)
            }
            ImportForm::From(name) => decls.leaves_to_submodule(written, name),
            _ => true,
        };
        (!taken).then_some(Unproved::Submodule)
    }

    /// Whether `from package import name` takes what the package's `__getattr__` returns and
    /// loads no submodule: the hook returns a value for the name with no code that could load
    /// it ([`ProjectDecls::plain_hook_serves`]), and is defined before the package's body can
    /// load a module that imports the name while the package still loads
    /// ([`ModuleImports::hook_comes_first`]). Otherwise the import loads the submodule when the
    /// hook is missing or raises for the name, or loads it itself.
    pub(super) fn hook_gives(&self, package: &str, name: &str, decls: &ProjectDecls) -> bool {
        decls.plain_hook_serves(package, name)
            && (self.module_ids.get(package)).is_some_and(|&id| {
                *self.hook_first[id as usize].get_or_init(|| {
                    (self.imported[id as usize]).is_some_and(|facts| {
                        facts.hook_comes_first(|site| Self::may_load_project(site, package, decls))
                    })
                })
            })
    }

    /// The project module that the statement `site` loads by its `target`, when heki takes it for
    /// one, and the module the statement names: the same, or the package of a `from` import.
    fn module_written<'s>(
        &'s self,
        site: &'s ImportSite,
        target: &Target,
    ) -> Option<(&'s str, &'s str)> {
        if let Target::Module(ModuleRef::Project(module)) = target
            && let Answer::Known(named) = &site.modules
            && let [Named::Module(written)] = &named[..]
        {
            return Some((&self.modules[*module as usize], written));
        }
        None
    }

    /// The directory below which the project module `name` is at the path its name spells
    /// (`src` for `pkg.mod` in `src/pkg/mod.py`), and so is each package above it that has a
    /// file. `None` when another file, a stub included, has one of these names, or Python runs
    /// none of them (a stub).
    fn directory_of(&self, name: &str) -> Option<PathBuf> {
        let place = place_of(self.path(self.module_ids[name]));
        let directory = place.ancestors().nth(name.split('.').count())?;
        let spelled = dotted_prefixes(name).all(|prefix| {
            (self.module_ids.get(prefix)).is_none_or(|&m| {
                let path = self.path(m);
                !is_stub(path)
                    && !self.established.shared.contains(prefix)
                    && place_of(path) == directory.join(prefix.replace('.', "/"))
            })
        });
        spelled.then(|| directory.to_path_buf())
    }

    /// Whether Python finds the full name `module` below `directory` before anywhere else: it is
    /// no name of the standard library or the program's own (`__main__`), no directory above the
    /// importer `m`, which a script and pytest search first, has something of its first name
    /// (`tests/utils.py` for `import utils` in `tests/test_a.py`), and the project root is no
    /// package, below which a full name may start at the directory above it.
    fn is_found_first(&self, m: u32, module: &str, directory: &Path, decls: &ProjectDecls) -> bool {
        let first = module.split('.').next().unwrap_or(module);
        let above = self.path(m).ancestors().skip(1);
        !heki_env::is_stdlib_module(first)
            && first != "__main__"
            && decls.module(RootPackage::FILE).is_none()
            && !(above.filter(|above| *above != directory))
                .any(|above| self.established.holds(&above.join(first)))
    }
}

/// Whether the statement `site`, naming the module `written`, writes a name that Python mangles
/// inside a class (`import __impl` in `class C` imports `_C__impl`). A dotted name is not mangled,
/// and of a relative import only the last name may be written alone (`from .__impl import run`).
fn writes_private_name(site: &ImportSite, written: &str) -> bool {
    let alone = match site.spelling {
        Spelling::Absolute => written,
        _ => written.rsplit('.').next().unwrap_or(written),
    };
    is_private(alone) || matches!(&site.form, ImportForm::From(name) if is_private(name))
}
