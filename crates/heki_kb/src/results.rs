//! What a call returns, as its catalog row says it: the text of `return_type` and of an
//! attribute's `type`. A plain text is a class. One with a type argument (`~0`) or an argument of
//! the call (`$cls()`) is read where the call is typed, which knows both.

#[cfg(test)]
pub(crate) mod mirror;

use super::{ArgCase, ArgFact, EcosystemEntry, EffectiveEcosystemKb};

impl EffectiveEcosystemKb {
    /// The name the catalog lists the class `name` by ([`EcosystemEntry::aliases`]).
    pub fn listed_class<'a>(&'a self, name: &'a str) -> &'a str {
        self.class_aliases.get(name).map_or(name, String::as_str)
    }
}

impl EcosystemEntry {
    /// The call returns the coroutine of an `async def` that hands back what the callable it is
    /// handed returns ([`Self::result_of`] without a future's `return_type`): what it does with
    /// that callable happens once the coroutine runs (`asyncio.to_thread(f)`), not at the call.
    pub fn returns_coroutine(&self) -> bool {
        self.result_of.is_some() && self.return_type.is_none()
    }

    /// The class of what the call returns, when the catalog names one: the container of a text
    /// with arguments, none for one that is an argument alone.
    pub fn return_type_in<'e>(&'e self, case: Option<&'e ArgCase>) -> Option<&'e str> {
        self.declared_return_in(case)
            .filter(|t| *t != SELF_RETURN_TYPE)
            .map(|t| split_items(awaited_text(t).unwrap_or(t)).0)
            .filter(|class| !depends_on_call(class))
    }

    /// The position and the keyword of the parameter `$name` of a dependent text names: one of
    /// [`Self::params`], or a position (`$0`).
    pub fn parameter<'n>(&self, name: &'n str) -> (Option<u8>, Option<&'n str>) {
        if let Ok(position) = name.parse() {
            return (Some(position), None);
        }
        let at = self.params.iter().position(|p| p == name);
        (at.and_then(|at| u8::try_from(at).ok()), Some(name))
    }

    /// The class of what a call passing `arg` (as for [`Self::case_for`]) returns: its
    /// case's or its own, or that of the file object a call opening a file returns.
    pub fn result_class(
        &self,
        mut arg: impl FnMut(Option<u8>, Option<&str>) -> Option<ArgFact>,
    ) -> Option<&str> {
        self.return_type_in(self.case_for(&mut arg))
            .or_else(|| Some(self.file_object.as_ref()?.class(arg)))
    }

    /// Whether the items of what the call returns are instances of its receiver's class
    /// ([`SELF_ITEMS_SUFFIX`]).
    pub fn returns_receiver_items_in(&self, case: Option<&ArgCase>) -> bool {
        self.declared_return_in(case)
            .is_some_and(|t| split_items(t).1 == RowItems::Receiver)
    }

    /// Whether the method returns an instance of its receiver's class ([`SELF_RETURN_TYPE`]).
    pub fn returns_receiver_in(&self, case: Option<&ArgCase>) -> bool {
        self.declared_return_in(case) == Some(SELF_RETURN_TYPE)
    }

    /// The text of what the call returns.
    pub fn declared_return_in<'e>(&'e self, case: Option<&'e ArgCase>) -> Option<&'e str> {
        case.and_then(|c| c.return_type.as_deref())
            .or(self.return_type.as_deref())
    }
}

/// The `return_type` of a method returning an instance of its receiver's class: a fluent
/// builder (`openai.OpenAI.with_options`) called on an instance of a project subclass returns
/// one of that subclass.
pub const SELF_RETURN_TYPE: &str = "Self";

/// What a `return_type` or an `[[attributes]]` `type` ends with when the items of the value are
/// instances of the receiver's class: `typing.Iterator[Self]` (`Path.iterdir`),
/// `typing.Sequence[Self]` (`Path.parents`).
pub const SELF_ITEMS_SUFFIX: &str = "[Self]";

/// What the items of the value a `return_type` or an attribute `type` names are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowItems<'a> {
    /// The row does not say.
    Untracked,
    /// Instances of the receiver's class ([`SELF_ITEMS_SUFFIX`]).
    Receiver,
    /// Instances of the class in the brackets (`builtins.tuple[builtins.str]`); only an
    /// attribute `type` names one.
    Of(&'a str),
}

