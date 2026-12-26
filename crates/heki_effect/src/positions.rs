//! Where the facts of a file are in its text: two values compared but for the places they hold
//! in one file, and the places of one file in a value moved to where an edit put them.
//!
//! A value is written through its `Serialize` as tokens ([`Tokens`]), each [`Span`] one token.
//! A span is a place in the file the `path` field of the innermost struct around it names (a
//! [`heki_ast::Place`], a [`crate::CallHop`]), or else in the file the value is a fact of. The
//! entries of every map are written in the order of their tokens, whatever order the map keeps
//! them in, so equal maps write equal tokens. The tokens read back into the value they were
//! written from.

use crate::hops::Numbered;
use heki_ast::Span;
use serde::de::{self, DeserializeOwned, IntoDeserializer, Visitor};
use serde::ser::{self, Serialize};
use std::cmp::Ordering;
use std::collections::HashMap;
use std::hash::{BuildHasher, Hash};
use std::path::Path;

/// Where the offsets of a file's facts went in an edit that changed nothing else: each old
/// offset the facts hold with its new one, the order of the new ones that of the old ones.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Relocation {
    /// Sorted, strictly increasing on both sides.
    pairs: Vec<(u32, u32)>,
}

impl Relocation {
    /// The relocation of `pairs` (old, new); none when an old offset goes to two new ones or
    /// the new ones are not in the order of the old ones (a definition moved past another).
    fn pairing(mut pairs: Vec<(u32, u32)>) -> Option<Self> {
        pairs.sort_unstable();
        pairs.dedup();
        let ordered = (pairs.windows(2)).all(|w| w[0].0 < w[1].0 && w[0].1 < w[1].1);
        ordered.then_some(Self { pairs })
    }

    /// The new offset of `old`, when the facts hold it.
    pub fn offset(&self, old: u32) -> Option<u32> {
        let i = self.pairs.binary_search_by_key(&old, |p| p.0).ok()?;
        Some(self.pairs[i].1)
    }

    /// The new place of `span`, when the facts hold both its ends.
    pub fn span(&self, span: Span) -> Option<Span> {
        Some(Span {
            start: self.offset(span.start)?,
            end: self.offset(span.end)?,
        })
    }
}

/// How the places `old` holds in `file` went to those `new` holds, when the two are equal but
/// for them: every other token equal, every place in another file at the same offsets. Both are
/// facts of `file`.
pub fn relocation<T: Serialize + ?Sized>(file: &Path, old: &T, new: &T) -> Option<Relocation> {
    let mut relocating = Relocating::new(file);
    relocating.part(old, new)?;
    relocating.finish()
}

/// A [`relocation`] of two values made part by part. The tokens of a value can take far more
/// memory than the value, whose parts may share what they hold: only those of one part are
/// written at a time.
pub struct Relocating<'f> {
    file: &'f Path,
    pairs: Vec<(u32, u32)>,
}

impl<'f> Relocating<'f> {
    pub fn new(file: &'f Path) -> Self {
        Self {
            file,
            pairs: Vec::new(),
        }
    }

    /// `old` and `new`, parts of facts of the file, equal but for the places they hold in it:
    /// where those went. `None` when they differ in anything else.
    pub fn part<T: Serialize + ?Sized>(&mut self, old: &T, new: &T) -> Option<()> {
        let (old, new) = (Tokens::of(old, None)?, Tokens::of(new, None)?);
        let (old_files, new_files) = (old.files(), new.files());
        let file = self.file;
        let pairs = &mut self.pairs;
        let same = (old.toks.iter().zip(&new.toks)).all(|pair| match pair {
            (Tok::Span(a), Tok::Span(b)) => {
                let in_file = old_files[a.frame].unwrap_or(file);
                if in_file != new_files[b.frame].unwrap_or(file) {
                    false
                } else if in_file == file {
                    pairs.extend([(a.span.start, b.span.start), (a.span.end, b.span.end)]);
                    true
                } else {
                    a.span == b.span
                }
            }
            (a, b) => a == b,
        });
        (same && old.toks.len() == new.toks.len()).then_some(())
    }

    /// Each item of `old` and `new` as a [`Self::part`]: they hold as many.
    pub fn items<T: Serialize>(&mut self, old: &[T], new: &[T]) -> Option<()> {
        (old.len() == new.len()).then_some(())?;
        (old.iter().zip(new)).try_for_each(|(old, new)| self.part(old, new))
    }

    /// Each entry of `old` and `new`, with its key, as a [`Self::part`], in the order of the
    /// keys: they have the same keys.
    pub fn entries<K, V, S>(&mut self, old: &HashMap<K, V, S>, new: &HashMap<K, V, S>) -> Option<()>
    where
        K: Ord + Hash + Serialize,
        V: Serialize,
        S: BuildHasher,
    {
        (old.len() == new.len()).then_some(())?;
        let mut keys: Vec<&K> = new.keys().collect();
        keys.sort_unstable();
        keys.into_iter()
            .try_for_each(|k| self.part(&(k, old.get(k)?), &(k, &new[k])))
    }

