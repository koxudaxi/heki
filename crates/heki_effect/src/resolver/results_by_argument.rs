//! The project functions whose signature says what a call gives by one of its arguments: an
//! instance of the class it is handed (`def load(cls: type[T], id: int) -> T`), or an element of
//! the container (`def first(rows: list[T]) -> T`). A decorator that gives another object than the
//! function leaves it out; a body returning another value than its signature says is not read, so
//! the value is one candidate ([`Opening::Candidate`](crate::types::Opening::Candidate)).

use heki_ir::IrFunction;
use heki_semantic::ClassInfo;
use rustc_hash::FxHashSet;
use serde::{Deserialize, Serialize};

use super::{
    FunctionDecl, LocalNames, ModuleDecls, ProjectDecls, split_top_level, subscript, unquote,
};
use crate::FuncKey;
use crate::types::{Generic, generic};

/// What the signature of one module function or method says a call gives of its arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResultByArgument {
    pub qualname: Box<str>,
    /// A call passes on its one argument ([`identity_annotation`]).
    pub passes_on: bool,
    pub read: Option<ReadOfArgument>,
}

/// The object a call finds by its argument.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadOfArgument {
    pub param: u8,
    pub part: Part,
    /// The class of the container the call gives of such objects (`-> list[T]`).
    pub container: Option<Box<str>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Part {
    /// An instance of the class object the argument is (`type[T]`).
    Instance,
    /// What iterating the argument gives (`list[T]`).
    Element,
}

impl ResultByArgument {
    /// What the signature of `f` says, `variables` being the type variables of its module and
    /// `owner` its class: `None` when it says neither.
    pub(super) fn of(
        f: &IrFunction,
        decls: &ModuleDecls,
        variables: &FxHashSet<String>,
        owner: Option<&ClassInfo>,
    ) -> Option<Self> {
        // The arguments of a call decide what a variable of the signature itself stands for. One
        // the class binds stands for what the receiver says, and one with constraints for one of
        // them, which need not be the class of the argument.
        let of_signature = |name: &str| {
            let own = f.type_params.iter().find(|p| p.name == name);
            let free = own.map_or_else(|| variables.contains(name), |p| p.bounds.len() < 2);
            let named = |args: &[String]| args.iter().any(|p| p == name);
            // A base whose arguments are not all names may bind any variable of the module.
            let of_base = |args: &[String]| named(args) || args.is_empty() && own.is_none();
            let binds = |c: &ClassInfo| {
                named(&c.type_params) || c.base_type_args.iter().any(|(_, args)| of_base(args))
            };
            free && !owner.is_some_and(binds)
        };
        let passes_on = identity_annotation(f).is_some_and(|a| words(a).any(of_signature));
        let read = ReadOfArgument::of(f, decls, of_signature);
        (passes_on || read.is_some()).then(|| Self {
            qualname: f.qualname.as_str().into(),
            passes_on,
            read,
        })
    }
}

/// The names in an annotation.
fn words(annotation: &str) -> impl Iterator<Item = &str> {
    annotation.split(|c: char| !(c.is_alphanumeric() || c == '_'))
}

impl ReadOfArgument {
    fn of(f: &IrFunction, decls: &ModuleDecls, free: impl Fn(&str) -> bool) -> Option<Self> {
        let returned = Signature::of(f.return_annotation.as_deref()?, decls);
        let (variable, container) = match returned {
            Signature::Name(name) => (name, None),
            Signature::Items(class, item) => (item, Some(class.into())),
            Signature::Class(_) => return None,
        };
        if !free(variable) {
            return None;
        }
        let mentions = |text: &str| words(text).any(|word| word == variable);
        let mut naming = (f.params.iter().enumerate())
            .filter(|(_, p)| p.annotation.as_deref().is_some_and(mentions));
        // Of two arguments naming the variable, a type checker joins the types.
        let (Some((k, param)), None) = (naming.next(), naming.next()) else {
            return None;
        };
        let part = match Signature::of(param.annotation.as_deref()?, decls) {
            Signature::Class(name) if name == variable => Part::Instance,
            Signature::Items(_, item) if item == variable => Part::Element,
            _ => return None,
        };
        (!param.is_vararg && !param.is_kwarg).then_some(Self {
            param: u8::try_from(k).ok()?,
            part,
            container,
        })
    }
}

