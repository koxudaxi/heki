//! MessagePack that names a struct's fields and an enum's variants by their positions, which
//! `rmp_serde` reads back as it reads names.
//!
//! A struct is a map from the position of each field it writes to the field's value. A field a
//! `skip_serializing_if` leaves out takes its position all the same, so the next one keeps its
//! own, and a reader fills it with its default as it would a name left out. An enum variant is
//! its position: alone for a unit variant, else the key of a one-entry map holding its value.
//! Everything else is written as `rmp_serde` writes it, but for the hops of call chains
//! ([`SharedHop`]): a body holds each once, and its number wherever a chain goes through it again.

use heki_effect::{SharedHop, reading_hops};
use rmp::encode;
use rustc_hash::FxHashMap;
use serde::de::DeserializeOwned;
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

/// `value` as an entry's body: MessagePack with fields and variants named by their positions
/// in an LZ4 frame. The module and class names repeat within an entry. The encoding goes into the
/// frame as it is made, a buffer at a time, so only the compressed body is held whole.
pub(crate) fn encode_frame(value: &impl Serialize) -> Option<Vec<u8>> {
    use lz4_flex::frame::{BlockMode, BlockSize, FrameEncoder, FrameInfo};
    // Each block refers back to the one before it, as one block over the whole body would.
    let info = (FrameInfo::new().block_size(BlockSize::Max64KB)).block_mode(BlockMode::Linked);
    let frame = FrameEncoder::with_frame_info(info, Vec::new());
    let buffered = std::io::BufWriter::with_capacity(1 << 16, frame);
    let frame = write(buffered, value).ok()?.into_inner().ok()?;
    frame.finish().ok()
}

/// The value [`encode_frame`] wrote into `body`. The frame is decompressed whole first: reading
/// the value from a slice costs less than reading it from the frame a few bytes at a time.
pub(crate) fn decode_frame<T: DeserializeOwned>(body: &[u8]) -> Option<T> {
    use std::io::Read;
    let mut bytes = Vec::with_capacity(body.len() * 4);
    (lz4_flex::frame::FrameDecoder::new(body).read_to_end(&mut bytes)).ok()?;
    reading_hops(|| rmp_serde::from_slice(&bytes)).ok()
}

/// Write `value` into `out`, for a read in [`reading_hops`].
pub(crate) fn write<W: Write>(out: W, value: &impl Serialize) -> Result<W, Refused> {
    written_with(out, value, true)
}

/// Write `value` into `out` with each place in a text ([`heki_ast::Span`]) as nil: two values
/// equal but for where they are in their texts write the same bytes. Hops are written in full.
pub(crate) fn write_without_places<W: Write>(out: W, value: &impl Serialize) -> Result<W, Refused> {
    written_with(out, value, false)
}

fn written_with<W: Write>(out: W, value: &impl Serialize, places: bool) -> Result<W, Refused> {
    let hops = places.then(Hops::default);
    let mut packed = Packed { out, places, hops };
    value.serialize(&mut packed)?;
    Ok(packed.out)
}

struct Packed<W> {
    out: W,
    /// Whether the offsets of places are written.
    places: bool,
    /// The hops written so far, or none where each is written in full.
    hops: Option<Hops>,
}

/// The number of each hop written, in the order they were first written.
#[derive(Default)]
struct Hops {
    /// By its encoding, so that a body does not tell which equal hops shared their memory.
    written: FxHashMap<Vec<u8>, u64>,
    /// By its address: the value written is borrowed until its body ends, so no other hop takes
    /// the address of one met before.
    met: FxHashMap<usize, u64>,
}

/// A writer into memory, of what goes into a body later.
fn aside(places: bool, hops: Option<Hops>) -> Packed<Vec<u8>> {
    let out = Vec::new();
    Packed { out, places, hops }
}

impl<W: Write> Packed<W> {
    fn count(&mut self, len: usize, map: bool) -> Result<(), Refused> {
        let len = u32::try_from(len).map_err(|_| Refused(format!("{len} items")))?;
        if map {
            written(encode::write_map_len(&mut self.out, len))
        } else {
            written(encode::write_array_len(&mut self.out, len))
        }
    }

    fn variant(&mut self, index: u32) -> Result<(), Refused> {
        written(encode::write_uint(&mut self.out, u64::from(index)))
    }

    /// The one-entry map whose key is the variant at `index`, its value to follow.
    fn variant_holding(&mut self, index: u32) -> Result<(), Refused> {
        self.count(1, true)?;
        self.variant(index)
    }

