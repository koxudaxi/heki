//! The writes of the library calls that replace an attribute or an item of another object
//! (`[[patches]]`, [`Patch`]): `monkeypatch.setattr(obj, "run", f)` writes `obj.run` as
//! `setattr(obj, "run", f)` does, `mock.patch("pkg.api.run")` writes the global `run` of
//! `pkg.api`, and `monkeypatch.setenv("K", v)` the entry `K` of `os.environ`. The one reading of
//! the rows, for the write sites of the contracts and for the types of what the call stores.

use crate::resolver::{ProjectDecls, Symbol};
use heki_kb::{Patch, PatchWrites};

/// The object holding what a patch call replaces: an argument, or the object a dotted string
/// names (the part before its last name).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Holder<A> {
    Arg(A),
    Dotted(String),
    /// A string heki cannot read, or one with no attribute part.
    Unknown,
}

/// The name of the attribute a patch call replaces.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Name<A> {
    Arg(A),
    Named(String),
    Unknown,
}

impl<A> Name<A> {
    /// The name when the call spells it as a constant of its own (a dotted string's last part).
    pub(crate) fn named(self) -> Option<String> {
        match self {
            Name::Named(name) => Some(name),
            _ => None,
        }
    }
}

/// One thing a patch call replaces.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PatchWrite<A> {
    /// The attribute `name` of `holder`, bound to `value` (`None`: an object of a class heki
    /// cannot name, such as the `MagicMock` a patch without `new` makes).
    Attr {
        holder: Holder<A>,
        name: Name<A>,
        value: Option<A>,
    },
    /// Items of the container `holder.name` holds or `holder` is, changed in place.
    Items { holder: Holder<A>, name: Name<A> },
}

fn argument<A: Copy>(args: &[A], at: Option<usize>) -> Option<A> {
    at.and_then(|i| args.get(i).copied())
}

/// The container and the key of the item a call of an item row replaces or deletes: an argument
/// (`monkeypatch.setitem(d, k, v)`), or the library container the row names
/// (`monkeypatch.setenv(k, v)` changes `os.environ`).
pub(crate) fn patch_item<A: Copy>(patch: &Patch, args: &[A]) -> Option<(ItemContainer<A>, A)> {
    (patch.writes == PatchWrites::Item).then_some(())?;
    let container = match &patch.container {
        Some(dotted) => ItemContainer::Library(dotted.clone()),
        None => ItemContainer::Arg(argument(args, patch.object)?),
    };
    Some((container, argument(args, patch.name)?))
}

/// The container whose item a call of an item row changes ([`patch_item`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ItemContainer<A> {
    Arg(A),
    /// A library container by its full dotted name (`os.environ`).
    Library(String),
}

/// What the call of `patch`'s callable with `args` and `kwargs` replaces. `string` tells whether
/// an argument is a string, with the constant it holds when heki can read it. A string target is the dotted spelling unless the object
/// spelling is complete: pytest reads `monkeypatch.setattr("a.b", f)` as a dotted target and
/// `monkeypatch.setattr("text", "upper", f)` as an attribute of a string.
pub(crate) fn patch_writes<A: Copy>(
    patch: &Patch,
    args: &[A],
    kwargs: &[(Option<&str>, A)],
    string: impl Fn(A) -> Option<Option<String>>,
) -> Vec<PatchWrite<A>> {
    let keyword = |name: Option<&str>| {
        let name = name?;
        (kwargs.iter()).find_map(|(k, v)| (*k == Some(name)).then_some(*v))
    };
    let at = |i: Option<usize>| argument(args, i);
    let value_of = |i: Option<usize>| at(i).or_else(|| keyword(patch.value_keyword.as_deref()));
    let object_spelling_complete = (patch.name.is_some() || patch.value.is_some())
        && patch.name.is_none_or(|i| i < args.len())
        && (patch.value.is_none_or(|i| i < args.len())
            || keyword(patch.value_keyword.as_deref()).is_some());
    let dotted = (patch.dotted.as_ref())
        .filter(|_| patch.object.is_none() || !object_spelling_complete)
        .and_then(|d| Some((d, *args.get(d.target)?)))
        .and_then(|(d, target)| match string(target) {
            Some(text) => Some((d, text)),
            // A value other than a string is the object of the other spelling.
            None => patch.object.is_none().then_some((d, None)),
        });
    let (holder, name, value) = if let Some((d, text)) = dotted {
        let value = value_of(d.value);
        match text {
            // `patch.multiple("pkg.api", run=f)` names the object holding the keywords' names.
            Some(text) if patch.writes == PatchWrites::Attributes => {
                (Holder::Dotted(text), Name::Unknown, value)
            }
            text => match text.as_deref().and_then(|text| text.rsplit_once('.')) {
                Some((holder, name)) => (
                    Holder::Dotted(holder.to_owned()),
                    Name::Named(name.to_owned()),
                    value,
                ),
                None => (Holder::Unknown, Name::Unknown, value),
            },
        }
    } else {
        // A target given by keyword (`mock.patch(target="pkg.api.run")`) is not tied either.
        (
            at(patch.object).map_or(Holder::Unknown, Holder::Arg),
            at(patch.name).map_or(Name::Unknown, Name::Arg),
            value_of(patch.value),
        )
    };
    match patch.writes {
        PatchWrites::Attribute => vec![PatchWrite::Attr {
            holder,
            name,
            value,
        }],
        PatchWrites::Attributes => (kwargs.iter())
            .filter(|(k, _)| k.is_none_or(|k| !patch.options.iter().any(|o| o == k)))
            .map(|(k, v)| PatchWrite::Attr {
                holder: holder.clone(),
                name: k.map_or(Name::Unknown, |k| Name::Named(k.to_owned())),
                value: Some(*v),
            })
            .collect(),
        PatchWrites::Item => Vec::new(),
        PatchWrites::Items => vec![PatchWrite::Items { holder, name }],
    }
}

/// What a dotted string's object part names, resolved as `unittest.mock` and pytest resolve
/// it: the longest prefix that is a module, then attributes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Named {
    /// A project module: its global is written.
    Module(String),
    /// A project class: its class attribute is written.
    Class(String),
    /// A name outside the project, by its dotted name.
    Outside(String),
    /// An object heki cannot name (an attribute of a function, an instance, a global).
    Unknown,
}

/// What the dotted name `text` names among the project's modules and classes.
pub(crate) fn named(project: &ProjectDecls, text: &str) -> Named {
    match project.symbol(text) {
        Symbol::Module => Named::Module(text.to_owned()),
        Symbol::Class(_) => Named::Class(project.canonical(text)),
        Symbol::External => Named::Outside(text.to_owned()),
        _ => Named::Unknown,
    }
}
