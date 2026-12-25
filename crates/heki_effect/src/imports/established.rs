//! Which import statements load the one project file heki names for them, for the exact claims
//! about an import (`IMP201`). All of it is read off the statement, the paths of the project's
//! files, and what the package a `from` import names binds itself.

use super::modules::place_of;
use super::{ImportForm, ImportGraph, ImportSite, ModuleRef, Named, Spelling, Target};
use crate::resolver::{ProjectDecls, dotted_prefixes};
use crate::{ModuleInput, is_stub};
use heki_ir::small::SmallSet;
use heki_ir::walk::Answer;
use heki_semantic::{RootPackage, mangling::is_private};
use rustc_hash::FxHashSet;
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

/// [`super::ModuleImports::guarded_names`] of `input`: a name that a package binds under a guard
/// only may be a directory or a file below it otherwise.
pub(super) fn guarded_names(input: &ModuleInput<'_>) -> SmallSet<String> {
    if !input.is_package {
        return SmallSet::new();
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
        let known = self.unproved.borrow().get(&place).copied();
        known.unwrap_or_else(|| {
            let answer = self.unproved_at(m, import, decls);
            self.unproved.borrow_mut().insert(place, answer);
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
            let package = target.certain().filter(|&m| self.analyzes(m));
            return Some(package.map_or(Unproved::Outside, |_| Unproved::Submodule));
        };
        let name = self.name(ModuleRef::Project(module));
        decls.note_files();
        let changes_imports = self.modules.may_switch_lazy_imports()
            || (self.facts(m)).is_none_or(|facts| facts.loads_dynamically);
        let one_file = (self.directory_of(module)).is_some_and(|directory| {
            !changes_imports
                && !writes_private_name(site, written)
                && (site.spelling != Spelling::Absolute
                    || self.is_found_first(m, name, &directory, decls))
        });
        if !one_file {
            return Some(Unproved::File);
        }
        let taken = match &site.form {
            ImportForm::From(taken) if name == written => {
                let facts = self.imported(module);
                !facts.is_some_and(|facts| facts.guarded_names.contains(taken))
                    && !self.is_left_out(&format!("{name}.{taken}"))
                    && !self.holds_place(&place_of(self.path(module)).join(taken))
            }
            ImportForm::From(taken) if written.is_empty() => {
                decls.leaves_to_submodule(RootPackage::FILE, taken)
            }
            ImportForm::From(taken) => decls.leaves_to_submodule(written, taken),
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
            && self.module(package).is_some_and(|m| {
                *(self.hook_first.borrow_mut().entry(m)).or_insert_with(|| {
                    self.imported(m).is_some_and(|facts| {
                        facts.hook_comes_first(|site| self.may_load_project(site, package, decls))
                    })
                })
            })
    }

    /// Whether the site may load a module of the project other than `package`, which the hook
    /// of `package` is bound before: it names one, or a module below one (`import
    /// pkg.sub.missing` runs `pkg.sub` before it finds the leaf missing), or a module that heki
    /// cannot name.
    fn may_load_project(&self, site: &ImportSite, package: &str, decls: &ProjectDecls) -> bool {
        let Answer::Known(named) = &site.modules else {
            return true;
        };
        let project = |module: &str| {
            (dotted_prefixes(module))
                .any(|m| m != package && (decls.module(m).is_some() || self.is_left_out(m)))
        };
        // `from pkg import *` in `pkg/__init__.py` imports the submodules `__all__` lists.
        let star = matches!(site.form, ImportForm::Star);
        named.iter().any(|n| matches!(n, Named::Under(_)))
            || (site.modules_named()).any(|name| star && name == package || project(&name))
    }

    /// The project module that the statement `site` loads by its `target`, when heki takes it for
    /// one, and the module the statement names: the same, or the package of a `from` import.
    fn module_written<'s>(&self, site: &'s ImportSite, target: &Target) -> Option<(u32, &'s str)> {
        if let Target::Module(ModuleRef::Project(module)) = target
            && self.analyzes(ModuleRef::Project(*module))
            && let Answer::Known(named) = &site.modules
            && let [Named::Module(written)] = &named[..]
        {
            return Some((*module, written));
        }
        None
    }

    /// The directory below which the project module `m` is at the path its name spells
    /// (`src` for `pkg.mod` in `src/pkg/mod.py`), and so is each package above it that has a
    /// file. `None` when another file, a stub or one the run leaves out included, has one of these
    /// names, or Python runs none of them (a stub).
    fn directory_of(&self, m: u32) -> Option<PathBuf> {
        let name = self.name(ModuleRef::Project(m));
        let place = place_of(self.path(m));
        let directory = place.ancestors().nth(name.split('.').count())?;
        let spelled = dotted_prefixes(name).all(|prefix| {
            !self.is_left_out(prefix)
                && self.module(prefix).is_none_or(|m| {
                    let path = self.path(m);
                    !is_stub(path)
                        && !self.modules.is_shared(prefix)
                        && place_of(path) == directory.join(prefix.replace('.', "/"))
                })
        });
        spelled.then(|| directory.to_path_buf())
    }

    /// [`ProjectModules::holds_place`](super::ProjectModules::holds_place).
    fn holds_place(&self, place: &Path) -> bool {
        self.modules.holds_place(self.index, place)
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
                .any(|above| self.holds_place(&above.join(first)))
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