    /// `hop` in full where the body does not hold it yet, else its number.
    fn hop<T: Serialize + ?Sized>(&mut self, hop: &T) -> Result<(), Refused> {
        let Some(hops) = &mut self.hops else {
            return hop.serialize(self);
        };
        let address = std::ptr::from_ref(hop).cast::<()>().addr();
        let number = match hops.met.get(&address) {
            Some(&number) => number,
            None => {
                let mut whole = aside(self.places, None);
                hop.serialize(&mut whole)?;
                let next = hops.written.len() as u64;
                let number = *hops.written.entry(whole.out.clone()).or_insert(next);
                hops.met.insert(address, number);
                if number == next {
                    return written(self.out.write_all(&whole.out));
                }
                number
            }
        };
        written(encode::write_uint(&mut self.out, number))
    }

    fn items(&mut self, len: Option<usize>, map: bool) -> Result<Items<'_, W>, Refused> {
        let held = match len {
            Some(len) => {
                self.count(len, map)?;
                None
            }
            None => Some((aside(self.places, self.hops.take()), 0)),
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
            place: false,
        })
    }

    /// A place written as nil, its fields left out.
    fn place(&mut self, len: usize) -> Result<Fields<'_, W>, Refused> {
        written(encode::write_nil(&mut self.out))?;
        Ok(Fields {
            to: self,
            next: 0,
            left: len,
            place: true,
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
        self.to.hops = held.hops;
        written(self.to.out.write_all(&held.out))
    }
}

/// The fields of a struct, after their count, each keyed by its position.
struct Fields<'a, W> {
    to: &'a mut Packed<W>,
    next: u32,
    left: usize,
    /// The struct is a place written without its offsets ([`write_without_places`]).
    place: bool,
}

