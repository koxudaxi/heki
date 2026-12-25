//! What a library call runs of the values it is handed (`[[invokes]]`).

use crate::{EffectiveEcosystemKb, StubLayers};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// What a library call runs of the values it is handed (`[[invokes]]`): an entry lists each
/// argument the call runs code of; an argument it does not list runs nothing there. The code a
/// value runs is its class's: the special methods named (looked up on the metaclass for a class
/// object), its items' special methods, or the value itself when the call calls it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Invokes {
    pub symbol: String,
    /// The call returns an iterator that runs what `values` names again while it is iterated
    /// (`enumerate`, `map`), or an iterator or a coroutine that alone calls it (`os.walk`).
    pub lazy: bool,
    /// The entry names callables the call does call, now or later, and says nothing of the rest
    /// it runs, so no exact claim reads it.
    pub partial: bool,
    pub values: Vec<InvokedValue>,
}

/// One argument of an [`Invokes`] entry and what the call runs of it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct InvokedValue {
    /// The argument at this position (the receiver not counted), or at any position from it on
    /// with `rest`.
    pub arg: Option<u8>,
    pub rest: bool,
    /// The argument passed by this keyword (`"*"`: by any keyword).
    pub param: Option<String>,
    /// The receiver of a method.
    pub receiver: bool,
    /// The special methods the call runs on the value's class; `"*"`: any attribute of it (a
    /// read by a name the call is handed).
    pub methods: Vec<String>,
    /// The special methods the call runs on the class of each item the value holds.
    pub item_methods: Vec<String>,
    /// The call calls the value itself.
    pub calls: bool,
    /// The call awaits what the value returns.
    pub awaits: bool,
    /// The call hands the value the arguments after it (`loop.add_reader(fd, f, x)` calls
    /// `f(x)`).
    pub hands_on: bool,
    /// The call hands the value objects it made (`json.loads(s, object_hook=f)`), or some heki
    /// does not follow (`start_new_thread(f, (x,))`): nothing is said of a change of those.
    pub own: bool,
    /// The argument is text as a rule (`re.sub(p, "b", s)`): a value heki knows nothing of is
    /// taken for text.
    pub text: bool,
    /// Another thread calls the value (`ThreadPoolExecutor(initializer=f)`).
    pub on_thread: bool,
    /// The call does not call the value when it passes another callable by this keyword too
    /// (`json.loads(s, object_hook=f, object_pairs_hook=g)` calls `g` alone).
    pub unless: Option<String>,
    /// The call runs this only when it passes the argument at this position too
    /// (`iter(f, sentinel)` calls `f`, `iter(xs)` calls nothing).
    pub beside: Option<u8>,
    /// The call returns what it reads of the value (`itemgetter(k)(obj)` returns `obj[k]`), or a
    /// tuple of what it reads: what is below a value shared with other callers stays shared.
    pub returns_read: bool,
}

impl InvokedValue {
    /// Whether this entry holds for a call passing `positional` arguments by position
    /// ([`Self::beside`]).
    pub fn holds_for(&self, positional: usize) -> bool {
        self.beside.is_none_or(|at| usize::from(at) < positional)
    }

    /// Whether this entry names the argument at `position` (`None`: passed by keyword
    /// `keyword`).
    pub fn names(&self, position: Option<u8>, keyword: Option<&str>) -> bool {
        match (position, keyword) {
            (Some(i), _) => self.arg.is_some_and(|a| a == i || (self.rest && i > a)),
            (None, Some(k)) => matches!(self.param.as_deref(), Some(p) if p == k || p == "*"),
            (None, None) => false,
        }
    }
}

impl Invokes {
    /// The partial rows and the complete ones, by symbol: a symbol may have one of each.
    pub(crate) fn by_symbol(
        rows: Vec<Self>,
    ) -> (BTreeMap<String, Invokes>, BTreeMap<String, Invokes>) {
        (rows.into_iter().map(|row| (row.symbol.clone(), row))).partition(|(_, row)| row.partial)
    }
}

impl EffectiveEcosystemKb {
    /// What the call of `symbol` runs of the values it is handed, when the catalog lists all of
    /// it ([`Invokes`]).
    pub fn invoked(&self, symbol: &str) -> Option<&Invokes> {
        self.invokes.get(symbol)
    }

    /// The entries that name something the call of `symbol` runs, complete or not
    /// ([`Invokes::partial`]). A name typeshed gives another spelling, and a method a class
    /// takes from a base, have the entries of the definition (`json.JSONDecoder` those of
    /// `json.decoder.JSONDecoder`, `asyncio.Task.add_done_callback` those of `asyncio.Future`).
    pub fn runs_of(&self, symbol: &str) -> Vec<&Invokes> {
        let rows = |symbol: &str| -> Vec<&Invokes> {
            let tables = [&self.invokes, &self.partly_invoked];
            tables.iter().filter_map(|t| t.get(symbol)).collect()
        };
        let stubs = self.stubs();
        let mut named = [rows(symbol), rows(stubs.canonical(symbol))].into_iter();
        if let Some(found) = named.find(|rows| !rows.is_empty()) {
            return found;
        }
        let Some((class, method)) = symbol.rsplit_once('.') else {
            return Vec::new();
        };
        let bases = stubs.class_mro(class).unwrap_or_default();
        ([class].into_iter().chain(bases))
            .map(|class| rows(&format!("{}.{method}", stubs.canonical(class))))
            .find(|rows| !rows.is_empty())
            .unwrap_or_default()
    }
}