/// An annotation past quotes, `Annotated`, `Optional`, and `| None`.
enum Signature<'t> {
    Name(&'t str),
    /// `type[T]`.
    Class(&'t str),
    /// A container of one kind of item (`list[T]`, `tuple[T, ...]`), and the item.
    Items(String, &'t str),
}

impl<'t> Signature<'t> {
    fn of(text: &'t str, decls: &ModuleDecls) -> Self {
        let locals = LocalNames::default();
        let mut text = unquote(text);
        loop {
            let members = split_top_level(text, '|');
            if let [member, "None"] | ["None", member] = members[..] {
                text = unquote(member);
                continue;
            }
            let Some((head, inner)) = subscript(text) else {
                return Self::Name(text);
            };
            let mut args = split_top_level(inner, ',');
            if args.len() > 1 && args.last().is_some_and(|last| last.is_empty()) {
                args.pop();
            }
            let first = unquote(args.first().copied().unwrap_or(inner));
            match decls.typing_name(head, &locals).as_deref() {
                Some("Optional" | "Annotated") => {
                    text = first;
                    continue;
                }
                _ if decls.is_type_form(head, &locals) => return Self::Class(first),
                _ => {}
            }
            let one_kind = |class: &String| match generic(class) {
                Some(Generic::Items) => true,
                Some(Generic::Tuple) => matches!(args[..], [_, "..."]),
                _ => false,
            };
            let class = decls
                .resolve_annotation_ty(text)
                .and_then(|t| t.obj().map(|o| o.class.clone()))
                .filter(one_kind);
            return match class {
                Some(class) => Self::Items(class, first),
                None => Self::Name(text),
            };
        }
    }
}

impl ProjectDecls {
    /// What the signature of the function `key` says a call gives of its arguments
    /// ([`SparseDecls::results_by_argument`](super::SparseDecls)).
    pub(crate) fn result_by_argument(&self, key: &FuncKey) -> Option<&ResultByArgument> {
        let all = &(self.module(&key.module)?.sparse.as_deref()?).results_by_argument;
        all.binary_search_by(|r| (*r.qualname).cmp(key.qualname.as_str()))
            .ok()
            .map(|i| &all[i])
    }

    /// Whether the signature of the function `key` returns the type of its one parameter: heki
    /// reads a call of it as passing on its argument.
    pub fn identity_typed(&self, key: &FuncKey) -> bool {
        self.result_by_argument(key).is_some_and(|r| r.passes_on)
    }
}

impl FunctionDecl {
    /// The position among a call's arguments and the keyword that bind parameter `k`, where
    /// `first` parameters are bound otherwise.
    pub(crate) fn passed_slot(&self, k: u8, first: u8) -> (Option<u8>, Option<&str>) {
        let position = k.checked_sub(first).filter(|_| k < self.positional_params);
        let named = k >= self.positional_only && k < self.named_params;
        let keyword = named.then(|| self.param_names.get(usize::from(k)));
        (position, keyword.flatten().map(String::as_str))
    }

    /// The parameter `name`.
    pub(crate) fn parameter_named(&self, name: &str) -> Option<u8> {
        let k = self.param_names.iter().position(|p| p == name)?;
        u8::try_from(k).ok()
    }
}

/// The annotation of the one parameter of the module function `f` when it is also its return
/// annotation (`def late(f: Callable[Q, R]) -> Callable[Q, R]`): `f` is identity-typed
/// ([`ResultByArgument::passes_on`]) when it names a type variable of its module, so the signature
/// says a call returns a value of its argument's type. A decorator replacing `f`, or a body
/// returning another value of that type, is not read.
fn identity_annotation(f: &IrFunction) -> Option<&str> {
    let [param] = f.params.as_slice() else {
        return None;
    };
    let words = |text: &str| -> String { text.split_whitespace().collect() };
    let annotation = param.annotation.as_deref()?;
    let same = (f.return_annotation.as_deref()).is_some_and(|r| words(r) == words(annotation));
    (same && f.owner_class_qualname.is_none() && !param.is_vararg && !param.is_kwarg)
        .then_some(annotation)
}