impl<W: Write> Fields<'_, W> {
    fn field<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Refused> {
        self.left = (self.left.checked_sub(1))
            .ok_or_else(|| Refused("more fields than the struct counts".to_owned()))?;
        if self.place {
            return Ok(());
        }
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
        written(encode::write_bool(&mut self.out, v))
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
        written(encode::write_sint(&mut self.out, v))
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
        written(encode::write_uint(&mut self.out, v))
    }

    fn serialize_u128(self, v: u128) -> Result<(), Refused> {
        self.serialize_bytes(&v.to_be_bytes())
    }

    fn serialize_f32(self, v: f32) -> Result<(), Refused> {
        written(encode::write_f32(&mut self.out, v))
    }

    fn serialize_f64(self, v: f64) -> Result<(), Refused> {
        written(encode::write_f64(&mut self.out, v))
    }

    fn serialize_char(self, v: char) -> Result<(), Refused> {
        self.serialize_str(v.encode_utf8(&mut [0; 4]))
    }

    fn serialize_str(self, v: &str) -> Result<(), Refused> {
        written(encode::write_str(&mut self.out, v))
    }

    fn serialize_bytes(self, v: &[u8]) -> Result<(), Refused> {
        written(encode::write_bin(&mut self.out, v))
    }

    fn serialize_none(self) -> Result<(), Refused> {
        self.serialize_unit()
    }

    fn serialize_some<T: Serialize + ?Sized>(self, value: &T) -> Result<(), Refused> {
        value.serialize(self)
    }

    fn serialize_unit(self) -> Result<(), Refused> {
        written(encode::write_nil(&mut self.out))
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
        name: &'static str,
        value: &T,
    ) -> Result<(), Refused> {
        if name == SharedHop::NAME {
            return self.hop(value);
        }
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

    fn serialize_struct(self, name: &'static str, len: usize) -> Result<Fields<'a, W>, Refused> {
        if name == "Span" && !self.places {
            return self.place(len);
        }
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
    use heki_effect::SharedChain;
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

    impl<I: Iterator<Item: Serialize> + Clone> Serialize for Items<I> {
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
        address: std::net::IpAddr,
    }

    /// Each form of value reads back as it was written, a field left out by
    /// `skip_serializing_if` as its default and the fields after it at their own positions, and
    /// in fewer bytes than with names. An address is written in its compact form, which is the
    /// one the reader expects.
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
            address: std::net::IpAddr::from([127, 0, 0, 1]),
        };
        let bytes = write(Vec::new(), &every).unwrap();
        let read: Every = rmp_serde::from_slice(&bytes).unwrap();
        assert_eq!(read, every);
        let named = rmp_serde::to_vec_named(&every).unwrap();
        assert!(bytes.len() < named.len(), "{} {}", bytes.len(), named.len());
    }

    /// A place in a text, as [`heki_ast::Span`] writes it.
    #[derive(Clone, Serialize)]
    struct Span {
        start: u32,
        end: u32,
    }

    #[derive(Serialize)]
    struct Placed {
        name: &'static str,
        places: Vec<Span>,
        at: Option<Span>,
    }

    /// Values equal but for the offsets of their places write the same bytes without the
    /// places, and other bytes with them. Values that differ in anything else differ either way.
    #[test]
    fn places_are_left_out_alone() {
        let placed = |name, from: u32| Placed {
            name,
            places: vec![
                Span {
                    start: from,
                    end: from + 3
                };
                2
            ],
            at: Some(Span {
                start: from + 9,
                end: from + 12,
            }),
        };
        let both = |value: &Placed| {
            let with = write(Vec::new(), value).unwrap();
            (with, write_without_places(Vec::new(), value).unwrap())
        };
        let (here, there, other) = (
            both(&placed("a", 0)),
            both(&placed("a", 40)),
            both(&placed("b", 0)),
        );
        assert_ne!(here.0, there.0);
        assert_eq!(here.1, there.1);
        assert_ne!(here.1, other.1);
        assert!(here.1.len() < here.0.len());
    }

    fn hop(callee: &str) -> SharedHop {
        SharedHop::from(heki_effect::CallHop {
            caller: heki_effect::FuncKey {
                module: "m".to_owned(),
                qualname: "f".to_owned(),
            },
            callee: callee.to_owned(),
            span: heki_ast::Span { start: 3, end: 7 },
            path: "pkg/m.py".into(),
        })
    }

    /// A body holds a hop once however many chains go through it, in a list of untold length
    /// too, and equal hops once whether or not they share their memory. The chains read back
    /// equal, and share their hops. The bytes without places hold every hop in full.
    #[test]
    fn a_body_holds_each_hop_once() {
        let (a, b) = (hop("m.a"), hop("m.b"));
        let shared = [vec![a.clone(), b.clone()], vec![a, b.clone()], vec![b]];
        let copied = |chain: &SharedChain| chain.iter().map(|h| hop(&h.callee)).collect();
        let written = |chains: &[SharedChain; 3]| {
            let value = (Items(chains[0].iter().filter(|_| true)), &chains[1..]);
            let full = write_without_places(Vec::new(), &value).unwrap();
            (encode_frame(&value).unwrap(), full)
        };
        let bodies = written(&shared);
        assert_eq!(written(&shared.each_ref().map(copied)), bodies);
        let (body, full) = bodies;
        let (first, others): (SharedChain, Vec<SharedChain>) = decode_frame(&body).unwrap();
        assert_eq!((&first, &others[..]), (&shared[0], &shared[1..]));
        let same = |a: &SharedHop, b: &SharedHop| std::ptr::eq(&**a, &**b);
        assert!(same(&first[0], &others[0][0]) && same(&first[1], &others[0][1]));
        assert!(same(&first[1], &others[1][0]));
        let held = |bytes: &[u8]| bytes.windows(8).filter(|w| w == b"pkg/m.py").count();
        let plain = write(Vec::new(), &shared).unwrap();
        assert_eq!((held(&plain), held(&full)), (2, 5));
    }

    /// The number of a hop the body does not hold before it is damage, also where the body read
    /// before held one.
    #[test]
    fn the_number_of_a_hop_not_read_is_damage() {
        let one = encode_frame(&[hop("m.a")]).unwrap();
        for number in [0, 1, u64::MAX] {
            assert!(decode_frame::<SharedChain>(&one).is_some());
            let damaged = encode_frame(&[number]).unwrap();
            assert_eq!(decode_frame::<SharedChain>(&damaged), None, "{number}");
        }
    }

    /// A text format holds the hops themselves. A number in it names a hop only in
    /// [`reading_hops`], where a read inside another, a panicking one too, has its own hops.
    #[test]
    fn a_number_names_a_hop_of_the_read_around_it() {
        let read = |text: &str| serde_json::from_str::<SharedChain>(text);
        let chain = vec![hop("m.a"), hop("m.b")];
        let whole = serde_json::to_string(&chain).unwrap();
        let why = read("[0]").unwrap_err().to_string();
        assert!(
            why.contains("a hop or the number of one read before"),
            "{why}"
        );
        reading_hops(|| {
            assert_eq!(read(&whole).unwrap(), chain);
            assert!(reading_hops(|| read("[0]")).is_err());
            let panicked = std::panic::catch_unwind(|| reading_hops(|| panic!("while reading")));
            assert!(panicked.is_err());
            assert_eq!(read("[1]").unwrap(), chain[1..]);
        });
        assert!(read("[0]").is_err());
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
        let mut full: [u8; 0] = [];
        assert!(write(&mut full[..], &1u8).is_err());
    }
}
