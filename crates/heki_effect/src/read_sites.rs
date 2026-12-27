//! The reads of attributes a summary keeps for the contracts (`MUT203`, `MUT206`, `EFF201`).

use heki_ast::Span;
use heki_ir::small::SmallSet;
use serde::{Deserialize, Serialize};
use std::borrow::Cow;

/// The entries a read of an attribute may read of the mapping the attribute holds, by their
/// constant string keys: what a contract naming an entry (`Class.attr["key"]`) judges.
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntriesRead {
    /// Any entry: a use of the value reads it whole, looks up a key heki cannot tell, or hands
    /// it on. Also of an attribute no contract names an entry of ([`crate::Contracts::keyed_read`]).
    #[default]
    Any,
    /// The entries of these keys alone; none when the code only stores entries, or tests whether
    /// there is a value.
    Only(Box<SmallSet<String>>),
}

impl EntriesRead {
    pub(crate) fn none() -> Self {
        Self::Only(Box::default())
    }

    pub fn is_any(&self) -> bool {
        matches!(self, Self::Any)
    }

    /// The keys looked up; `None` when any entry may be read.
    pub fn keys(&self) -> Option<&SmallSet<String>> {
        match self {
            Self::Any => None,
            Self::Only(keys) => Some(keys),
        }
    }

    /// What the uses of a value read together; any where none is told apart.
    pub(crate) fn of<P>(uses: &[(P, Self)]) -> Self {
        let keys = uses.iter().map(|(_, read)| read.keys());
        match keys.collect::<Option<Vec<_>>>() {
            Some(keys) if !keys.is_empty() => {
                Self::Only(Box::new(keys.into_iter().flatten().cloned().collect()))
            }
            _ => Self::Any,
        }
    }
}

/// A read or a call heki cannot tie to a class (`MUT206`, `MUT207`): an attribute read, or a
/// method called, on an object of unknown class, named like a target of a `read-owners` or
/// `call-owners` contract with `unresolved = "report"`. A local fact, never propagated.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct UnresolvedAccessSite {
    /// The attribute read or the method called.
    pub name: String,
    pub access: Access,
    pub span: Span,
    /// Parameters of the accessing function the object is on every path (bit 0: `self`).
    pub obj_params: u64,
    /// The project protocol the object is typed with although its class is unknown: an
    /// instance of a protocol whose implementations heki cannot list, or a class object typed
    /// `type[P]`, whose class may be any implementation's. `allowed-protocols` allows the
    /// access when it names the protocol and the protocol declares the member.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub protocol: Option<String>,
    /// As [`TypedFieldReadSite::entries`]; any for a call.
    #[serde(default, skip_serializing_if = "EntriesRead::is_any")]
    pub entries: EntriesRead,
}

impl UnresolvedAccessSite {
    /// The read `kind` this access is when its object is an instance of `class`, which a caller
    /// hands, typed with a protocol declaring the attribute (`through_protocol`) or not.
    pub fn read_of(
        &self,
        class: &str,
        kind: ReadKind,
        through_protocol: bool,
    ) -> TypedFieldReadSite {
        TypedFieldReadSite {
            class_qualname: class.to_owned(),
            attr: self.name.clone(),
            kind,
            obj_params: self.obj_params,
            span: self.span,
            through_protocol,
            class_object: false,
            implementer_class: false,
            candidate: false,
            entries: self.entries.clone(),
        }
    }
}

/// A read under a name heki cannot read (`EFF201` with `unresolved = "report"`):
/// `getattr(obj, name)`, `hasattr(obj, name)` or `object.__getattribute__(obj, name)` with a
/// computed name, a key of `obj.__dict__` or `vars(obj)` heki cannot read, or that mapping used
/// whole (anything but a read or write of a key, an `in` test, or iterating its keys). A local
/// fact, never propagated.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ComputedRead {
    /// A project class (fqn) the object may be an instance of, or the class object of, one read
    /// per class; `None`: an object of unknown class.
    pub class: Option<String>,
    pub kind: ReadKind,
    pub span: Span,
    /// Parameters of the reading function the object may be, as itself (bit 0: `self`).
    pub obj_params: u64,
}

/// What an [`UnresolvedAccessSite`] does with its name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Access {
    Read(ReadKind),
    /// `obj.name(...)`, also through a bound-method alias or `getattr(obj, "name")(...)`.
    Call,
}

/// Typed field read site for declarative Read Ownership (`MUT203`). A local fact: it is never
/// propagated to callers (the rule walks the reverse call graph instead), so every final
/// summary keeps exactly its own reads.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct TypedFieldReadSite {
    /// Fully qualified class name of the read object (`pkg.model.Reference`), or of the class a
    /// class object read through is (`Reference.KIND`, `cls.KIND`).
    pub class_qualname: String,
    pub attr: String,
    pub kind: ReadKind,
    /// Parameters of the reading function the read object may be, as itself (bit 0: `self`).
    pub obj_params: u64,
    pub span: Span,
    /// The read is one of a class implementing the project protocol the object is typed with,
    /// which declares the attribute: the read and call contracts judge it by the protocol
    /// ([`Self::counts_for_contracts`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub through_protocol: bool,
    /// The read is through a class object: it reads the class attribute, never a value an
    /// instance holds (a `cached_property` gives its descriptor there).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub class_object: bool,
    /// The class is the protocol `P` a class object read through is typed `type[P]` with
    /// (`type(h)` of an `h: P`): the object is one of the classes implementing `P`, not `P`
    /// itself, so the read is one of theirs, as one through an instance of `P` is.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub implementer_class: bool,
    /// The object is one candidate ([`resolver::Val::Open`]): it may be another one.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub candidate: bool,
    /// The entries read of the mapping the attribute holds.
    #[serde(default, skip_serializing_if = "EntriesRead::is_any")]
    pub entries: EntriesRead,
}

impl TypedFieldReadSite {
    /// Whether the read and call contracts count the read: one through a protocol declaring
    /// the attribute counts as the read of the protocol, not as one of each implementation (the
    /// contracts tie that read to a target's class when its family alone implements the
    /// protocol).
    pub fn counts_for_contracts(&self) -> bool {
        !self.through_protocol
    }

    /// How the read reads, in words, for the report of a target naming one entry when `of_entry`
    /// is set: a read of the whole value is one of an entry it may not read at all.
    pub fn describe(&self, of_entry: bool) -> Cow<'static, str> {
        match self.kind.describe() {
            kind if of_entry && self.entries.is_any() => {
                format!("{kind}, which may read any key").into()
            }
            kind => kind.into(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReadKind {
    /// `obj.attr`.
    DirectAttr,
    /// `getattr(obj, "attr"[, default])` / `object.__getattribute__(obj, "attr")` /
    /// `operator.attrgetter("attr")(obj)`.
    GetAttr,
    /// `hasattr(obj, "attr")`, which evaluates the attribute.
    HasAttr,
    /// `obj.__dict__["attr"]` / `obj.__dict__.get("attr")`.
    DictDirect,
}

impl ReadKind {
    /// The stable machine name, as the serialized form gives it.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::DirectAttr => "direct_attr",
            Self::GetAttr => "get_attr",
            Self::HasAttr => "has_attr",
            Self::DictDirect => "dict_direct",
        }
    }

    /// The kind in words, for report messages.
    pub fn describe(self) -> &'static str {
        match self {
            Self::DirectAttr => "by attribute",
            Self::GetAttr => "with `getattr`",
            Self::HasAttr => "with `hasattr`",
            Self::DictDirect => "as a `__dict__` item",
        }
    }
}
