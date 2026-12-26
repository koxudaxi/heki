//! The hops of the call chains kept in facts: one value in memory for all the chains through a
//! call, and one in an entry of the cache, which holds each other shared value once too.

use crate::FuncKey;
use heki_ast::Span;
use rustc_hash::FxHashMap;
use serde::de::{self, Deserialize, Deserializer, MapAccess, Visitor};
use serde::{Serialize, Serializer};
use std::any::Any;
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
    /// The hop to change for this chain alone: copied first when other chains hold it.
    pub(crate) fn make_mut(&mut self) -> &mut CallHop {
        Arc::make_mut(&mut self.0)
    }
}

/// The hops met so far in a value written or read, numbered from 0 as they were first met.
#[derive(Default)]
struct Numbered {
    read: Vec<SharedHop>,
    /// By value, so that what is written does not tell which equal hops shared their memory.
    written: FxHashMap<SharedHop, u64>,
    /// By address, with the hop: while it is held, no other hop takes the address. At most
    /// [`MAX_MET`], as facts moved with their text can hold equal hops of their own per chain.
    met: FxHashMap<usize, (SharedHop, u64)>,
    /// The other shared values ([`write_once`]), as `read` and `met` hold the hops.
    values_read: Vec<Arc<dyn Any + Send + Sync>>,
    values_met: FxHashMap<usize, (Arc<dyn Any + Send + Sync>, usize)>,
}

/// The addresses [`Numbered`] keeps, at most. A hop met past them is found by its value.
const MAX_MET: usize = 1 << 16;

impl Numbered {
    /// The number of a hop to write, or none the first time, when it is to be written in full.
    fn number(&mut self, hop: &SharedHop) -> Option<u64> {
        let address = Arc::as_ptr(&hop.0).addr();
        if let Some((_, number)) = self.met.get(&address) {
            return Some(*number);
        }
        let next = self.written.len() as u64;
        let number = *self.written.entry(hop.clone()).or_insert(next);
        if self.met.len() < MAX_MET {
            self.met.insert(address, (hop.clone(), number));
        }
        (number != next).then_some(number)
    }
}

thread_local! {
    /// The thread's, as a derived `Serialize` or `Deserialize` is handed no table.
    static HOPS: RefCell<Option<Numbered>> = const { RefCell::new(None) };
}

/// What `run` gives, writing one value on this thread with each hop in full once and its number
/// after that, or reading one written so: its chains share their hops again. A value of its own
/// that `run` writes meanwhile, in any format, is written in here again or in [`whole_hops`].
pub fn numbered_hops<T>(run: impl FnOnce() -> T) -> T {
    with_table(Some(Numbered::default()), run)
}

/// What `run` gives with every hop written in full, also inside [`numbered_hops`].
pub fn whole_hops<T>(run: impl FnOnce() -> T) -> T {
    with_table(None, run)
}

fn with_table<T>(table: Option<Numbered>, run: impl FnOnce() -> T) -> T {
    struct PutBack(Option<Numbered>);
    impl Drop for PutBack {
        fn drop(&mut self) {
            HOPS.set(self.0.take());
        }
    }
    let _before = PutBack(HOPS.replace(table));
    run()
}

/// Whether [`numbered_hops`] runs.
pub(crate) fn numbered() -> bool {
    HOPS.with_borrow(Option::is_some)
}

/// A shared value as [`write_once`] writes it.
#[derive(Serialize, serde::Deserialize)]
enum Once<T> {
    Whole(T),
    /// The number of one written before.
    Met(usize),
}

/// Write `value`, inside [`numbered_hops`]: in full once, then its number.
pub(crate) fn write_once<T, S>(value: &Arc<T>, serializer: S) -> Result<S::Ok, S::Error>
where
    T: Serialize + Send + Sync + 'static,
    S: Serializer,
{
    let address = Arc::as_ptr(value).addr();
    if let Some(n) = HOPS.with_borrow(|t| Some(t.as_ref()?.values_met.get(&address)?.1)) {
        return Once::<&T>::Met(n).serialize(serializer);
    }
    let written = Once::Whole(&**value).serialize(serializer)?;
    // Numbered once it is whole, after the values it holds, as it is read.
    HOPS.with_borrow_mut(|t| {
        t.iter_mut().for_each(|t| {
            let n = t.values_met.len();
            t.values_met.insert(address, (value.clone(), n));
        })
    });
    Ok(written)
}

/// Read what [`write_once`] wrote: the value shared with those read before under its number.
pub(crate) fn read_once<'de, T, D>(deserializer: D) -> Result<Arc<T>, D::Error>
where
    T: Deserialize<'de> + Send + Sync + 'static,
    D: Deserializer<'de>,
{
    match Once::<T>::deserialize(deserializer)? {
        Once::Whole(value) => {
            let value = Arc::new(value);
            HOPS.with_borrow_mut(|t| {
                (t.iter_mut()).for_each(|t| t.values_read.push(value.clone()))
            });
            Ok(value)
        }
        Once::Met(n) => HOPS
            .with_borrow(|t| t.as_ref()?.values_read.get(n).cloned())
            .and_then(|value| value.downcast().ok())
            .ok_or_else(|| de::Error::custom("the number of no value read before")),
    }
}

impl Serialize for SharedHop {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match HOPS.with_borrow_mut(|table| table.as_mut()?.number(self)) {
            Some(number) => serializer.serialize_u64(number),
            None => CallHop::serialize(self, serializer),
        }
    }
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
                (HOPS.with_borrow(|t| t.as_ref()?.read.get(usize::try_from(number).ok()?).cloned()))
                    .ok_or_else(|| E::invalid_value(de::Unexpected::Unsigned(number), &self))
            }

            fn visit_map<A: MapAccess<'de>>(self, fields: A) -> Result<SharedHop, A::Error> {
                let fields = de::value::MapAccessDeserializer::new(fields);
                let hop = SharedHop::from(CallHop::deserialize(fields)?);
                HOPS.with_borrow_mut(|t| t.iter_mut().for_each(|t| t.read.push(hop.clone())));
                Ok(hop)
            }
        }
        if HOPS.with_borrow(Option::is_none) {
            return CallHop::deserialize(deserializer).map(Self::from);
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