    /// Where the places went in all the parts: none when an old offset went to two new ones,
    /// or the new ones are not in the order of the old ones.
    pub fn finish(self) -> Option<Relocation> {
        Relocation::pairing(self.pairs)
    }
}

/// The places `value`, a fact of the file at `root`, holds in that file, in the order it holds
/// them. The value is written keeping those alone ([`Writer::only_in`]): its other tokens are
/// never all in memory.
pub fn places<T: Serialize + ?Sized>(value: &T, root: &Path) -> Option<Vec<Span>> {
    let mut writer = Writer::new(None, Some(root));
    value.serialize(&mut writer).ok()?;
    let own = writer.toks.iter().filter_map(Tok::place);
    Some(own.map(|place| place.span).collect())
}

/// Values moved one after another as one edit moved the places of a file. The facts several of
/// them share ([`crate::Reached`]) are moved once, and they share them again.
pub struct Moving<'r> {
    file: &'r Path,
    relocation: &'r Relocation,
    shared: Numbered,
}

impl<'r> Moving<'r> {
    pub fn new(file: &'r Path, relocation: &'r Relocation) -> Self {
        Self {
            file,
            relocation,
            shared: Numbered::default(),
        }
    }

    /// `value`, a fact of the file at `root`, with its places moved: `Some(None)` when none
    /// moved, `None` when it holds an offset of the file that the relocation does not. The batch
    /// ends there, as its later values could hold facts by numbers that were not read.
    pub fn relocated<T>(&mut self, value: &T, root: &Path) -> Option<Option<T>>
    where
        T: Serialize + DeserializeOwned + PartialEq,
    {
        let mut tokens = self.shared.during(|| Tokens::of(value, None))?;
        let in_file: Vec<bool> = (tokens.files().into_iter())
            .map(|f| f.unwrap_or(root) == self.file)
            .collect();
        for tok in &mut tokens.toks {
            if let Tok::Span(p) = tok
                && in_file[p.frame]
            {
                p.span = self.relocation.span(p.span)?;
            }
        }
        // Read where nothing moved too: later values hold what it does by the numbers. Unmoved, it
        // stays itself, as a copy holds hops of its own.
        let moved = self.shared.during(|| tokens.read::<T>())?;
        Some((moved != *value).then_some(moved))
    }
}

/// `value` with the offsets of every place it holds moved by `by` (any file's).
#[cfg(test)]
pub(crate) fn shifted<T: Serialize + DeserializeOwned>(value: &T, by: u32) -> Option<T> {
    Tokens::of(value, Some(&|offset| offset + by))?.read()
}

/// One step of a value as [`Tokens`] writes it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Tok {
    /// A sequence, a tuple, or a tuple struct, its items up to the [`Tok::Close`].
    Seq,
    /// A map, its keys and values up to the [`Tok::Close`].
    Map,
    /// A struct, its [`Tok::Field`]s each followed by the value, up to the [`Tok::Close`].
    Struct,
    Close,
    Field(&'static str),
    /// An enum's variant, followed by [`Tok::Unit`] or its value.
    Variant(&'static str),
    Some,
    None,
    Unit,
    Bool(bool),
    Int(i64),
    Uint(u64),
    Float(u64),
    Char(char),
    Str(Box<str>),
    Bytes(Box<[u8]>),
    Span(Placed),
}

impl Tok {
    /// The place the token is, when it is a span.
    fn place(&self) -> Option<Placed> {
        match self {
            Tok::Span(place) => Some(*place),
            _ => None,
        }
    }
}

/// A [`Span`] token, with the struct it was written in (which tells its file). Tokens compare
/// by the span alone.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Placed {
    span: Span,
    /// The index of the struct in [`Tokens::frames`].
    frame: usize,
}

impl PartialEq for Placed {
    fn eq(&self, other: &Self) -> bool {
        self.span == other.span
    }
}

impl Eq for Placed {}

impl PartialOrd for Placed {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Placed {
    fn cmp(&self, other: &Self) -> Ordering {
        self.span.cmp(&other.span)
    }
}

/// A struct written as tokens: the struct it is in (the value itself for the first), and the
/// path its `path` field names.
struct Frame {
    parent: usize,
    path: Option<Box<str>>,
}

/// A value written as tokens.
pub(crate) struct Tokens {
    pub(crate) toks: Vec<Tok>,
    frames: Vec<Frame>,
}

/// Why a value cannot be written as tokens or read back from them.
#[derive(Debug)]
pub(crate) struct Refused;

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the value cannot be written as tokens or read from them")
    }
}

impl std::error::Error for Refused {}

impl ser::Error for Refused {
    fn custom<T: std::fmt::Display>(_: T) -> Self {
        Self
    }
}

impl de::Error for Refused {
    fn custom<T: std::fmt::Display>(_: T) -> Self {
        Self
    }
}

type Done = Result<(), Refused>;

impl Tokens {
    /// `value` as tokens, every span's offsets passed through `at` when given; `None` when its
    /// `Serialize` refuses.
    pub(crate) fn of<T: Serialize + ?Sized>(
        value: &T,
        at: Option<&dyn Fn(u32) -> u32>,
    ) -> Option<Self> {
        let mut writer = Writer::new(at, None);
        value.serialize(&mut writer).ok()?;
        Some(Self {
            toks: writer.toks,
            frames: writer.frames,
        })
    }

