//! The layers of library declarations the receiver typing reads: the rows of the Python
//! environment ([`EnvironmentRows`]) answer for the namespaces it declares, and the embedded
//! tables ([`StubTable`]: a bundled library's, else the standard library's) for every other
//! name. Each row is answered with its origin ([`TypeOrigin`]).

use std::cell::Cell;

use heki_kb::{EffectiveEcosystemKb, EnvironmentRows, StubLayers, StubRows, StubTable, TypeOrigin};

#[derive(Debug, Clone, Copy)]
pub struct LibraryTypes<'k> {
    embedded: &'k StubTable,
    read: Option<&'k dyn EnvironmentRows>,
    pub(crate) catalog: &'k EffectiveEcosystemKb,
    /// Set when the environment answers a lookup ([`Self::recording`]).
    used: Option<&'k Cell<bool>>,
}

impl<'k> LibraryTypes<'k> {
    /// The environment's rows, when the project reads one, over the embedded tables.
    pub fn of(kb: &'k EffectiveEcosystemKb) -> LibraryTypes<'k> {
        LibraryTypes {
            embedded: kb.stubs(),
            read: kb.environment.as_deref(),
            catalog: kb,
            used: None,
        }
    }

    /// [`Self::of`] for the module with `source`, which may not take the environment
    /// ([`EnvironmentRows::takes`]).
    pub fn of_module(kb: &'k EffectiveEcosystemKb, source: &str) -> LibraryTypes<'k> {
        LibraryTypes {
            read: kb.environment.as_deref().filter(|rows| rows.takes(source)),
            ..LibraryTypes::of(kb)
        }
    }

    pub fn ecosystem(&self) -> &'k EffectiveEcosystemKb {
        self.catalog
    }

    /// These layers, setting `used` whenever the environment's rows answer a lookup: every
    /// answer that rests on them, whatever value carries it on, passes [`StubLayers::layer`].
    pub(crate) fn recording(self, used: &'k Cell<bool>) -> LibraryTypes<'k> {
        LibraryTypes {
            used: Some(used),
            ..self
        }
    }

    /// Whether these layers record the answers resting on the environment ([`Self::recording`]).
    pub(crate) fn records(&self) -> bool {
        self.used.is_some()
    }

    /// Whether the environment's rows answer for any name here.
    pub(crate) fn reads_environment(&self) -> bool {
        self.read.is_some()
    }

    /// Tells the recorder ([`Self::recording`]) that an answer rests on the environment's rows.
    pub(crate) fn note_environment_use(&self) {
        if let Some(used) = self.used {
            used.set(true);
        }
    }
}

/// Why the declarations of a top-level name are never read from an environment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stopped {
    /// A standard-library name: the embedded standard library answers for it.
    Stdlib,
    /// A namespace heki's catalog registers (`opaque_packages`), also through its stub package.
    Catalog,
}

/// Why the declarations of the top-level name `top` are never read from an environment, if
/// they are not.
pub fn stopped(kb: &EffectiveEcosystemKb, top: &str) -> Option<Stopped> {
    if heki_env::is_stdlib_module(top) {
        Some(Stopped::Stdlib)
    } else if kb.is_opaque_to_layer3(top) {
        Some(Stopped::Catalog)
    } else {
        None
    }
}

impl StubLayers for LibraryTypes<'_> {
    fn layer(&self, name: &str) -> (StubRows<'_>, TypeOrigin<'_>) {
        let top = name.split('.').next().unwrap_or(name);
        let read = (self.read)
            .filter(|_| stopped(self.catalog, top).is_none())
            .and_then(|read| read.rows(top));
        match read {
            Some(rows) => {
                self.note_environment_use();
                (rows.rows(), TypeOrigin::Configured)
            }
            None => self.embedded.layer(name),
        }
    }

    /// A catalog class has the members of the library class it is a state of
    /// ([`EffectiveEcosystemKb::api_class`]).
    fn instance_class<'a>(&'a self, class: &'a str) -> &'a str {
        self.catalog.api_class(class).unwrap_or(class)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use heki_kb::{EnvironmentReads, OwnedStubTable};

    /// Rows that every module but a script takes.
    #[derive(Debug)]
    struct Fixed(OwnedStubTable);

    impl EnvironmentRows for Fixed {
        fn rows(&self, top: &str) -> Option<&OwnedStubTable> {
            self.0.answers_for(top).then_some(&self.0)
        }

        fn takes(&self, source: &str) -> bool {
            !source.starts_with("# /// script")
        }

        fn reads(&self) -> EnvironmentReads {
            EnvironmentReads::default()
        }
    }

    #[test]
    fn read_rows_answer_before_the_embedded_ones() {
        let mut kb = EffectiveEcosystemKb::load_builtin(&[]).unwrap();
        let read = Fixed(OwnedStubTable::parse(concat!(
            "C\tcfg.Store\tbuiltins.dict[builtins.str, builtins.int]\n",
            "F\tcfg.Store.flush\tm\tbuiltins.int\n",
            "F\tdateutil.parser.parse\tf\tbuiltins.str\n",
            "F\tjson.dumps\tf\tbuiltins.int\n",
        )));
        assert!(read.reads().is_empty());
        kb.environment = Some(std::sync::Arc::new(read));
        let types = LibraryTypes::of(&kb);
        let flush = types.method("cfg.Store", "flush").unwrap();
        assert_eq!((flush.base, flush.origin), (None, TypeOrigin::Configured));
        let get = types.method("cfg.Store", "get").unwrap();
        assert_eq!(get.origin, TypeOrigin::Stdlib);
        assert!(get.base.unwrap().starts_with("builtins.dict["));
        // Rows read for a bundled namespace answer for all of it.
        assert!(types.function("dateutil.parser.isoparse").is_none());
        // A standard-library name is never answered by an environment.
        assert_eq!(types.layer("json.dumps").1, TypeOrigin::Stdlib);
        let script = LibraryTypes::of_module(&kb, "# /// script\n# ///\n");
        assert!(matches!(
            script.layer("dateutil.parser.isoparse").1,
            TypeOrigin::Bundled(source) if source.distribution == "python-dateutil"
        ));
        assert_eq!(script.layer("os.getcwd").1, TypeOrigin::Stdlib);
        let module = LibraryTypes::of_module(&kb, "import cfg\n");
        assert_eq!(module.layer("cfg.Store").1, TypeOrigin::Configured);
        // Only a lookup the environment answers is recorded, whichever lookup makes it.
        let used = Cell::new(false);
        let recorded = module.recording(&used);
        // The embedded standard library answers it (`builtins.str`), not the rows read.
        assert!(
            recorded
                .function("json.dumps")
                .is_some_and(|call| call.results().eq(["builtins.str"]))
        );
        assert!(!used.get());
        assert!(recorded.declares("cfg.Store", "flush"));
        assert!(used.get());
    }
}
