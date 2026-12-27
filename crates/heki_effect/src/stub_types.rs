//! The types the standard library's stubs declare for call results and attribute reads
//! ([`LibraryTypes`]), as receiver types: a row's type text with `Self` bound to the
//! receiver and `~N` to the receiver's N-th type argument. The hand catalog's result
//! (`return_type`, its argument cases, `[[attributes]]`) answers first wherever it has one; this
//! table answers what it leaves open. The overloads a call may run are chosen ([`Overloads`])
//! by whether a subscript's index is a slice, or by how many arguments a method call passes by
//! position; the result is the join of theirs, of no type when one of them says nothing (`Any`,
//! a function's own type variable), when none may run, or past [`MAX_UNION`] classes. A row of
//! the hand catalog that names a type argument, or a value the call passes, is read here too
//! ([`row_result`]).
//!
//! [`MAX_UNION`]: crate::types::MAX_UNION

use crate::library_types::view::LibraryTypes;
use crate::types::{Args, Elem, Generic, Obj, Opening, Ty, generic, generic_args};
use heki_kb::results::{TypeText, split_top_level, subscript};
use heki_kb::{StubCall, StubKind, StubLayers, TypeOrigin};

/// Whether a subscript's index is a slice, which chooses among the overloads of `__getitem__`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Index {
    Item,
    Slice,
}

/// What chooses among the overloads of a call: a subscript's kind of index, or how many
/// arguments a call passes when it passes them all by position (a keyword or an unpacked
/// argument could reach any overload, so such a call takes every one).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Overloads {
    Every,
    Index(Index),
    Positions(usize),
}

impl Overloads {
    /// Whether an overload whose result has the row's condition `condition` (`i`, `s`,
    /// `p<least>-<most>`, or `k`, an overload requiring a keyword) may be the one called.
    fn hold(self, condition: &str) -> bool {
        match (condition, self) {
            ("i", Self::Index(Index::Slice))
            | ("s", Self::Index(Index::Item))
            | ("k", Self::Positions(_)) => false,
            (_, Self::Positions(n)) => match condition
                .strip_prefix('p')
                .and_then(|range| range.split_once('-'))
            {
                Some((least, most)) => {
                    least.parse().is_ok_and(|least: usize| least <= n)
                        && (most.is_empty() || most.parse().is_ok_and(|most: usize| n <= most))
                }
                None => true,
            },
            _ => true,
        }
    }
}

/// The value the call passes as a parameter, or an instance of the class it passes there.
type PassedValue<'r> = dyn Fn(&str, bool) -> Option<Ty> + 'r;

/// What a row's `Self` and type parameters stand for.
struct Binding<'r> {
    self_ty: Option<&'r Ty>,
    params: Vec<Elem>,
    /// What the call passes, for a row of the hand catalog ([`row_result`]).
    argument: Option<&'r PassedValue<'r>>,
}