    /// The file of the spans written in each frame, `None` for the file the value is of.
    fn files(&self) -> Vec<Option<&Path>> {
        let mut out: Vec<Option<&Path>> = Vec::with_capacity(self.frames.len());
        for frame in &self.frames {
            let inherited = out.get(frame.parent).copied().flatten();
            out.push(frame.path.as_deref().map(Path::new).or(inherited));
        }
        out
    }

    /// The value the tokens were written from (with what changed in them since), when they
    /// read as one.
    pub(crate) fn read<T: DeserializeOwned>(self) -> Option<T> {
        let mut reader = Reader {
            toks: self.toks.into_iter().peekable(),
        };
        let value = T::deserialize(&mut reader).ok()?;
        reader.toks.next().is_none().then_some(value)
    }
}

struct Writer<'m> {
    toks: Vec<Tok>,
    frames: Vec<Frame>,
    /// The frames of the structs being written, innermost last.
    open: Vec<usize>,
    at: Option<&'m dyn Fn(u32) -> u32>,
    /// The file whose places alone are kept ([`places`]), when given.
    only_in: Option<&'m Path>,
    /// Whether the tokens written now are kept: always, but where only the places are kept, the
    /// ones they are read from alone (a span's offsets, the path a struct names).
    reading: bool,
}

impl<'m> Writer<'m> {
    fn new(at: Option<&'m dyn Fn(u32) -> u32>, only_in: Option<&'m Path>) -> Self {
        Self {
            toks: Vec::new(),
            frames: vec![Frame {
                parent: 0,
                path: None,
            }],
            open: vec![0],
            at,
            only_in,
            reading: only_in.is_none(),
        }
    }

    /// Of the compound written from `from`, the places in [`Self::only_in`] alone. Those of a
    /// struct (its frame `frame`) are now known to be in the file it names, and its frame goes:
    /// they are in the struct around it when it names none, kept when it names that file, and
    /// dropped when it names another.
    fn keep_places(&mut self, from: usize, frame: Option<usize>) {
        let settled = frame.map(|frame| {
            self.open.pop();
            let around = self.open.last().copied().unwrap_or_default();
            let named = self.frames.pop().and_then(|f| f.path);
            let to = match named {
                None => Some(around),
                Some(path) => (self.only_in == Some(Path::new(&*path))).then_some(0),
            };
            (frame, to)
        });
        let mut kept = from;
        for i in from..self.toks.len() {
            let Some(mut place) = self.toks[i].place() else {
                continue;
            };
            if let Some((frame, to)) = settled
                && place.frame == frame
            {
                let Some(to) = to else {
                    continue;
                };
                place.frame = to;
            }
            self.toks[kept] = Tok::Span(place);
            kept += 1;
        }
        self.toks.truncate(kept);
    }

    fn push(&mut self, tok: Tok) -> Done {
        self.keep(tok);
        Ok(())
    }

    /// Write `tok` when the tokens written now are kept ([`Self::reading`]).
    fn keep(&mut self, tok: Tok) {
        if self.reading {
            self.toks.push(tok);
        }
    }