impl<'a> RowItems<'a> {
    /// The class the row names for the items ([`RowItems::Of`]).
    pub fn named(self) -> Option<&'a str> {
        match self {
            Self::Of(class) => Some(class),
            Self::Untracked | Self::Receiver => None,
        }
    }
}

/// The class a `return_type` or an attribute `type` names, and what its items are.
pub fn split_items(class: &str) -> (&str, RowItems<'_>) {
    if let Some(container) = class.strip_suffix(SELF_ITEMS_SUFFIX) {
        return (container, RowItems::Receiver);
    }
    match class.strip_suffix(']').and_then(|c| c.split_once('[')) {
        Some((container, item)) => (container, RowItems::Of(item)),
        None => (class, RowItems::Untracked),
    }
}

/// Whether `text` names more than a class: a type argument of the receiver (`~0`: its first), a
/// value the call passes, or an awaitable ([`awaited_text`]). `$x()` is an instance of the class
/// object passed as the parameter `x`, `$x~0` the first type argument of the value passed there,
/// `$x` the type of that value. `x` is the name of the parameter or its position, the receiver
/// not counted.
pub fn depends_on_call(text: &str) -> bool {
    text.contains(['~', '$']) || awaited_text(text).is_some()
}

/// What awaiting the value `text` names gives, where it says that the call returns an awaitable
/// (`typing.Awaitable[C]`). A row naming a class alone does not say so: it names the class of what
/// awaiting the call gives (`psycopg.AsyncConnection.connect`).
fn awaited_text(text: &str) -> Option<&str> {
    text.strip_prefix("typing.Awaitable[")?.strip_suffix(']')
}