impl Binding<'_> {
    /// `t`, one candidate where a row of the hand catalog gives it: a subclass of the row's class
    /// may give another object, and the value of the call be one of a subclass.
    fn given(&self, t: Ty) -> Ty {
        t.opened_as(self.argument.map(|_| Opening::Candidate))
    }

    fn decode(&self, text: &str) -> Option<Ty> {
        let (head, args) = match TypeText::of(text)? {
            TypeText::Union(members) => {
                let mut objs = Vec::new();
                for member in members {
                    let t = self.decode(member)?;
                    if t.members().is_empty() {
                        return None;
                    }
                    objs.extend(t.members().iter().cloned());
                }
                return Ty::of_members(objs);
            }
            TypeText::Awaitable(result) if self.argument.is_some() => {
                return Some(Ty::Coroutine(Box::new(self.decode(result)?)));
            }
            TypeText::Awaitable(result) => ("typing.Awaitable", vec![result]),
            TypeText::Passed(name, instance) => {
                return (self.argument?)(name, instance).map(|t| self.given(t));
            }
            TypeText::TypeArgument(of, n) => {
                let held = match of {
                    None => self.params.get(n)?.clone(),
                    Some(name) => {
                        let value = (self.argument?)(name, false)?;
                        params(value.obj()?).into_iter().nth(n)?
                    }
                };
                return held.ty().map(|t| self.given(t));
            }
            TypeText::First(tuple) => {
                let t = self.decode(tuple)?;
                let tuple = t.obj().filter(|o| o.class == "builtins.tuple");
                return match tuple.map(|o| &o.args) {
                    None => Some(t),
                    Some(Args::Tuple(items)) => items.first()?.clone().ty(),
                    Some(_) => None,
                };
            }
            TypeText::Class("?" | "..." | "()", _) => return None,
            TypeText::Class("Self", _) => return Some(self.given(self.self_ty?.clone())),
            TypeText::Class("type", args) => {
                let t = self.decode(args.first()?)?;
                return Some(Ty::Class(t.obj()?.class.clone()).opened_as(t.opening()));
            }
            TypeText::Class(class, args) if args.is_empty() => return Some(Ty::inst(class)),
            TypeText::Class(class, args) => (class, args),
        };
        let args = match generic(head) {
            Some(kind) => generic_args(
                kind,
                &args,
                |a| Elem::of(self.decode(a)),
                |result| Args::returns(self.decode(result)),
            ),
            // Another library class's arguments by position (`re.Match[builtins.str]`), as for
            // an annotation (`ProjectDecls::declared_ty`): its rows' `~N`.
            None => Args::type_args(args.iter().map(|a| Elem::of(self.decode(a))).collect()),
        };
        let t = Ty::container(head, args);
        // What a rule says of a list must rest on more than the row. An object of the library's
        // own keeps what a row without an argument says.
        Some(match generic(head) {
            Some(_) => self.given(t),
            None => t,
        })
    }

    /// The parameters of the MRO entry `base` (`builtins.dict[~0, builtins.int]`), in terms of
    /// these.
    fn of_base(&self, base: &str) -> Vec<Elem> {
        subscript(base).map_or_else(Vec::new, |(_, inner)| {
            (split_top_level(inner, ',').into_iter())
                .map(|a| Elem::of(self.decode(a)))
                .collect()
        })
    }
}

/// The type arguments of an instance of a generic class by the position of the class's type
/// parameters (`dict[K, V]`: key, value).
fn params(o: &Obj) -> Vec<Elem> {
    match (&o.args, generic(&o.class)) {
        (Args::Items(pair), Some(Generic::Pairs)) => match &**pair {
            Elem::Of(Ty::Inst(Obj {
                args: Args::Tuple(kv),
                ..
            })) if kv.len() == 2 => kv.clone(),
            _ => Vec::new(),
        },
        (Args::Items(item) | Args::Result(item), _) => vec![(**item).clone()],
        (Args::Map(key, _), Some(Generic::Counter)) => vec![(**key).clone()],
        (Args::Map(key, value), _) => vec![(**key).clone(), (**value).clone()],
        (Args::Tuple(items), _) => vec![items.iter().fold(Elem::Empty, |acc, e| acc.join(e))],
        (Args::TypeArgs(args), _) => args.clone(),
        _ => Vec::new(),
    }
}

/// What a call `call` gives: the join of the results of the overloads `chosen` may call, of no
/// type when it may call none of them.
fn result(call: StubCall<'_>, binding: &Binding<'_>, chosen: Overloads) -> Option<Ty> {
    let mut joined: Option<Ty> = None;
    for alt in call.results() {
        let (condition, text) = alt.split_once(':').unwrap_or(("", alt));
        if !chosen.hold(condition) {
            continue;
        }
        let t = binding.decode(text)?;
        joined = Some(match joined {
            Some(j) => j.join(&t)?,
            None => t,
        });
    }
    joined
}

/// The binding of a member of `class` found at `base` along its MRO, called or read on `recv`:
/// the receiver's type arguments are the class's parameters when it is an instance of that
/// class itself; an instance of a project subclass has those of `view`, the instance of the
/// class the subclass is ([`ProjectDecls::library_view`]), and none without one.
///
/// [`ProjectDecls::library_view`]: crate::resolver::ProjectDecls::library_view
fn binding<'r>(
    stubs: &LibraryTypes<'_>,
    class: &str,
    recv: &'r Ty,
    view: Option<&Obj>,
    base: Option<&str>,
) -> Binding<'r> {
    let class = stubs.canonical(stubs.catalog.listed_class(class));
    let of_class = |o: &Obj| stubs.canonical(stubs.catalog.listed_class(&o.class)) == class;
    let own = match (recv, view) {
        (Ty::Inst(o), _) if of_class(o) => params(o),
        (_, Some(v)) if of_class(v) => params(v),
        _ => Vec::new(),
    };
    let receiver = Binding {
        self_ty: Some(recv),
        params: own,
        argument: None,
    };
    match base {
        Some(base) => Binding {
            params: receiver.of_base(base),
            ..receiver
        },
        None => receiver,
    }
}