    fn open(&mut self, kind: Kind) -> Compound<'_, 'm> {
        let from = self.toks.len();
        let reading = self.reading;
        let frame = match kind {
            Kind::Seq => {
                self.keep(Tok::Seq);
                None
            }
            Kind::Map => {
                self.keep(Tok::Map);
                None
            }
            Kind::Struct => {
                self.keep(Tok::Struct);
                let parent = self.open.last().copied().unwrap_or_default();
                self.frames.push(Frame { parent, path: None });
                self.open.push(self.frames.len() - 1);
                Some(self.frames.len() - 1)
            }
            Kind::Span => {
                self.reading = true;
                None
            }
        };
        Compound {
            writer: self,
            kind,
            from,
            frame,
            entries: Vec::new(),
            reading,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Seq,
    Map,
    Struct,
    /// A [`Span`]: its two fields become one token.
    Span,
}

/// A compound value being written: where its tokens start, its frame (a struct's), and the
/// token each entry starts at (a map's).
struct Compound<'a, 'm> {
    writer: &'a mut Writer<'m>,
    kind: Kind,
    from: usize,
    frame: Option<usize>,
    entries: Vec<usize>,
    /// Whether the writer kept the tokens written before the compound.
    reading: bool,
}

impl Compound<'_, '_> {
    fn element<T: Serialize + ?Sized>(&mut self, value: &T) -> Done {
        value.serialize(&mut *self.writer)
    }

    fn field<T: Serialize + ?Sized>(&mut self, key: &'static str, value: &T) -> Done {
        self.writer.keep(Tok::Field(key));
        let at = self.writer.toks.len();
        let names = self.frame.is_some() && key == "path";
        let reading = self.writer.reading;
        self.writer.reading |= names;
        self.element(value)?;
        self.writer.reading = reading;
        if let (Some(frame), "path", [Tok::Str(path)]) = (self.frame, key, &self.writer.toks[at..])
        {
            self.writer.frames[frame].path = Some(path.clone());
        }
        Ok(())
    }

    fn close(self) -> Done {
        let w = self.writer;
        match self.kind {
            Kind::Span => {
                let span = match &w.toks[self.from..] {
                    [
                        Tok::Field("start"),
                        Tok::Uint(s),
                        Tok::Field("end"),
                        Tok::Uint(e),
                    ] => Span {
                        start: offset(*s, w.at)?,
                        end: offset(*e, w.at)?,
                    },
                    _ => return Err(Refused),
                };
                w.toks.truncate(self.from);
                w.reading = self.reading;
                let frame = w.open.last().copied().unwrap_or_default();
                w.toks.push(Tok::Span(Placed { span, frame }));
                Ok(())
            }
            Kind::Seq | Kind::Map | Kind::Struct if w.only_in.is_some() => {
                w.keep_places(self.from, self.frame);
                Ok(())
            }
            Kind::Map => {
                // A hash map writes its entries in the order of its buckets: sorted, two equal
                // maps write the same tokens.
                if let Some(&first) = self.entries.first() {
                    let tail = w.toks.split_off(first);
                    let ends = (self.entries.iter().skip(1).map(|e| e - first)).chain([tail.len()]);
                    let mut from = 0;
                    let mut entries: Vec<&[Tok]> = Vec::with_capacity(self.entries.len());
                    for end in ends {
                        entries.push(&tail[from..end]);
                        from = end;
                    }
                    entries.sort();
                    w.toks.extend(entries.concat());
                }
                w.push(Tok::Close)
            }
            Kind::Struct => {
                w.open.pop();
                w.push(Tok::Close)
            }
            Kind::Seq => w.push(Tok::Close),
        }
    }
}

/// A span's offset, as `at` gives it.
fn offset(written: u64, at: Option<&dyn Fn(u32) -> u32>) -> Result<u32, Refused> {
    let offset = u32::try_from(written).map_err(|_| Refused)?;
    Ok(at.map_or(offset, |at| at(offset)))
}

impl<'a, 'm> ser::Serializer for &'a mut Writer<'m> {
    type Ok = ();
    type Error = Refused;
    type SerializeSeq = Compound<'a, 'm>;
    type SerializeTuple = Compound<'a, 'm>;
    type SerializeTupleStruct = Compound<'a, 'm>;
    type SerializeTupleVariant = Compound<'a, 'm>;
    type SerializeMap = Compound<'a, 'm>;
    type SerializeStruct = Compound<'a, 'm>;
    type SerializeStructVariant = Compound<'a, 'm>;

    fn serialize_bool(self, v: bool) -> Done {
        self.push(Tok::Bool(v))
    }
    fn serialize_i8(self, v: i8) -> Done {
        self.push(Tok::Int(v.into()))
    }
    fn serialize_i16(self, v: i16) -> Done {
        self.push(Tok::Int(v.into()))
    }
    fn serialize_i32(self, v: i32) -> Done {
        self.push(Tok::Int(v.into()))
    }
    fn serialize_i64(self, v: i64) -> Done {
        self.push(Tok::Int(v))
    }
    fn serialize_u8(self, v: u8) -> Done {
        self.push(Tok::Uint(v.into()))
    }
    fn serialize_u16(self, v: u16) -> Done {
        self.push(Tok::Uint(v.into()))
    }
    fn serialize_u32(self, v: u32) -> Done {
        self.push(Tok::Uint(v.into()))
    }
    fn serialize_u64(self, v: u64) -> Done {
        self.push(Tok::Uint(v))
    }
    fn serialize_f32(self, v: f32) -> Done {
        self.push(Tok::Float(f64::from(v).to_bits()))
    }
    fn serialize_f64(self, v: f64) -> Done {
        self.push(Tok::Float(v.to_bits()))
    }
    fn serialize_char(self, v: char) -> Done {
        self.push(Tok::Char(v))
    }
    fn serialize_str(self, v: &str) -> Done {
        if !self.reading {
            return Ok(());
        }
        self.push(Tok::Str(v.into()))
    }
    fn serialize_bytes(self, v: &[u8]) -> Done {
        if !self.reading {
            return Ok(());
        }
        self.push(Tok::Bytes(v.into()))
    }
    fn serialize_none(self) -> Done {
        self.push(Tok::None)
    }
    fn serialize_some<T: Serialize + ?Sized>(self, value: &T) -> Done {
        self.keep(Tok::Some);
        value.serialize(self)
    }
    fn serialize_unit(self) -> Done {
        self.push(Tok::Unit)
    }
    fn serialize_unit_struct(self, _: &'static str) -> Done {
        self.push(Tok::Unit)
    }
    fn serialize_unit_variant(self, _: &'static str, _: u32, variant: &'static str) -> Done {
        self.keep(Tok::Variant(variant));
        self.push(Tok::Unit)
    }
    fn serialize_newtype_struct<T: Serialize + ?Sized>(self, _: &'static str, value: &T) -> Done {
        value.serialize(self)
    }
    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
        value: &T,
    ) -> Done {
        self.keep(Tok::Variant(variant));
        value.serialize(self)
    }
    fn serialize_seq(self, _: Option<usize>) -> Result<Compound<'a, 'm>, Refused> {
        Ok(self.open(Kind::Seq))
    }
    fn serialize_tuple(self, _: usize) -> Result<Compound<'a, 'm>, Refused> {
        Ok(self.open(Kind::Seq))
    }
    fn serialize_tuple_struct(
        self,
        _: &'static str,
        _: usize,
    ) -> Result<Compound<'a, 'm>, Refused> {
        Ok(self.open(Kind::Seq))
    }
    fn serialize_tuple_variant(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
        _: usize,
    ) -> Result<Compound<'a, 'm>, Refused> {
        self.keep(Tok::Variant(variant));
        Ok(self.open(Kind::Seq))
    }
    fn serialize_map(self, _: Option<usize>) -> Result<Compound<'a, 'm>, Refused> {
        Ok(self.open(Kind::Map))
    }
    fn serialize_struct(self, name: &'static str, _: usize) -> Result<Compound<'a, 'm>, Refused> {
        Ok(self.open(if name == "Span" {
            Kind::Span
        } else {
            Kind::Struct
        }))
    }
    fn serialize_struct_variant(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
        _: usize,
    ) -> Result<Compound<'a, 'm>, Refused> {
        self.keep(Tok::Variant(variant));
        Ok(self.open(Kind::Struct))
    }
}

impl ser::SerializeSeq for Compound<'_, '_> {
    type Ok = ();
    type Error = Refused;
    fn serialize_element<T: Serialize + ?Sized>(&mut self, value: &T) -> Done {
        self.element(value)
    }
    fn end(self) -> Done {
        self.close()
    }
}

impl ser::SerializeTuple for Compound<'_, '_> {
    type Ok = ();
    type Error = Refused;
    fn serialize_element<T: Serialize + ?Sized>(&mut self, value: &T) -> Done {
        self.element(value)
    }
    fn end(self) -> Done {
        self.close()
    }
}

impl ser::SerializeTupleStruct for Compound<'_, '_> {
    type Ok = ();
    type Error = Refused;
    fn serialize_field<T: Serialize + ?Sized>(&mut self, value: &T) -> Done {
        self.element(value)
    }
    fn end(self) -> Done {
        self.close()
    }
}

impl ser::SerializeTupleVariant for Compound<'_, '_> {
    type Ok = ();
    type Error = Refused;
    fn serialize_field<T: Serialize + ?Sized>(&mut self, value: &T) -> Done {
        self.element(value)
    }
    fn end(self) -> Done {
        self.close()
    }
}

impl ser::SerializeMap for Compound<'_, '_> {
    type Ok = ();
    type Error = Refused;
    fn serialize_key<T: Serialize + ?Sized>(&mut self, key: &T) -> Done {
        if self.writer.reading {
            self.entries.push(self.writer.toks.len());
        }
        self.element(key)
    }
    fn serialize_value<T: Serialize + ?Sized>(&mut self, value: &T) -> Done {
        self.element(value)
    }
    fn end(self) -> Done {
        self.close()
    }
}

impl ser::SerializeStruct for Compound<'_, '_> {
    type Ok = ();
    type Error = Refused;
    fn serialize_field<T: Serialize + ?Sized>(&mut self, key: &'static str, value: &T) -> Done {
        self.field(key, value)
    }
    fn end(self) -> Done {
        self.close()
    }
}

impl ser::SerializeStructVariant for Compound<'_, '_> {
    type Ok = ();
    type Error = Refused;
    fn serialize_field<T: Serialize + ?Sized>(&mut self, key: &'static str, value: &T) -> Done {
        self.field(key, value)
    }
    fn end(self) -> Done {
        self.close()
    }
}

/// Tokens read back as the value they were written from: a struct as a map of its field names,
/// an enum as its variant's name, alone for a unit variant, else as the key of a one-entry map
/// (what a self-describing format gives a value read before its type is known).
struct Reader {
    toks: std::iter::Peekable<std::vec::IntoIter<Tok>>,
}

impl Reader {
    fn next(&mut self) -> Result<Tok, Refused> {
        self.toks.next().ok_or(Refused)
    }

