//! MessagePack that names a struct's fields and an enum's variants by their positions, which
//! `rmp_serde` reads back as it reads names.
//!
//! A struct is a map from the position of each field it writes to the field's value. A field a
//! `skip_serializing_if` leaves out takes its position all the same, so the next one keeps its
//! own, and a reader fills it with its default as it would a name left out. An enum variant is
//! its position: alone for a unit variant, else the key of a one-entry map holding its value.
//! Everything else is written as `rmp_serde` writes it.

use rmp::encode;
use serde::ser::{self, Serialize};
use std::fmt::{self, Debug, Display};
use std::io::Write;

/// Why a value could not be written.
#[derive(Debug)]
pub(crate) struct Refused(String);

impl Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Refused {}

impl ser::Error for Refused {
    fn custom<T: Display>(msg: T) -> Self {
        Self(msg.to_string())
    }
}

fn written<T, E: Debug>(result: Result<T, E>) -> Result<(), Refused> {
    result.map(|_| ()).map_err(|e| Refused(format!("{e:?}")))
}

/// Write `value` into `out`.
pub(crate) fn write<W: Write>(out: W, value: &impl Serialize) -> Result<W, Refused> {
    let mut packed = Packed(out);
    value.serialize(&mut packed)?;
    Ok(packed.0)
}

struct Packed<W>(W);

impl<W: Write> Packed<W> {
    fn count(&mut self, len: usize, map: bool) -> Result<(), Refused> {
        let len = u32::try_from(len).map_err(|_| Refused(format!("{len} items")))?;
        if map {
            written(encode::write_map_len(&mut self.0, len))
        } else {
            written(encode::write_array_len(&mut self.0, len))
        }
    }

    fn variant(&mut self, index: u32) -> Result<(), Refused> {
        written(encode::write_uint(&mut self.0, u64::from(index)))
    }

    /// The one-entry map whose key is the variant at `index`, its value to follow.
    fn variant_holding(&mut self, index: u32) -> Result<(), Refused> {
        self.count(1, true)?;
        self.variant(index)
    }

    fn items(&mut self, len: Option<usize>, map: bool) -> Result<Items<'_, W>, Refused> {
        let held = match len {
            Some(len) => {
                self.count(len, map)?;
                None
            }
            None => Some((Packed(Vec::new()), 0)),
        };
        Ok(Items {
            to: self,
            held,
            map,
        })
    }

    fn fields(&mut self, len: usize) -> Result<Fields<'_, W>, Refused> {
        self.count(len, true)?;
        Ok(Fields {
            to: self,
            next: 0,
            left: len,
        })
    }
}

/// The items of a sequence, a tuple or a map, after their count. A sequence or a map that does
/// not tell its length ahead is held until it ends, then written after its count.
struct Items<'a, W> {
    to: &'a mut Packed<W>,
    held: Option<(Packed<Vec<u8>>, usize)>,
    map: bool,
}

impl<W: Write> Items<'_, W> {
    fn item<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Refused> {
        match &mut self.held {
            Some((held, count)) => {
                *count += 1;
                value.serialize(held)
            }
            None => value.serialize(&mut *self.to),
        }
    }

    fn done(self) -> Result<(), Refused> {
        let Some((held, count)) = self.held else {
            return Ok(());
        };
        // A map's count is of its entries, each a key and a value.
        let count = if self.map { count / 2 } else { count };
        self.to.count(count, self.map)?;
        written(self.to.0.write_all(&held.0))
    }
}

/// The fields of a struct, after their count, each keyed by its position.
struct Fields<'a, W> {
    to: &'a mut Packed<W>,
    next: u32,
    left: usize,
}

impl<W: Write> Fields<'_, W> {
    fn field<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Refused> {
        self.left = (self.left.checked_sub(1))
            .ok_or_else(|| Refused("more fields than the struct counts".to_owned()))?;
        self.to.variant(self.next)?;
        self.next += 1;
        value.serialize(&mut *self.to)
    }

    fn done(self) -> Result<(), Refused> {
        match self.left {
            0 => Ok(()),
            left => Err(Refused(format!(
                "{left} fields the struct counts are missing"
            ))),
        }
    }
}