/// `ty` as the row of `origin` gives it: a row the Python environment holds marks every
/// instance in it [`Obj::unlocked`].
fn of_origin(ty: Option<Ty>, origin: TypeOrigin<'_>) -> Option<Ty> {
    match origin {
        TypeOrigin::Configured => ty.map(|t| t.unlocked()),
        TypeOrigin::Stdlib | TypeOrigin::Bundled(_) => ty,
    }
}

/// What calling the library function `fqn` by name returns, or the class or static method
/// `fqn` names on its class (`datetime.datetime.now`), `Self` being an instance of that class.
/// An instance method is typed only with its receiver ([`method_result`]).
pub(crate) fn function_result(stubs: &LibraryTypes<'_>, fqn: &str) -> Option<Ty> {
    if let Some(call) = stubs.function(fqn)
        && call.kind == StubKind::Function
    {
        let unbound = Binding {
            self_ty: None,
            params: Vec::new(),
            argument: None,
        };
        return of_origin(
            result(call, &unbound, Overloads::Every),
            stubs.origin_of(fqn),
        );
    }
    let (class, name) = fqn.rsplit_once('.')?;
    let member = stubs.method(class, name)?;
    if member.found.kind != StubKind::OnClass {
        return None;
    }
    let instance = Ty::inst(class);
    of_origin(
        result(
            member.found,
            &binding(stubs, class, &instance, None, member.base),
            Overloads::Every,
        ),
        member.origin,
    )
}

/// What calling the method `symbol` (`class.method`, the library method a call resolves to) on
/// `recv` returns; `on_instance` tells whether `recv` is an instance, which an instance method
/// needs, `view` is the instance of a library class an instance of a project class is
/// ([`binding`]), and `chosen` the overloads the call may run.
pub(crate) fn method_result(
    stubs: &LibraryTypes<'_>,
    symbol: &str,
    recv: &Ty,
    view: Option<&Obj>,
    on_instance: bool,
    chosen: Overloads,
) -> Option<Ty> {
    let (class, name) = symbol.rsplit_once('.')?;
    let member = stubs.method(class, name)?;
    if !on_instance && member.found.kind != StubKind::OnClass {
        return None;
    }
    of_origin(
        result(
            member.found,
            &binding(stubs, class, recv, view, member.base),
            chosen,
        ),
        member.origin,
    )
}

/// What the text of a hand catalog row (`return_type`, `item_type`) of the library class `class`,
/// or what a signature of the project says of its arguments, gives: `on` that
/// class, a value of a type, for a call that passes what `argument` says of each `$` in the text.
pub(crate) fn row_result(
    stubs: &LibraryTypes<'_>,
    text: &str,
    on: Option<(&str, &Ty)>,
    argument: &PassedValue<'_>,
) -> Option<Ty> {
    let receiver = on.map(|(class, recv)| binding(stubs, class, recv, None, None));
    let (self_ty, params) = receiver.map_or((None, Vec::new()), |r| (r.self_ty, r.params));
    Binding {
        self_ty,
        params,
        argument: Some(argument),
    }
    .decode(text)
}

/// Whether the stubs declare what calling the library method `symbol` (`class.method`) returns.
pub(crate) fn types_call(stubs: &LibraryTypes<'_>, symbol: &str) -> bool {
    symbol
        .rsplit_once('.')
        .is_some_and(|(class, name)| stubs.method(class, name).is_some())
}

/// The instance the library module variable `fqn` holds by its annotation (`sys.stdout`, a
/// `typing.TextIO`), when it names one class. Read through
/// [`ProjectDecls::followed_module_variable`], which decides when the annotation holds.
///
/// [`ProjectDecls::followed_module_variable`]: crate::resolver::ProjectDecls::followed_module_variable
pub(crate) fn module_variable(stubs: &LibraryTypes<'_>, fqn: &str) -> Option<Obj> {
    let unbound = Binding {
        self_ty: None,
        params: Vec::new(),
        argument: None,
    };
    let declared = unbound.decode(stubs.variable(fqn)?);
    match of_origin(declared, stubs.origin_of(fqn))? {
        Ty::Inst(o) => Some(o),
        _ => None,
    }
}

