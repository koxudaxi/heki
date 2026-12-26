//! The modules of a project by name, and what stands below each package.

use super::{ModuleDecls, ProjectDecls, tables};
use heki_ir::walk::{Metered, Tallied};
use rustc_hash::FxHashMap;
use std::sync::Arc;

/// The project modules by name, read as the map they are kept in but for [`Self::get`].
#[derive(Debug, Default, Clone)]
pub(super) struct ModuleTable {
    by_name: Metered<FxHashMap<String, Arc<ModuleDecls>>, tables::Modules>,
    /// A bit for each name in the table ([`Self::bit`]); empty without one. A bit a removed
    /// module set stays.
    names: Vec<u64>,
    /// How many modules are below each package and directory holding one, by its dotted name.
    below: FxHashMap<String, usize>,
}

impl ModuleTable {
    /// The words of [`Self::names`]: 4 KiB, where a few thousand modules leave most bits unset.
    const WORDS: usize = 512;

    /// The module `name`. Resolving a dotted name asks for each prefix of it
    /// ([`module_prefix`]), and most are no module: their bit says so without hashing the name.
    #[inline]
    pub(super) fn get(&self, name: &str) -> Option<&Arc<ModuleDecls>> {
        let (word, bit) = Self::bit(name);
        if self.names.get(word).copied().unwrap_or(0) & bit == 0 {
            // A read of the table like any other, for the shapes that compare its reads.
            tables::Modules::count(1);
            return None;
        }
        self.by_name.get(name)
    }

    pub(super) fn insert(&mut self, module: Arc<ModuleDecls>) {
        let (word, bit) = Self::bit(&module.module_name);
        self.names.resize(Self::WORDS, 0);
        self.names[word] |= bit;
        let name = module.module_name.clone();
        if self.by_name.insert(name.clone(), module).is_none() {
            for package in packages_above(&name) {
                *self.below.entry(package.to_owned()).or_default() += 1;
            }
        }
    }

    pub(super) fn remove(&mut self, name: &str) -> Option<Arc<ModuleDecls>> {
        let gone = self.by_name.remove(name)?;
        for package in packages_above(name) {
            let modules = self.below.get_mut(package).expect("counted when inserted");
            *modules -= 1;
            if *modules == 0 {
                self.below.remove(package);
            }
        }
        Some(gone)
    }

    /// Whether some module is below `name`.
    pub(super) fn any_below(&self, name: &str) -> bool {
        self.below.contains_key(name)
    }

    /// The word and the bit of `name`, from its length and its last four bytes.
    fn bit(name: &str) -> (usize, u64) {
        let tail = name.as_bytes().last_chunk().copied().unwrap_or_default();
        let mixed = u64::from(u32::from_le_bytes(tail) ^ (name.len() as u32).rotate_right(8))
            .wrapping_mul(0x9e37_79b9_7f4a_7c15);
        ((mixed >> 55) as usize, 1 << ((mixed >> 49) & 63))
    }
}

impl std::ops::Deref for ModuleTable {
    type Target = Metered<FxHashMap<String, Arc<ModuleDecls>>, tables::Modules>;

    fn deref(&self) -> &Self::Target {
        &self.by_name
    }
}

impl FromIterator<Arc<ModuleDecls>> for ModuleTable {
    fn from_iter<I: IntoIterator<Item = Arc<ModuleDecls>>>(modules: I) -> Self {
        let mut out = Self::default();
        for m in modules {
            out.insert(m);
        }
        out
    }
}

impl ProjectDecls {
    /// Whether `name` is a module of the project, or a directory holding one below it.
    pub fn holds_name(&self, name: &str) -> bool {
        // The key this notes changes with both ([`Self::module_found`]).
        self.module(name).is_some() || self.modules.any_below(name)
    }

    /// The one name `class` is known by among the classes of the project and of libraries: for a
    /// library class with several public names, the one the catalog lists it by.
    pub(super) fn listed_class<'c>(&self, class: &'c str) -> &'c str {
        let listed = heki_kb::listed_class(class);
        if listed != class && self.in_project_module(class) {
            return class;
        }
        listed
    }

    /// Whether `a` and `b` name one member of a library class, by whichever of its names.
    pub(super) fn same_member(&self, a: &str, b: &str) -> bool {
        let member = |symbol| {
            let (class, name) = str::rsplit_once(symbol, '.')?;
            Some((self.listed_class(class), name))
        };
        a == b || member(a).is_some_and(|a| member(b) == Some(a))
    }
}

/// `a`, `a.b`, and `a.b.c` of `a.b.c`.
pub(crate) fn dotted_prefixes(name: &str) -> impl Iterator<Item = &str> {
    packages_above(name).chain(std::iter::once(name))
}

/// `a` and `a.b` of `a.b.c`.
fn packages_above(name: &str) -> impl Iterator<Item = &str> {
    name.match_indices('.').map(|(dot, _)| &name[..dot])
}

#[cfg(test)]
mod tests {
    use super::{Arc, ModuleDecls, ModuleTable};

    #[test]
    fn a_package_whose_last_module_is_removed_leaves_no_count() {
        let mut table = ModuleTable::default();
        for name in ["a.b.c", "a.d"] {
            let module_name = name.to_owned();
            table.insert(Arc::new(ModuleDecls {
                module_name,
                ..Default::default()
            }));
        }
        assert!(table.any_below("a.b"));
        table.remove("a.b.c");
        assert!(table.any_below("a") && !table.any_below("a.b"));
        table.remove("a.d");
        assert!(table.below.is_empty());
    }
}