impl<'a, W: Write> ser::Serializer for &'a mut Packed<W> {
    type Ok = ();
    type Error = Refused;
    type SerializeSeq = Items<'a, W>;
    type SerializeTuple = Items<'a, W>;
    type SerializeTupleStruct = Items<'a, W>;
    type SerializeTupleVariant = Items<'a, W>;
    type SerializeMap = Items<'a, W>;
    type SerializeStruct = Fields<'a, W>;
    type SerializeStructVariant = Fields<'a, W>;

    fn is_human_readable(&self) -> bool {
        false
    }

    fn serialize_bool(self, v: bool) -> Result<(), Refused> {
        written(encode::write_bool(&mut self.0, v))
    }

    fn serialize_i8(self, v: i8) -> Result<(), Refused> {
        self.serialize_i64(i64::from(v))
    }

    fn serialize_i16(self, v: i16) -> Result<(), Refused> {
        self.serialize_i64(i64::from(v))
    }

    fn serialize_i32(self, v: i32) -> Result<(), Refused> {
        self.serialize_i64(i64::from(v))
    }

    fn serialize_i64(self, v: i64) -> Result<(), Refused> {
        written(encode::write_sint(&mut self.0, v))
    }

    fn serialize_i128(self, v: i128) -> Result<(), Refused> {
        self.serialize_bytes(&v.to_be_bytes())
    }

    fn serialize_u8(self, v: u8) -> Result<(), Refused> {
        self.serialize_u64(u64::from(v))
    }

    fn serialize_u16(self, v: u16) -> Result<(), Refused> {
        self.serialize_u64(u64::from(v))
    }

    fn serialize_u32(self, v: u32) -> Result<(), Refused> {
        self.serialize_u64(u64::from(v))
    }

    fn serialize_u64(self, v: u64) -> Result<(), Refused> {
        written(encode::write_uint(&mut self.0, v))
    }

    fn serialize_u128(self, v: u128) -> Result<(), Refused> {
        self.serialize_bytes(&v.to_be_bytes())
    }

    fn serialize_f32(self, v: f32) -> Result<(), Refused> {
        written(encode::write_f32(&mut self.0, v))
    }

    fn serialize_f64(self, v: f64) -> Result<(), Refused> {
        written(encode::write_f64(&mut self.0, v))
    }

    fn serialize_char(self, v: char) -> Result<(), Refused> {
        self.serialize_str(v.encode_utf8(&mut [0; 4]))
    }

    fn serialize_str(self, v: &str) -> Result<(), Refused> {
        written(encode::write_str(&mut self.0, v))
    }

    fn serialize_bytes(self, v: &[u8]) -> Result<(), Refused> {
        written(encode::write_bin(&mut self.0, v))
    }

    fn serialize_none(self) -> Result<(), Refused> {
        self.serialize_unit()
    }

    fn serialize_some<T: Serialize + ?Sized>(self, value: &T) -> Result<(), Refused> {
        value.serialize(self)
    }

    fn serialize_unit(self) -> Result<(), Refused> {
        written(encode::write_nil(&mut self.0))
    }

    fn serialize_unit_struct(self, _: &'static str) -> Result<(), Refused> {
        self.count(0, false)
    }

    fn serialize_unit_variant(
        self,
        _: &'static str,
        index: u32,
        _: &'static str,
    ) -> Result<(), Refused> {
        self.variant(index)
    }

