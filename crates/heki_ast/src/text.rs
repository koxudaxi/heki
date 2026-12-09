//! Text a report shows that names places of the source: their lines, their columns, and their
//! source text. A rule builds such text from [`Piece`]s, and the run renders it from the texts it
//! reads ([`Sources`]), so no report keeps a position or a piece of source text that an edit
//! could leave behind.

use crate::{LineIndex, Place};
use serde::{Deserialize, Serialize};
use std::path::Path;

/// One piece of a [`Text`].
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Piece {
    Lit(String),
    /// The 1-based line where the place starts.
    Line(Place),
    /// The source text of the place.
    Excerpt(Place),
    /// The source text of the place on one line: each run of whitespace one space.
    OneLine(Place),
}

/// The texts a run reads, by path.
pub trait Sources {
    /// Calls `read` with the text of `path` and its lines; not at all when the run cannot read
    /// it.
    fn read(&self, path: &Path, read: &mut dyn FnMut(&str, &LineIndex));

    /// The 1-based line and byte column of `offset` in `path`; `(0, 0)` when the run cannot
    /// read it.
    fn position(&self, path: &Path, offset: u32) -> (u32, u32) {
        let mut at = (0, 0);
        self.read(path, &mut |_, lines| at = lines.line_col(offset));
        at
    }
}

/// The text of one file as [`Sources`]: no other file can be read.
pub struct OneFile<'a> {
    pub path: &'a Path,
    pub text: &'a str,
    pub lines: &'a LineIndex,
}

impl Sources for OneFile<'_> {
    fn read(&self, path: &Path, read: &mut dyn FnMut(&str, &LineIndex)) {
        if path == self.path {
            read(self.text, self.lines);
        }
    }
}

impl Piece {
    fn render_into(&self, sources: &dyn Sources, out: &mut String) {
        use std::fmt::Write as _;
        match self {
            Self::Lit(text) => out.push_str(text),
            Self::Line(p) => _ = write!(out, "{}", sources.position(&p.path, p.span.start).0),
            Self::Excerpt(p) | Self::OneLine(p) => sources.read(&p.path, &mut |text, _| {
                let excerpt =
                    (text.get(p.span.start as usize..p.span.end as usize)).unwrap_or_default();
                if matches!(self, Self::OneLine(_)) {
                    out.push_str(&excerpt.split_whitespace().collect::<Vec<_>>().join(" "));
                } else {
                    out.push_str(excerpt);
                }
            }),
        }
    }
}

/// Text that may name places ([`Piece`]). Text naming none is plain and reads as it is. Text
/// naming some reads as [`Self::render`] last rendered it: the run renders a report's texts
/// before anything reads them.
#[derive(Debug, Clone, Default)]
pub struct Text(Inner);

#[derive(Debug, Clone)]
enum Inner {
    Plain(String),
    Placed {
        /// Adjacent literals joined, none empty, and at least one place.
        pieces: Vec<Piece>,
        rendered: Option<String>,
    },
}

impl Default for Inner {
    fn default() -> Self {
        Self::Plain(String::new())
    }
}

/// [`Text`] of the parts given, one after another, each a [`Piece`], a [`Text`], or a string:
/// `text![format!("(line "), line, ")"]`.
#[macro_export]
macro_rules! text {
    ($($part:expr),* $(,)?) => {{
        let mut text = $crate::text::Text::default();
        $(text.append($crate::text::Text::from($part));)*
        text
    }};
}

impl Text {
    /// Appends `piece`.
    pub fn push(&mut self, piece: Piece) {
        match (piece, &mut self.0) {
            (Piece::Lit(lit), _) => self.push_str(&lit),
            (piece, Inner::Plain(plain)) => {
                let mut pieces = Vec::with_capacity(3);
                if !plain.is_empty() {
                    pieces.push(Piece::Lit(std::mem::take(plain)));
                }
                pieces.push(piece);
                self.0 = Inner::Placed {
                    pieces,
                    rendered: None,
                };
            }
            (piece, Inner::Placed { pieces, rendered }) => {
                pieces.push(piece);
                *rendered = None;
            }
        }
    }

    /// Appends the literal `lit`.
    pub fn push_str(&mut self, lit: &str) {
        match &mut self.0 {
            Inner::Plain(plain) => plain.push_str(lit),
            _ if lit.is_empty() => {}
            Inner::Placed { pieces, rendered } => {
                match pieces.last_mut() {
                    Some(Piece::Lit(last)) => last.push_str(lit),
                    _ => pieces.push(Piece::Lit(lit.to_owned())),
                }
                if let Some(rendered) = rendered {
                    rendered.push_str(lit);
                }
            }
        }
    }

    /// Appends `text`. Two rendered texts make a rendered one.
    pub fn append(&mut self, text: Self) {
        match text.0 {
            Inner::Plain(plain) => self.push_str(&plain),
            Inner::Placed { pieces, rendered } => {
                let before = rendered.and_then(|after| Some(self.rendered()?.to_owned() + &after));
                pieces.into_iter().for_each(|p| self.push(p));
                if let Inner::Placed { rendered, .. } = &mut self.0 {
                    *rendered = before;
                }
            }
        }
    }