    fn expect(&mut self, tok: &Tok) -> Done {
        (self.next()? == *tok).then_some(()).ok_or(Refused)
    }

    /// Whether the compound value being read has no item left.
    fn at_close(&mut self) -> bool {
        self.toks.peek() == Some(&Tok::Close)
    }

    /// A compound value read by `visit`, then its [`Tok::Close`].
    fn compound<T>(
        &mut self,
        visit: impl FnOnce(&mut Self) -> Result<T, Refused>,
    ) -> Result<T, Refused> {
        let value = visit(self)?;
        self.expect(&Tok::Close)?;
        Ok(value)
    }
}

impl<'de> de::Deserializer<'de> for &mut Reader {
    type Error = Refused;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Refused> {
        match self.next()? {
            Tok::Bool(v) => visitor.visit_bool(v),
            Tok::Int(v) => visitor.visit_i64(v),
            Tok::Uint(v) => visitor.visit_u64(v),
            Tok::Float(bits) => visitor.visit_f64(f64::from_bits(bits)),
            Tok::Char(v) => visitor.visit_char(v),
            Tok::Str(v) => visitor.visit_string(v.into_string()),
            Tok::Bytes(v) => visitor.visit_byte_buf(v.into_vec()),
            Tok::None => visitor.visit_none(),
            Tok::Some => visitor.visit_some(self),
            Tok::Unit => visitor.visit_unit(),
            Tok::Seq => self.compound(|r| visitor.visit_seq(Items(r))),
            Tok::Map => self.compound(|r| visitor.visit_map(Entries(r))),
            Tok::Struct => self.compound(|r| visitor.visit_map(Fields(r))),
            Tok::Variant(name) if self.toks.next_if_eq(&Tok::Unit).is_some() => {
                visitor.visit_str(name)
            }
            Tok::Variant(name) => visitor.visit_map(Held {
                reader: self,
                name: Some(name),
            }),
            Tok::Span(p) => {
                let mut ends = de::value::SeqDeserializer::<_, Refused>::new(
                    [p.span.start, p.span.end].into_iter(),
                );
                let span = visitor.visit_seq(&mut ends)?;
                ends.end()?;
                Ok(span)
            }
            Tok::Close | Tok::Field(_) => Err(Refused),
        }
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        _: &'static str,
        visitor: V,
    ) -> Result<V::Value, Refused> {
        visitor.visit_newtype_struct(self)
    }

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        _: &'static str,
        _: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Refused> {
        match self.next()? {
            Tok::Variant(name) => visitor.visit_enum(Variant { reader: self, name }),
            _ => Err(Refused),
        }
    }

    serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string bytes byte_buf
        option unit unit_struct seq tuple tuple_struct map struct identifier ignored_any
    }
}

/// The items of a sequence.
struct Items<'r>(&'r mut Reader);

impl<'de> de::SeqAccess<'de> for Items<'_> {
    type Error = Refused;
    fn next_element_seed<S: de::DeserializeSeed<'de>>(
        &mut self,
        seed: S,
    ) -> Result<Option<S::Value>, Refused> {
        if self.0.at_close() {
            return Ok(None);
        }
        seed.deserialize(&mut *self.0).map(Some)
    }
}

/// The entries of a map.
struct Entries<'r>(&'r mut Reader);

impl<'de> de::MapAccess<'de> for Entries<'_> {
    type Error = Refused;
    fn next_key_seed<S: de::DeserializeSeed<'de>>(
        &mut self,
        seed: S,
    ) -> Result<Option<S::Value>, Refused> {
        if self.0.at_close() {
            return Ok(None);
        }
        seed.deserialize(&mut *self.0).map(Some)
    }
    fn next_value_seed<S: de::DeserializeSeed<'de>>(
        &mut self,
        seed: S,
    ) -> Result<S::Value, Refused> {
        seed.deserialize(&mut *self.0)
    }
}

/// The fields of a struct, by name.
struct Fields<'r>(&'r mut Reader);

impl<'de> de::MapAccess<'de> for Fields<'_> {
    type Error = Refused;
    fn next_key_seed<S: de::DeserializeSeed<'de>>(
        &mut self,
        seed: S,
    ) -> Result<Option<S::Value>, Refused> {
        if self.0.at_close() {
            return Ok(None);
        }
        match self.0.next()? {
            Tok::Field(name) => seed.deserialize(name.into_deserializer()).map(Some),
            _ => Err(Refused),
        }
    }
    fn next_value_seed<S: de::DeserializeSeed<'de>>(
        &mut self,
        seed: S,
    ) -> Result<S::Value, Refused> {
        seed.deserialize(&mut *self.0)
    }
}

/// A variant holding a value, read before its type is known: a map of one entry, the
/// variant's name to its value.
struct Held<'r> {
    reader: &'r mut Reader,
    name: Option<&'static str>,
}

impl<'de> de::MapAccess<'de> for Held<'_> {
    type Error = Refused;
    fn next_key_seed<S: de::DeserializeSeed<'de>>(
        &mut self,
        seed: S,
    ) -> Result<Option<S::Value>, Refused> {
        (self.name.take())
            .map(|name| seed.deserialize(name.into_deserializer()))
            .transpose()
    }
    fn next_value_seed<S: de::DeserializeSeed<'de>>(
        &mut self,
        seed: S,
    ) -> Result<S::Value, Refused> {
        seed.deserialize(&mut *self.reader)
    }
}

/// An enum's variant and the value it holds.
struct Variant<'r> {
    reader: &'r mut Reader,
    name: &'static str,
}

impl<'de, 'r> de::EnumAccess<'de> for Variant<'r> {
    type Error = Refused;
    type Variant = &'r mut Reader;
    fn variant_seed<S: de::DeserializeSeed<'de>>(
        self,
        seed: S,
    ) -> Result<(S::Value, &'r mut Reader), Refused> {
        let variant = seed.deserialize(self.name.into_deserializer())?;
        Ok((variant, self.reader))
    }
}

