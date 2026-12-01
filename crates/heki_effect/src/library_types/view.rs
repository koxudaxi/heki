//! The layers of library declarations the receiver typing reads: rows read at run time
//! ([`OwnedStubTable`]) answer for the namespaces they hold, and the embedded tables
//! ([`StubTable`]: a bundled library's, else the standard library's) for every other name.
//! Each row is answered with its origin ([`TypeOrigin`]).

use heki_kb::{EffectiveEcosystemKb, OwnedStubTable, StubLayers, StubRows, StubTable, TypeOrigin};

#[derive(Debug, Clone, Copy)]
pub struct LibraryTypes<'k> {
    embedded: &'k StubTable,
    read: Option<&'k OwnedStubTable>,
    catalog: &'k EffectiveEcosystemKb,
}

impl<'k> LibraryTypes<'k> {
    /// The embedded tables alone.
    pub fn of(kb: &'k EffectiveEcosystemKb) -> LibraryTypes<'k> {
        LibraryTypes {
            embedded: kb.stubs(),
            read: None,
            catalog: kb,
        }
    }

    /// `read`'s rows over the embedded tables.
    pub fn with_read(kb: &'k EffectiveEcosystemKb, read: &'k OwnedStubTable) -> LibraryTypes<'k> {
        LibraryTypes {
            embedded: kb.stubs(),
            read: Some(read),
            catalog: kb,
        }
    }
}

impl StubLayers for LibraryTypes<'_> {
    fn layer(&self, name: &str) -> (StubRows<'_>, TypeOrigin<'_>) {
        match self.read {
            Some(read) if read.answers_for(name) => (read.rows(), TypeOrigin::Configured),
            _ => self.embedded.layer(name),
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

    #[test]
    fn read_rows_answer_before_the_embedded_ones() {
        let kb = EffectiveEcosystemKb::load_builtin(&[]).unwrap();
        let read = OwnedStubTable::parse(concat!(
            "C\tcfg.Store\tbuiltins.dict[builtins.str, builtins.int]\n",
            "F\tcfg.Store.flush\tm\tbuiltins.int\n",
            "F\tdateutil.parser.parse\tf\tbuiltins.str\n",
        ));
        let types = LibraryTypes::with_read(&kb, &read);
        let flush = types.method("cfg.Store", "flush").unwrap();
        assert_eq!((flush.base, flush.origin), (None, TypeOrigin::Configured));
        let get = types.method("cfg.Store", "get").unwrap();
        assert_eq!(get.origin, TypeOrigin::Stdlib);
        assert!(get.base.unwrap().starts_with("builtins.dict["));
        // Rows read for a bundled namespace answer for all of it.
        assert!(types.function("dateutil.parser.isoparse").is_none());
        let embedded = LibraryTypes::of(&kb);
        assert!(matches!(
            embedded.layer("dateutil.parser.isoparse").1,
            TypeOrigin::Bundled(source) if source.distribution == "python-dateutil"
        ));
        assert_eq!(embedded.layer("os.getcwd").1, TypeOrigin::Stdlib);
    }
}
