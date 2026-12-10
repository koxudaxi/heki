//! `extend-<key>`: entries a contract table adds after the list of `<key>`, its own or else its
//! defaults table's, as `extend-select` adds rules after `select`. The fold writes the key out
//! ([`crate::fold`]). Reading the file as written ([`tables`]) checks each `extend-<key>` as
//! `<key>` would be read, so a wrong value is reported where it is written, and leaves it to the
//! fold.

use crate::defaults::NOT_DEFAULTED;
use serde::de::value::MapAccessDeserializer;
use serde::de::{DeserializeSeed, Deserializer, IntoDeserializer, MapAccess, Visitor};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::marker::PhantomData;

/// The prefix of a key whose entries a table adds after the list of the key it names.
pub(crate) const PREFIX: &str = "extend-";

/// The key whose list `key` extends, when it is an `extend-` key.
pub(crate) fn extended(key: &str) -> Option<&str> {
    key.strip_prefix(PREFIX)
}

/// The `extend-` keys of a table of the contract type `T`: one for each key whose value, unset,
/// is a list, apart from the keys that name one contract.
pub(crate) fn keys_of<T: Default + Serialize>() -> Vec<String> {
    let value = serde_json::to_value(T::default()).expect("a contract serializes");
    (value.as_object().into_iter().flatten())
        .filter(|(key, value)| value.is_array() && !NOT_DEFAULTED.contains(&key.as_str()))
        .map(|(key, _)| format!("{PREFIX}{key}"))
        .collect()
}

/// The tables of a contract kind, each read without its `extend-` keys, which are checked as
/// the keys they extend.
pub(crate) fn tables<'de, D, T>(deserializer: D) -> Result<Vec<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    let tables: Vec<Extending<T>> = Vec::deserialize(deserializer)?;
    Ok(tables.into_iter().map(|t| t.0).collect())
}

struct Extending<T>(T);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Extending<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer
            .deserialize_map(TableVisitor(PhantomData))
            .map(Extending)
    }
}

struct TableVisitor<T>(PhantomData<T>);

impl<'de, T: Deserialize<'de>> Visitor<'de> for TableVisitor<T> {
    type Value = T;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a table")
    }

    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<T, A::Error> {
        let keys = WithoutExtend {
            map,
            table: PhantomData::<T>,
        };
        T::deserialize(MapAccessDeserializer::new(keys))
    }
}

/// The keys of a table but its `extend-` keys, whose values are read as `T`'s keys they extend.
struct WithoutExtend<A, T> {
    map: A,
    table: PhantomData<T>,
}

impl<'de, A: MapAccess<'de>, T: Deserialize<'de>> MapAccess<'de> for WithoutExtend<A, T> {
    type Error = A::Error;

    fn next_key_seed<K: DeserializeSeed<'de>>(
        &mut self,
        seed: K,
    ) -> Result<Option<K::Value>, A::Error> {
        while let Some(key) = self.map.next_key::<String>()? {
            match extended(&key) {
                Some(listed) => self.map.next_value_seed(ReadAs::<T> {
                    key: listed.to_owned(),
                    table: PhantomData,
                })?,
                None => return seed.deserialize(key.into_deserializer()).map(Some),
            }
        }
        Ok(None)
    }

    fn next_value_seed<V: DeserializeSeed<'de>>(&mut self, seed: V) -> Result<V::Value, A::Error> {
        self.map.next_value_seed(seed)
    }
}

/// A value read as the value of `key` in a table of `T` that holds only it.
struct ReadAs<T> {
    key: String,
    table: PhantomData<T>,
}

impl<'de, T: Deserialize<'de>> DeserializeSeed<'de> for ReadAs<T> {
    type Value = ();

    fn deserialize<D: Deserializer<'de>>(self, value: D) -> Result<(), D::Error> {
        let one = OneKey {
            key: Some(self.key),
            value: Some(value),
        };
        T::deserialize(MapAccessDeserializer::new(one)).map(drop)
    }
}

/// A table of one key and its value.
struct OneKey<D> {
    key: Option<String>,
    value: Option<D>,
}

impl<'de, D: Deserializer<'de>> MapAccess<'de> for OneKey<D> {
    type Error = D::Error;

    fn next_key_seed<K: DeserializeSeed<'de>>(
        &mut self,
        seed: K,
    ) -> Result<Option<K::Value>, D::Error> {
        let Some(key) = self.key.take() else {
            return Ok(None);
        };
        seed.deserialize(key.into_deserializer()).map(Some)
    }

    fn next_value_seed<V: DeserializeSeed<'de>>(&mut self, seed: V) -> Result<V::Value, D::Error> {
        let value = self.value.take().expect("a value follows its key");
        seed.deserialize(value)
    }
}