    /// Replaces the literal `suffix` the text ends with by `with`; `false`, and the text kept,
    /// when it does not end with it.
    pub fn replace_suffix(&mut self, suffix: &str, with: &str) -> bool {
        let last = match &mut self.0 {
            Inner::Plain(plain) => plain,
            Inner::Placed { pieces, .. } => match pieces.last_mut() {
                Some(Piece::Lit(last)) => last,
                _ => return false,
            },
        };
        if !last.ends_with(suffix) {
            return false;
        }
        last.truncate(last.len() - suffix.len());
        last.push_str(with);
        if let Inner::Placed { pieces, rendered } = &mut self.0 {
            if matches!(pieces.last(), Some(Piece::Lit(last)) if last.is_empty()) {
                pieces.pop();
            }
            if let Some(rendered) = rendered {
                rendered.truncate(rendered.len() - suffix.len());
                rendered.push_str(with);
            }
        }
        true
    }

    /// Renders the places of the text from `sources`.
    pub fn render(&mut self, sources: &dyn Sources) {
        if let Inner::Placed { pieces, rendered } = &mut self.0 {
            let mut out = String::new();
            for piece in pieces.iter() {
                piece.render_into(sources, &mut out);
            }
            *rendered = Some(out);
        }
    }

    /// The text as last rendered.
    ///
    /// # Panics
    ///
    /// When the text names places and was never rendered: a run renders a report before it
    /// reads it.
    pub fn as_str(&self) -> &str {
        self.rendered()
            .expect("a text naming places is rendered before it is read")
    }

    fn rendered(&self) -> Option<&str> {
        match &self.0 {
            Inner::Plain(plain) => Some(plain),
            Inner::Placed { rendered, .. } => rendered.as_deref(),
        }
    }

    /// The pieces of the text: one literal for plain text, none when it is empty.
    fn pieces(&self) -> Vec<Piece> {
        match &self.0 {
            Inner::Plain(plain) if plain.is_empty() => Vec::new(),
            Inner::Plain(plain) => vec![Piece::Lit(plain.clone())],
            Inner::Placed { pieces, .. } => pieces.clone(),
        }
    }
}

impl From<String> for Text {
    fn from(text: String) -> Self {
        Self(Inner::Plain(text))
    }
}

impl From<&str> for Text {
    fn from(text: &str) -> Self {
        Self(Inner::Plain(text.to_owned()))
    }
}

impl From<&String> for Text {
    fn from(text: &String) -> Self {
        Self(Inner::Plain(text.clone()))
    }
}

impl From<Piece> for Text {
    fn from(piece: Piece) -> Self {
        let mut text = Self::default();
        text.push(piece);
        text
    }
}

impl std::ops::Deref for Text {
    type Target = str;

    fn deref(&self) -> &str {
        self.as_str()
    }
}

/// Rendered texts are equal when they read the same, as two strings are. A text not rendered
/// yet is equal to another when their pieces are.
impl PartialEq for Text {
    fn eq(&self, other: &Self) -> bool {
        match (self.rendered(), other.rendered()) {
            (Some(a), Some(b)) => a == b,
            _ => self.pieces() == other.pieces(),
        }
    }
}

impl Eq for Text {}

impl PartialEq<str> for Text {
    fn eq(&self, other: &str) -> bool {
        self.as_str() == other
    }
}

impl PartialEq<&str> for Text {
    fn eq(&self, other: &&str) -> bool {
        self.as_str() == *other
    }
}

/// Reports write the text as rendered.
impl Serialize for Text {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

/// Text read back from a report is plain.
impl<'de> Deserialize<'de> for Text {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer).map(Self::from)
    }
}

/// [`Text`] as the cache keeps it: its pieces, and the text they rendered to when they were,
/// so that a report read back reads as it was written and its places can be rendered again.
pub mod stored {
    use super::{Inner, Piece, Text};
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    /// The form of a [`Text`] in the cache.
    #[derive(Serialize, Deserialize)]
    pub enum StoredText {
        Plain(String),
        Placed(Vec<Piece>, Option<String>),
    }

    fn stored(text: &Text) -> StoredText {
        match &text.0 {
            Inner::Plain(plain) => StoredText::Plain(plain.clone()),
            Inner::Placed { pieces, rendered } => {
                StoredText::Placed(pieces.clone(), rendered.clone())
            }
        }
    }

    fn restored(stored: StoredText) -> Text {
        match stored {
            StoredText::Plain(plain) => Text::from(plain),
            StoredText::Placed(pieces, rendered) => Text(Inner::Placed { pieces, rendered }),
        }
    }

    /// # Errors
    ///
    /// The serializer's.
    pub fn serialize<S: Serializer>(text: &Text, serializer: S) -> Result<S::Ok, S::Error> {
        stored(text).serialize(serializer)
    }

    /// # Errors
    ///
    /// The deserializer's.
    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Text, D::Error> {
        StoredText::deserialize(deserializer).map(restored)
    }

    /// An `Option` of [`Text`], as the cache keeps it.
    pub mod option {
        use super::{StoredText, Text, restored, stored};
        use serde::{Deserialize, Deserializer, Serialize, Serializer};

        /// # Errors
        ///
        /// The serializer's.
        pub fn serialize<S: Serializer>(
            text: &Option<Text>,
            serializer: S,
        ) -> Result<S::Ok, S::Error> {
            text.as_ref().map(stored).serialize(serializer)
        }

        /// # Errors
        ///
        /// The deserializer's.
        pub fn deserialize<'de, D: Deserializer<'de>>(
            deserializer: D,
        ) -> Result<Option<Text>, D::Error> {
            Ok(Option::<StoredText>::deserialize(deserializer)?.map(restored))
        }
    }
}