/// The outermost form of the text of a type in the rows of the catalog and of the stubs. The
/// texts inside it have the same forms.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TypeText<'t> {
    Union(Vec<&'t str>),
    /// `~0`, or `$name~0` of the value passed as the parameter.
    TypeArgument(Option<&'t str>, usize),
    /// `$name`, or `$name()` (`true`): an instance of the class passed.
    Passed(&'t str, bool),
    /// `*T`: `T`, or its first item where it is a tuple.
    First(&'t str),
    /// `typing.Awaitable[T]` ([`awaited_text`]).
    Awaitable(&'t str),
    /// A class and its arguments; also `Self`, and the `?`, `...`, and `()` that name none.
    Class(&'t str, Vec<&'t str>),
}

impl<'t> TypeText<'t> {
    /// `None` for a text of no such form.
    pub fn of(text: &'t str) -> Option<Self> {
        let members = split_top_level(text, '|');
        if members.len() > 1 {
            return Some(Self::Union(members));
        }
        if let Some(result) = awaited_text(text) {
            return Some(Self::Awaitable(result));
        }
        if let Some(tuple) = text.strip_prefix('*') {
            return Some(Self::First(tuple));
        }
        if let Some(n) = text.strip_prefix('~') {
            return Some(Self::TypeArgument(None, n.parse().ok()?));
        }
        if let Some(value) = text.strip_prefix('$') {
            let end = value.find(|c: char| !(c.is_alphanumeric() || c == '_'));
            return match value.split_at(end.unwrap_or(value.len())) {
                ("", _) => None,
                (name, "" | "()") => Some(Self::Passed(name, end.is_some())),
                (name, n) => Some(Self::TypeArgument(
                    Some(name),
                    n.strip_prefix('~')?.parse().ok()?,
                )),
            };
        }
        let (class, args) = subscript(text).map_or((text, Vec::new()), |(class, args)| {
            (class, split_top_level(args, ','))
        });
        // A row names a class without a public name by the call that makes it (`Path.glob()`).
        let plain = |part: &str| !part.contains(['[', ']', '(', ')', '$', '~', '*', ',', ' ']);
        (!class.is_empty() && class.split("()").all(plain)).then_some(Self::Class(class, args))
    }
}

/// Whether `text` and every text inside it has a form of [`TypeText`].
pub(crate) fn is_well_formed(text: &str) -> bool {
    match TypeText::of(text) {
        None => false,
        Some(TypeText::Union(texts) | TypeText::Class(_, texts)) => {
            texts.into_iter().all(is_well_formed)
        }
        Some(TypeText::First(text) | TypeText::Awaitable(text)) => is_well_formed(text),
        Some(_) => true,
    }
}

/// Split at `sep` outside brackets / parentheses, trimming parts.
pub fn split_top_level(text: &str, sep: char) -> Vec<&str> {
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut start = 0;
    for (i, c) in text.char_indices() {
        match c {
            '[' | '(' => depth += 1,
            ']' | ')' => depth -= 1,
            _ if c == sep && depth == 0 => {
                out.push(text[start..i].trim());
                start = i + c.len_utf8();
            }
            _ => {}
        }
    }
    out.push(text[start..].trim());
    out
}

/// `Head[inner]` -> `(Head, inner)`.
pub fn subscript(text: &str) -> Option<(&str, &str)> {
    let open = text.find('[')?;
    let inner = text.strip_suffix(']')?.get(open + 1..)?;
    Some((text[..open].trim(), inner))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::EffectiveEcosystemKb;
    use crate::tests::types_a_result;

    /// The parameters `text` names ([`TypeText::Passed`]).
    fn parameters_named(text: &str) -> impl Iterator<Item = &str> {
        text.split('$').skip(1).map(|rest| {
            let end = rest.find(|c: char| !(c.is_alphanumeric() || c == '_'));
            &rest[..end.unwrap_or(rest.len())]
        })
    }

    #[test]
    fn a_text_says_whether_the_call_decides_it() {
        for (text, depends, named, well_formed) in [
            ("sqlite3.Connection", false, vec![], true),
            ("Self", false, vec![], true),
            ("typing.Iterator[Self]", false, vec![], true),
            ("pathlib.Path.glob()[Self]", false, vec![], true),
            ("~0", true, vec![], true),
            ("a.Rows[$statement~0]", true, vec!["statement"], true),
            ("a.Pair[$0(), $key_1]", true, vec!["0", "key_1"], true),
            ("typing.Awaitable[*$0~1]", true, vec!["0"], true),
            ("typing.Awaitable[a.One]", true, vec![], true),
            ("a.Pair[a.One|a.Two, (a.One)]", false, vec![], false),
            ("a.Rows[$0()", true, vec!["0"], false),
            ("a.Rows]", false, vec![], false),
            ("$", true, vec![""], false),
            ("~x", true, vec![], false),
            ("~0junk", true, vec![], false),
            ("$0(", true, vec!["0"], false),
            ("$item(foo)", true, vec!["item"], false),
            ("a.Rows[]", false, vec![], false),
        ] {
            assert_eq!(depends_on_call(text), depends, "{text}");
            assert_eq!(parameters_named(text).collect::<Vec<_>>(), named, "{text}");
            assert_eq!(is_well_formed(text), well_formed, "{text}");
        }
    }

    /// Every class a dependent text of the catalog names has rows of its own or is a builtin, and
    /// every parameter it names is one the row lists, or a position.
    #[test]
    fn dependent_texts_name_catalogued_classes_and_listed_parameters() {
        let kb = EffectiveEcosystemKb::load_builtin(&[]).unwrap();
        let mut checked = 0;
        for (symbol, e) in &kb.entries {
            let cases = e.cases.iter().flat_map(|c| &c.return_type);
            let texts = e.return_type.iter().chain(cases).chain(&e.item_type);
            for text in texts.filter(|t| depends_on_call(t)) {
                checked += 1;
                assert!(is_well_formed(text), "{symbol} -> {text}");
                for name in parameters_named(text) {
                    let listed = e.params.iter().any(|p| p == name);
                    assert!(name.parse::<u8>().is_ok() || listed, "{symbol} -> {text}");
                }
                let words = text.split(['[', ']', ',', '|', ' ']);
                for class in words.filter(|w| w.contains('.') && *w != "typing.Awaitable") {
                    assert!(types_a_result(&kb, class), "{symbol} -> {class}");
                }
            }
        }
        assert!(checked > 100, "{checked}");
    }

    #[test]
    fn a_dependent_text_names_its_container_alone() {
        let returning = |text: &str| EcosystemEntry {
            return_type: Some(text.to_owned()),
            params: vec!["entity".to_owned(), "ident".to_owned()],
            ..EcosystemEntry::default()
        };
        let rows = returning("a.Rows[$entity()]");
        assert_eq!(rows.return_type_in(None), Some("a.Rows"));
        assert_eq!(
            returning("typing.Awaitable[a.Rows[~0]]").return_type_in(None),
            Some("a.Rows")
        );
        assert_eq!(rows.parameter("ident"), (Some(1), Some("ident")));
        assert_eq!(rows.parameter("0"), (Some(0), None));
        assert_eq!(rows.parameter("other"), (None, Some("other")));
        assert_eq!(returning("$entity()").return_type_in(None), None);
    }
}
