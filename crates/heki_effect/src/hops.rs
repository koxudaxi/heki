//! The hops of the call chains kept in facts: one value in memory for all the chains through a
//! call, and one in an entry of the cache.

use crate::FuncKey;
use heki_ast::Span;
use serde::de::{self, Deserialize, Deserializer, MapAccess, Visitor};
use serde::{Serialize, Serializer};
use std::cell::RefCell;
use std::ops::Deref;
use std::path::PathBuf;
use std::sync::Arc;

/// One hop in an interprocedural call chain (for Boundary-Only & LSP RelatedLocation).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, serde::Deserialize)]
pub struct CallHop {
    pub caller: FuncKey,
    /// `FuncKey::fqn()` of a project function, or a Layer 2 symbol.
    pub callee: String,
    pub span: Span,
    pub path: PathBuf,
}

impl CallHop {
    /// Whether this hop, following `prev` in a chain, stands for a call `prev`'s caller makes:
    /// the hop a function that iterates a generator it is handed adds to the generator's
    /// chains (`callgraph::lead_hops` with `via`) sits at the span of the call handing it the
    /// generator, in the function making that call. The generator's body runs inside the
    /// function iterating it, but it was created, and its arguments bound, by that call.
    pub fn relocated_after(&self, prev: &CallHop) -> bool {
        self.span == prev.span && self.path == prev.path && prev.callee == self.caller.fqn()
    }
}

/// A hop held by every chain through its call. It compares, orders, and hashes by value.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SharedHop(Arc<CallHop>);

/// A call chain kept in a summary. Propagation copies a callee's chains into its callers, so
/// the hops are shared: a chain through a call points to the hop that call made, and extending
/// a chain copies pointers.
pub type SharedChain = Vec<SharedHop>;

impl From<CallHop> for SharedHop {
    fn from(hop: CallHop) -> Self {
        Self(Arc::new(hop))
    }
}

impl Deref for SharedHop {
    type Target = CallHop;

    fn deref(&self) -> &CallHop {
        &self.0
    }
}

impl SharedHop {
    /// The newtype a hop is written as. A format that knows the name can write a hop it holds
    /// already as its number ([`reading_hops`]); any other writes the hop itself.
    pub const NAME: &'static str = "SharedHop";

    /// The hop to change for this chain alone: copied first when other chains hold it.
    pub(crate) fn make_mut(&mut self) -> &mut CallHop {
        Arc::make_mut(&mut self.0)
    }
}

impl Serialize for SharedHop {
    /// The value handed on is the shared one, so its address tells the format whether it met the
    /// hop before.
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_newtype_struct(Self::NAME, &*self.0)
    }
}

thread_local! {
    /// The hops read so far of the value this thread reads in [`reading_hops`].
    static READ: RefCell<Option<Vec<SharedHop>>> = const { RefCell::new(None) };
}

/// What `read` gives, reading one value whose writer numbered its hops from 0 as it first met
/// them: each is in full there and a number after that, and the chains share it again. The table
/// is the thread's, as a derived `Deserialize` is handed none; a read inside another has its own.
pub fn reading_hops<T>(read: impl FnOnce() -> T) -> T {
    struct Outer(Option<Vec<SharedHop>>);
    impl Drop for Outer {
        fn drop(&mut self) {
            READ.set(self.0.take());
        }
    }
    let _outer = Outer(READ.replace(Some(Vec::new())));
    read()
}

impl<'de> Deserialize<'de> for SharedHop {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct HopOrNumber;
        impl<'de> Visitor<'de> for HopOrNumber {
            type Value = SharedHop;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a hop or the number of one read before")
            }

            fn visit_u64<E: de::Error>(self, number: u64) -> Result<SharedHop, E> {
                let at = usize::try_from(number).unwrap_or(usize::MAX);
                READ.with_borrow(|read| read.as_ref()?.get(at).cloned())
                    .ok_or_else(|| E::invalid_value(de::Unexpected::Unsigned(number), &self))
            }

            fn visit_map<A: MapAccess<'de>>(self, fields: A) -> Result<SharedHop, A::Error> {
                let fields = de::value::MapAccessDeserializer::new(fields);
                let hop = SharedHop::from(CallHop::deserialize(fields)?);
                READ.with_borrow_mut(|read| read.iter_mut().for_each(|r| r.push(hop.clone())));
                Ok(hop)
            }
        }
        deserializer.deserialize_any(HopOrNumber)
    }
}

/// The hops of a kept chain, owned (what a report shows).
pub fn owned_chain(chain: &[SharedHop]) -> Vec<CallHop> {
    chain.iter().map(|hop| CallHop::clone(hop)).collect()
}

/// Zero the position of every hop of a kept chain (a hop shared with other chains is copied).
pub(crate) fn zero_hop_spans(chain: &mut [SharedHop]) {
    for hop in chain {
        hop.make_mut().span = Span { start: 0, end: 0 };
    }
}