/// What reading the attribute or property `attr` on `recv`, an instance of the library class
/// `class`, gives.
pub(crate) fn attribute_result(
    stubs: &LibraryTypes<'_>,
    class: &str,
    attr: &str,
    recv: &Ty,
) -> Option<Ty> {
    let member = stubs.attribute(class, attr)?;
    let read = binding(stubs, class, recv, None, member.base).decode(member.found);
    of_origin(read, member.origin)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unbound() -> Binding<'static> {
        Binding {
            self_ty: None,
            params: Vec::new(),
            argument: None,
        }
    }

    fn inst(class: &str) -> Elem {
        Elem::Of(Ty::inst(class))
    }

    #[test]
    fn a_union_with_a_class_object_has_no_type() {
        assert_eq!(unbound().decode("type[builtins.str]|builtins.int"), None);
        assert_eq!(
            unbound().decode("builtins.str|builtins.int"),
            Ty::of_members([
                Obj {
                    class: "builtins.int".into(),
                    args: Args::None,
                    unlocked: false,
                    open: None,
                    excluded: Default::default(),
                },
                Obj {
                    class: "builtins.str".into(),
                    args: Args::None,
                    unlocked: false,
                    open: None,
                    excluded: Default::default(),
                },
            ])
        );
    }

    #[test]
    fn type_arguments_are_the_parameters_by_position() {
        let pairs = Binding {
            self_ty: None,
            params: Vec::new(),
            argument: None,
        }
        .decode("typing.ItemsView[builtins.str, builtins.int]")
        .unwrap();
        assert_eq!(
            params(pairs.obj().unwrap()),
            [inst("builtins.str"), inst("builtins.int")]
        );
        let odd_pairs = Obj {
            class: "typing.ItemsView".into(),
            args: Args::items(inst("builtins.str")),
            unlocked: false,
            open: None,
            excluded: Default::default(),
        };
        assert!(params(&odd_pairs).is_empty());
        let counter = unbound()
            .decode("collections.Counter[builtins.str]")
            .unwrap();
        assert_eq!(params(counter.obj().unwrap()), [inst("builtins.str")]);
        let tuple = unbound()
            .decode("builtins.tuple[builtins.int, builtins.int]")
            .unwrap();
        assert_eq!(params(tuple.obj().unwrap()), [inst("builtins.int")]);
        let callable = unbound()
            .decode("collections.abc.Callable[builtins.int]")
            .unwrap();
        assert_eq!(callable.obj().unwrap().args, Args::None);
    }

    #[test]
    fn the_overloads_a_call_may_run() {
        use Overloads::{Every, Positions};
        let item = Overloads::Index(Index::Item);
        let slice = Overloads::Index(Index::Slice);
        for (chosen, condition, holds) in [
            (Every, "i", true),
            (Every, "p0-1", true),
            (item, "i", true),
            (item, "s", false),
            (slice, "s", true),
            (slice, "i", false),
            (slice, "", true),
            (Positions(0), "p0-1", true),
            (Positions(1), "p0-1", true),
            (Positions(2), "p0-1", false),
            (Positions(1), "p2-", false),
            (Positions(2), "p2-", true),
            (Positions(9), "p2-", true),
            (Positions(1), "", true),
            (Positions(1), "i", true),
            (Positions(0), "k", false),
            (Every, "k", true),
        ] {
            assert_eq!(chosen.hold(condition), holds, "{chosen:?} {condition}");
        }
    }

    #[test]
    fn an_instance_method_needs_an_instance() {
        let kb = heki_kb::EffectiveEcosystemKb::load_builtin(&[]).unwrap();
        let text = Ty::inst("builtins.str");
        let strip = |on_instance| {
            method_result(
                &LibraryTypes::of(&kb),
                "builtins.str.strip",
                &text,
                None,
                on_instance,
                Overloads::Every,
            )
        };
        assert_eq!(strip(true), Some(Ty::inst("builtins.str")));
        assert_eq!(strip(false), None);
    }
}