    fn serialize_newtype_struct<T: Serialize + ?Sized>(
        self,
        _: &'static str,
        value: &T,
    ) -> Result<(), Refused> {
        value.serialize(self)
    }

    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        self,
        _: &'static str,
        index: u32,
        _: &'static str,
        value: &T,
    ) -> Result<(), Refused> {
        self.variant_holding(index)?;
        value.serialize(self)
    }

    fn serialize_seq(self, len: Option<usize>) -> Result<Items<'a, W>, Refused> {
        self.items(len, false)
    }

    fn serialize_tuple(self, len: usize) -> Result<Items<'a, W>, Refused> {
        self.items(Some(len), false)
    }

    fn serialize_tuple_struct(self, _: &'static str, len: usize) -> Result<Items<'a, W>, Refused> {
        self.items(Some(len), false)
    }

    fn serialize_tuple_variant(
        self,
        _: &'static str,
        index: u32,
        _: &'static str,
        len: usize,
    ) -> Result<Items<'a, W>, Refused> {
        self.variant_holding(index)?;
        self.items(Some(len), false)
    }

    fn serialize_map(self, len: Option<usize>) -> Result<Items<'a, W>, Refused> {
        self.items(len, true)
    }

    fn serialize_struct(self, _: &'static str, len: usize) -> Result<Fields<'a, W>, Refused> {
        self.fields(len)
    }

    fn serialize_struct_variant(
        self,
        _: &'static str,
        index: u32,
        _: &'static str,
        len: usize,
    ) -> Result<Fields<'a, W>, Refused> {
        self.variant_holding(index)?;
        self.fields(len)
    }
}

impl<W: Write> ser::SerializeSeq for Items<'_, W> {
    type Ok = ();
    type Error = Refused;

    fn serialize_element<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Refused> {
        self.item(value)
    }

    fn end(self) -> Result<(), Refused> {
        self.done()
    }
}

impl<W: Write> ser::SerializeTuple for Items<'_, W> {
    type Ok = ();
    type Error = Refused;

    fn serialize_element<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Refused> {
        self.item(value)
    }

    fn end(self) -> Result<(), Refused> {
        self.done()
    }
}

impl<W: Write> ser::SerializeTupleStruct for Items<'_, W> {
    type Ok = ();
    type Error = Refused;

    fn serialize_field<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Refused> {
        self.item(value)
    }

    fn end(self) -> Result<(), Refused> {
        self.done()
    }
}

impl<W: Write> ser::SerializeTupleVariant for Items<'_, W> {
    type Ok = ();
    type Error = Refused;

    fn serialize_field<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Refused> {
        self.item(value)
    }

    fn end(self) -> Result<(), Refused> {
        self.done()
    }
}

impl<W: Write> ser::SerializeMap for Items<'_, W> {
    type Ok = ();
    type Error = Refused;

    fn serialize_key<T: Serialize + ?Sized>(&mut self, key: &T) -> Result<(), Refused> {
        self.item(key)
    }

    fn serialize_value<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Refused> {
        self.item(value)
    }

    fn end(self) -> Result<(), Refused> {
        self.done()
    }
}

impl<W: Write> ser::SerializeStruct for Fields<'_, W> {
    type Ok = ();
    type Error = Refused;

    fn serialize_field<T: Serialize + ?Sized>(
        &mut self,
        _: &'static str,
        value: &T,
    ) -> Result<(), Refused> {
        self.field(value)
    }

    fn skip_field(&mut self, _: &'static str) -> Result<(), Refused> {
        self.next += 1;
        Ok(())
    }

    fn end(self) -> Result<(), Refused> {
        self.done()
    }
}

