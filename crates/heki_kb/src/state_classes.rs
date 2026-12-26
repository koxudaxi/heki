//! The classes of the catalog that are a library class in a state the catalog knows
//! (`sqlite3.connect(file)`, `httpx.Client(local transport)`), and the names the library gives
//! them.

use crate::{EffectiveEcosystemKb, listed_class};
use std::borrow::Cow;

impl EffectiveEcosystemKb {
    /// The library class whose methods the catalog class `class` has
    /// (`sqlite3.connect(file).cursor()` -> `sqlite3.Cursor`): an instance of `class` is an
    /// instance of that class in a state the catalog knows (on a file, in memory).
    pub fn api_class(&self, class: &str) -> Option<&str> {
        self.api_classes.get(class).map(String::as_str)
    }

    /// The name the library gives `symbol`: a method of a class in a state the catalog knows is
    /// that of its [`Self::api_class`] (`sqlite3.connect(file).commit` is
    /// `sqlite3.Connection.commit`).
    pub fn library_name<'s>(&self, symbol: &'s str) -> Cow<'s, str> {
        let library = symbol
            .rsplit_once('.')
            .and_then(|(class, member)| Some(format!("{}.{member}", self.api_class(class)?)));
        library.map_or(Cow::Borrowed(symbol), Cow::Owned)
    }

    /// The catalog classes of the library class `library`: its instances in the states the
    /// catalog knows ([`Self::api_class`]).
    pub fn states_of<'k>(&'k self, library: &'k str) -> impl Iterator<Item = &'k str> + 'k {
        let library = listed_class(library);
        self.api_classes
            .iter()
            .filter(move |(_, l)| *l == library)
            .map(|(class, _)| class.as_str())
    }
}