impl<'de> de::VariantAccess<'de> for &mut Reader {
    type Error = Refused;
    fn unit_variant(self) -> Done {
        self.expect(&Tok::Unit)
    }
    fn newtype_variant_seed<S: de::DeserializeSeed<'de>>(
        self,
        seed: S,
    ) -> Result<S::Value, Refused> {
        seed.deserialize(self)
    }
    fn tuple_variant<V: Visitor<'de>>(self, _: usize, visitor: V) -> Result<V::Value, Refused> {
        de::Deserializer::deserialize_any(self, visitor)
    }
    fn struct_variant<V: Visitor<'de>>(
        self,
        _: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Refused> {
        de::Deserializer::deserialize_any(self, visitor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustc_hash::FxHashMap;
    use serde::{Deserialize, Serialize, Serializer};
    use std::path::PathBuf;

    const FILE: &str = "m.py";

    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    enum Shape {
        Unit,
        Newtype(u8),
        Tuple(i8, i16),
        Struct { x: i32 },
    }

    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct Marker;

    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct Wrapped(i64);

    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct Pair(u16, u32);

    /// Text written as bytes.
    #[derive(Debug, PartialEq, Deserialize)]
    struct Bytes(String);

    impl Serialize for Bytes {
        fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
            s.serialize_bytes(self.0.as_bytes())
        }
    }

    /// A place in the file `path` names, behind a struct of its own and before the path.
    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct Hop {
        call: Call,
        path: PathBuf,
    }

    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct Call {
        span: Span,
    }

    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct Every {
        flag: bool,
        small: (i8, i16, i32, i64),
        unsigned: (u8, u16, u32, u64),
        float: (f32, f64),
        text: (char, String, Bytes),
        options: (Option<u8>, Option<u8>),
        units: ((), Marker, Wrapped, Pair),
        shapes: Vec<Shape>,
        table: FxHashMap<u8, u8>,
        own: Span,
        hops: Vec<Hop>,
    }

    /// The same value read before its type is known.
    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    #[serde(untagged)]
    enum Untagged {
        Every(Every),
    }

    fn span(at: u32) -> Span {
        Span {
            start: at,
            end: at + 2,
        }
    }

    fn hop(path: &str, at: u32) -> Hop {
        Hop {
            call: Call { span: span(at) },
            path: path.into(),
        }
    }

    fn every(own: u32, hops: Vec<Hop>) -> Every {
        Every {
            flag: true,
            small: (-1, -2, -3, -4),
            unsigned: (1, 2, 3, 4),
            float: (0.5, 0.25),
            text: ('c', "s".into(), Bytes("b".into())),
            options: (Some(1), None),
            units: ((), Marker, Wrapped(7), Pair(8, 9)),
            shapes: vec![
                Shape::Unit,
                Shape::Newtype(1),
                Shape::Tuple(2, 3),
                Shape::Struct { x: 4 },
            ],
            table: [(1, 2), (3, 4), (5, 6)].into_iter().collect(),
            own: span(own),
            hops,
        }
    }

    fn tokens<T: Serialize>(value: &T) -> Tokens {
        Tokens::of(value, None).unwrap()
    }

    #[test]
    fn values_read_back_from_their_tokens() {
        let value = || every(10, vec![hop(FILE, 20), hop("other.py", 5)]);
        assert_eq!(tokens(&value()).read(), Some(value()));
        let untagged = || Untagged::Every(value());
        assert_eq!(tokens(&untagged()).read(), Some(untagged()));
        // Spans compare by their offsets alone.
        let (a, b) = (
            Placed {
                span: span(1),
                frame: 0,
            },
            Placed {
                span: span(1),
                frame: 3,
            },
        );
        assert_eq!(Tok::Span(a), Tok::Span(b));
        assert!(
            Tok::Span(a)
                < Tok::Span(Placed {
                    span: span(2),
                    frame: 0
                })
        );
    }

    #[test]
    fn a_relocation_pairs_the_places_in_the_file_and_keeps_the_others() {
        let file = Path::new(FILE);
        let old = every(10, vec![hop(FILE, 20), hop("other.py", 5)]);
        let new = every(13, vec![hop(FILE, 23), hop("other.py", 5)]);
        let moved = relocation(file, &old, &new).unwrap();
        assert_eq!(
            [10, 12, 20, 22, 5].map(|o| moved.offset(o)),
            [Some(13), Some(15), Some(23), Some(25), None]
        );
        let unlike = [
            // A place in another file moved.
            every(13, vec![hop(FILE, 23), hop("other.py", 6)]),
            // A place moved to another file.
            every(13, vec![hop("third.py", 23), hop("other.py", 5)]),
            // The places changed order: a definition moved past another.
            every(23, vec![hop(FILE, 13), hop("other.py", 5)]),
            // Two places became one.
            every(13, vec![hop(FILE, 13), hop("other.py", 5)]),
            // A place more.
            every(13, vec![hop(FILE, 23), hop("other.py", 5), hop(FILE, 30)]),
            // Another fact changed.
            Every {
                flag: false,
                ..every(13, vec![hop(FILE, 23), hop("other.py", 5)])
            },
        ];
        for new in &unlike {
            assert_eq!(relocation(file, &old, new), None, "{new:?}");
        }
    }

    #[test]
    fn a_fact_of_another_file_takes_the_new_places_of_the_file_only() {
        let file = Path::new(FILE);
        let moved = relocation(
            file,
            &every(10, vec![hop(FILE, 20)]),
            &every(13, vec![hop(FILE, 23)]),
        )
        .unwrap();
        let other = Path::new("other.py");
        let held = every(10, vec![hop(FILE, 20), hop("other.py", 20)]);
        assert_eq!(
            Moving::new(file, &moved).relocated(&held, other),
            Some(Some(every(10, vec![hop(FILE, 23), hop("other.py", 20)])))
        );
        let elsewhere = every(10, vec![hop("other.py", 20)]);
        assert_eq!(
            Moving::new(file, &moved).relocated(&elsewhere, other),
            Some(None)
        );
        let unplaced = every(10, vec![hop(FILE, 21)]);
        assert_eq!(Moving::new(file, &moved).relocated(&unplaced, other), None);
    }

    #[test]
    fn parts_pair_the_places_of_items_and_of_entries_by_key() {
        let file = Path::new(FILE);
        let map = |entries: &[(u8, u32)]| -> FxHashMap<u8, Span> {
            entries.iter().map(|&(k, at)| (k, span(at))).collect()
        };
        let mut relocating = Relocating::new(file);
        relocating.items(&[span(10)], &[span(13)]).unwrap();
        let (old, new) = (map(&[(1, 20), (2, 30)]), map(&[(2, 33), (1, 23)]));
        relocating.entries(&old, &new).unwrap();
        let whole = (span(10), span(20), span(30));
        let moved = (span(13), span(23), span(33));
        assert_eq!(relocating.finish(), relocation(file, &whole, &moved));
        let mut relocating = Relocating::new(file);
        assert_eq!(relocating.items(&[span(10)], &[span(10), span(20)]), None);
        let one = map(&[(1, 20)]);
        assert_eq!(relocating.entries(&one, &map(&[(1, 20), (2, 30)])), None);
        assert_eq!(relocating.entries(&one, &map(&[(2, 20)])), None);
    }

    #[test]
    fn the_places_of_a_value_are_the_ones_in_its_file() {
        let held = every(10, vec![hop(FILE, 20), hop("other.py", 30)]);
        assert_eq!(
            places(&held, Path::new(FILE)),
            Some(vec![span(10), span(20)])
        );
        assert_eq!(
            places(&held, Path::new("other.py")),
            Some(vec![span(10), span(30)])
        );
        assert_eq!(places(&Refuses, Path::new(FILE)), None);
    }

    struct Refuses;

    impl Serialize for Refuses {
        fn serialize<S: Serializer>(&self, _: S) -> Result<S::Ok, S::Error> {
            Err(ser::Error::custom("refused"))
        }
    }

    /// Structs named as a span that are none.
    #[derive(Serialize)]
    #[serde(rename = "Span")]
    struct Halfway {
        start: u64,
    }

    #[derive(Serialize)]
    #[serde(rename = "Span")]
    struct Wide {
        start: u64,
        end: u64,
    }

    #[test]
    fn values_that_cannot_be_written_or_read_are_refused() {
        assert!(Tokens::of(&Refuses, None).is_none());
        assert!(Tokens::of(&Halfway { start: 1 }, None).is_none());
        let wide = Wide {
            start: u64::MAX,
            end: 0,
        };
        assert!(Tokens::of(&wide, None).is_none());
        assert_eq!(relocation(Path::new(FILE), &Refuses, &Refuses), None);
        assert_eq!(
            Refused.to_string(),
            "the value cannot be written as tokens or read from them"
        );
        let read = |toks: Vec<Tok>| {
            Tokens {
                toks,
                frames: Vec::new(),
            }
            .read::<Shape>()
        };
        let unreadable = [
            Vec::new(),
            vec![Tok::Close],
            vec![Tok::Variant("Unit"), Tok::Uint(1)],
            vec![Tok::Variant("Circle"), Tok::Unit],
            vec![Tok::Variant("Unit"), Tok::Unit, Tok::Unit],
            vec![Tok::Variant("Newtype"), Tok::Field("x")],
            vec![Tok::Variant("Struct"), Tok::Struct, Tok::Uint(1)],
            vec![
                Tok::Variant("Tuple"),
                Tok::Seq,
                Tok::Int(1),
                Tok::Int(2),
                Tok::Int(3),
            ],
        ];
        for toks in unreadable {
            assert_eq!(read(toks.clone()), None, "{toks:?}");
        }
    }

    #[test]
    fn span_tokens_compare_by_the_span_alone() {
        let placed = |at, frame| Placed {
            span: span(at),
            frame,
        };
        assert_eq!(placed(1, 0), placed(1, 2));
        assert_eq!(
            placed(1, 0).partial_cmp(&placed(1, 2)),
            Some(Ordering::Equal)
        );
        assert!(placed(1, 2) < placed(2, 0));
    }
}