impl<W: Write> ser::SerializeStructVariant for Fields<'_, W> {
    type Ok = ();
    type Error = Refused;

    fn serialize_field<T: Serialize + ?Sized>(
        &mut self,
        _: &'static str,
        value: &T,
    ) -> Result<(), Refused> {
        self.field(value)
    }

    fn skip_field(&mut self, _: &'static str) -> Result<(), Refused> {
        self.next += 1;
        Ok(())
    }

    fn end(self) -> Result<(), Refused> {
        self.done()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    use std::collections::BTreeMap;

    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct Marker;

    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct Wrapped(u8);

    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct Pair(u8, String);

    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    enum Shape {
        Unit,
        Newtype(u8),
        Tuple(u8, bool),
        Struct {
            #[serde(default, skip_serializing_if = "Option::is_none")]
            left: Option<u8>,
            right: u8,
        },
    }

    /// A list and a table that do not tell their lengths ahead.
    #[derive(Debug, PartialEq)]
    struct Untold(Vec<u8>, BTreeMap<String, u8>);

    impl Serialize for Untold {
        fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
            use ser::SerializeTuple;
            let mut both = s.serialize_tuple(2)?;
            both.serialize_element(&Items(self.0.iter().filter(|_| true)))?;
            both.serialize_element(&Entries(self.1.iter().filter(|_| true)))?;
            both.end()
        }
    }

    impl<'de> Deserialize<'de> for Untold {
        fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
            <(Vec<u8>, BTreeMap<String, u8>)>::deserialize(d).map(|(a, b)| Self(a, b))
        }
    }

    struct Items<I>(I);

    impl<'a, I: Iterator<Item = &'a u8> + Clone> Serialize for Items<I> {
        fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
            s.collect_seq(self.0.clone())
        }
    }

    struct Entries<I>(I);

    impl<'a, I: Iterator<Item = (&'a String, &'a u8)> + Clone> Serialize for Entries<I> {
        fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
            s.collect_map(self.0.clone())
        }
    }

    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct Every {
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        skipped: Vec<u8>,
        flag: bool,
        small: (i8, i16, i32, i64, i128),
        unsigned: (u8, u16, u32, u64, u128),
        float: (f32, f64),
        text: (char, String),
        options: (Option<u8>, Option<u8>),
        units: ((), Marker, Wrapped, Pair),
        shapes: Vec<Shape>,
        table: BTreeMap<String, Shape>,
        untold: Untold,
    }

    /// Each form of value reads back as it was written, a field left out by
    /// `skip_serializing_if` as its default and the fields after it at their own positions, and
    /// in fewer bytes than with names.
    #[test]
    fn every_form_reads_back_as_written() {
        let every = Every {
            skipped: Vec::new(),
            flag: true,
            small: (-1, -300, -70_000, -5_000_000_000, -1),
            unsigned: (1, 300, 70_000, 5_000_000_000, 1),
            float: (0.5, 0.25),
            text: ('é', "text".to_owned()),
            options: (None, Some(3)),
            units: ((), Marker, Wrapped(4), Pair(5, "pair".to_owned())),
            shapes: vec![
                Shape::Unit,
                Shape::Newtype(6),
                Shape::Tuple(7, false),
                Shape::Struct {
                    left: None,
                    right: 8,
                },
                Shape::Struct {
                    left: Some(9),
                    right: 10,
                },
            ],
            table: BTreeMap::from([("key".to_owned(), Shape::Newtype(11))]),
            untold: Untold(vec![12, 13], BTreeMap::from([("untold".to_owned(), 14)])),
        };
        let bytes = write(Vec::new(), &every).unwrap();
        let read: Every = rmp_serde::from_slice(&bytes).unwrap();
        assert_eq!(read, every);
        let named = rmp_serde::to_vec_named(&every).unwrap();
        assert!(bytes.len() < named.len(), "{} {}", bytes.len(), named.len());
    }

    /// A struct that writes other fields than it counts.
    struct Miscounted(usize, usize);

    impl Serialize for Miscounted {
        fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
            use ser::SerializeStruct;
            let mut fields = s.serialize_struct("Miscounted", self.0)?;
            for _ in 0..self.1 {
                fields.serialize_field("field", &1u8)?;
            }
            fields.end()
        }
    }

    struct Refusing;

    impl Serialize for Refusing {
        fn serialize<S: Serializer>(&self, _: S) -> Result<S::Ok, S::Error> {
            Err(ser::Error::custom("refused"))
        }
    }

    /// A writer that takes nothing.
    struct Full;

    impl Write for Full {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(std::io::ErrorKind::StorageFull.into())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// A value that refuses to be written, a struct writing other fields than it counts, and a
    /// writer that takes nothing each fail the write, with why.
    #[test]
    fn a_write_fails_with_why() {
        let why = |e: Refused| e.to_string();
        assert_eq!(
            write(Vec::new(), &Refusing).map_err(why).err(),
            Some("refused".to_owned())
        );
        let more = write(Vec::new(), &Miscounted(1, 2)).map_err(why).err();
        assert_eq!(more.as_deref(), Some("more fields than the struct counts"));
        let fewer = write(Vec::new(), &Miscounted(2, 1)).map_err(why).err();
        assert_eq!(
            fewer.as_deref(),
            Some("1 fields the struct counts are missing")
        );
        assert!(write(Full, &1u8).is_err());
    }
}
