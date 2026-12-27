//! The hops of the call chains kept in facts: one value in memory for all the chains through a
//! call, and one in an entry of the cache, which holds each other shared value once too.

use crate::FuncKey;
use heki_ast::Span;
use rustc_hash::{FxHashMap, FxHashSet};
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

type Shared = Arc<dyn Any + Send + Sync>;

/// The hops and the other shared values met so far in a value written or read, each kind
/// numbered from 0 as they were first met.
#[derive(Default)]
pub(crate) struct Numbered {
    read: Vec<SharedHop>,
    /// By value, so that what is written does not tell which equal hops shared their memory.
    written: FxHashMap<SharedHop, u64>,
    /// By address, with the hop: while it is held, no other hop takes the address. At most
    /// [`MAX_MET`], as facts moved with their text can hold equal hops of their own per chain.
    met: FxHashMap<usize, (SharedHop, u64)>,
    /// The other shared values written, and the number of each by its address: while it is held,
    /// no other takes the address.
    values: Vec<Shared>,
    numbers: FxHashMap<usize, usize>,
    /// The other shared values read.
    read_values: Vec<Shared>,
    /// The names read ([`shared_name`]).
    names: FxHashSet<Arc<str>>,
    /// Hops are written in full ([`Self::during`]).
    whole_hops: bool,
}

/// The addresses [`Numbered`] keeps, at most. A hop met past them is found by its value.
const MAX_MET: usize = 1 << 16;

impl Numbered {
    /// What `run` gives, going on from the numbers met before. Only values that are in no
    /// unordered map have numbers here, not the hops: [`crate::positions`] orders the entries of
    /// a map after they are written, so a number could be read before its hop.
    pub(crate) fn during<T>(&mut self, run: impl FnOnce() -> T) -> T {
        self.whole_hops = true;
        with_table(Some(std::mem::take(self)), || {
            let out = run();
            *self = HOPS.take().unwrap_or_default();
            out
        })
    }

    /// The number of a hop to write, or none the first time, when it is to be written in full.
    fn number(&mut self, hop: &SharedHop) -> Option<u64> {
        if self.whole_hops {
            return None;
        }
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

/// The number of `value` inside [`numbered_hops`], once it is [`wrote`].
pub(crate) fn number_of<T>(value: &Arc<T>) -> Option<usize> {
    let address = Arc::as_ptr(value).addr();
    HOPS.with_borrow(|t| t.as_ref()?.numbers.get(&address).copied())
}

/// Give `value`, written in full, the next number.
pub(crate) fn wrote<T: Send + Sync + 'static>(value: Arc<T>) {
    HOPS.with_borrow_mut(|t| {
        if let Some(t) = t {
            (t.numbers).insert(Arc::as_ptr(&value).addr(), t.values.len());
            t.values.push(value);
        }
    });
}

/// Give `value`, read in full, the next number. The value written under that number in the same
/// table stays instead when it is the `same`.
pub(crate) fn read<T: Send + Sync + 'static>(value: Arc<T>, same: fn(&T, &T) -> bool) -> Arc<T> {
    HOPS.with_borrow_mut(|t| {
        let Some(t) = t else { return value };
        let written = t.values.get(t.read_values.len()).cloned();
        let written = written.and_then(|written| written.downcast().ok());
        let value = written.filter(|w| same(w, &value)).unwrap_or(value);
        t.read_values.push(value.clone());
        value
    })
}

/// The value read under `number`, when it is a `T`.
pub(crate) fn read_as<T: Send + Sync + 'static>(number: usize) -> Option<Arc<T>> {
    let value = HOPS.with_borrow(|t| t.as_ref()?.read_values.get(number).cloned())?;
    value.downcast().ok()
}

/// A name read, one in memory for all the equal ones read inside one [`numbered_hops`]: values
/// that differ, and so are read apart, name the same things.
pub(crate) fn shared_name<'de, D: Deserializer<'de>>(from: D) -> Result<Arc<str>, D::Error> {
    let name: Arc<str> = Deserialize::deserialize(from)?;
    Ok(HOPS.with_borrow_mut(|t| {
        let Some(t) = t else { return name };
        if let Some(kept) = t.names.get(&name) {
            return Arc::clone(kept);
        }
        t.names.insert(Arc::clone(&name));
        name
    }))
}

/// For a field many values share: inside [`numbered_hops`] it is written in full once, and by its
/// number after that; elsewhere always in full.
pub(crate) mod once {
    use super::{Arc, Deserialize, Deserializer, Serialize, Serializer, de};

    pub(crate) fn serialize<T, S: Serializer>(value: &Arc<T>, to: S) -> Result<S::Ok, S::Error>
    where
        T: Serialize + Send + Sync + 'static,
    {
        if !super::numbered() {
            return T::serialize(value, to);
        }
        let number = super::number_of(value);
        let whole = number.is_none().then_some(&**value);
        let written = (number, whole).serialize(to)?;
        if number.is_none() {
            super::wrote(Arc::clone(value));
        }
        Ok(written)
    }

    pub(crate) fn deserialize<'de, T, D: Deserializer<'de>>(from: D) -> Result<Arc<T>, D::Error>
    where
        T: Deserialize<'de> + Eq + Send + Sync + 'static,
    {
        if !super::numbered() {
            return T::deserialize(from).map(Arc::new);
        }
        let (number, whole): (Option<usize>, Option<T>) = Deserialize::deserialize(from)?;
        match (number, whole) {
            (None, Some(value)) => Ok(super::read(Arc::new(value), T::eq)),
            (Some(number), None) => super::read_as(number)
                .ok_or_else(|| de::Error::custom("no value of this type has the number")),
            _ => Err(de::Error::custom("a value and a number, or neither")),
        }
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
        if HOPS.with_borrow(|t| t.as_ref().is_none_or(|t| t.whole_hops)) {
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
