//! The writes of the library calls that replace an attribute or an item of another object
//! (`[[patches]]`, [`Patch`]): `monkeypatch.setattr(obj, "run", f)` writes `obj.run` as
//! `setattr(obj, "run", f)` does, `mock.patch("pkg.api.run")` writes the global `run` of
//! `pkg.api`, and `monkeypatch.setenv("K", v)` the entry `K` of `os.environ`. The one reading of
//! the rows, for the write sites of the contracts and for the types of what the call stores.

use crate::consumption::resolve_inst_by;
use crate::readonly::container_call_receiver;
use crate::resolver::{self, Callee, ModuleDecls, ProjectDecls, Symbol, TypeCtx, Val};
use heki_ir::{BinOpKind, InstKind, VarId};
use heki_kb::{EffectiveEcosystemKb, Patch, PatchWrites};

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
    /// Items of the container `holder.name` holds or `holder` is, changed in place: updated from
    /// the mapping `values`, then under the keys the call's other keywords give
    /// (`patch.dict(d, a=1)`; `Name::Unknown` for a `**` argument).
    Items {
        holder: Holder<A>,
        name: Name<A>,
        values: Option<A>,
        keys: Vec<Name<A>>,
    },
}

fn argument<A: Copy>(slots: &[Option<A>], at: Option<usize>) -> Option<A> {
    at.and_then(|i| slots.get(i).copied().flatten())
}

/// The arguments of a call of `patch`'s callable by position: the positional ones, then each
/// keyword at the position of the parameter it names (`mock.patch(target="pkg.api.run")`,
/// `monkeypatch.setenv(name="K", value="v")`), as Python binds them.
fn slots<A: Copy>(patch: &Patch, args: &[A], kwargs: &[(Option<&str>, A)]) -> Vec<Option<A>> {
    let mut slots: Vec<Option<A>> = args.iter().copied().map(Some).collect();
    for (keyword, value) in kwargs {
        let Some(at) = keyword.and_then(|k| patch.parameters.iter().position(|p| p == k)) else {
            continue;
        };
        if slots.len() <= at {
            slots.resize(at + 1, None);
        }
        slots[at].get_or_insert(*value);
    }
    slots
}

/// The argument of a call of `patch`'s callable at position `at` of its parameters.
pub(crate) fn argument_at<A: Copy>(
    patch: &Patch,
    args: &[A],
    kwargs: &[(Option<&str>, A)],
    at: Option<usize>,
) -> Option<A> {
    argument(&slots(patch, args, kwargs), at)
}

/// The operator whose in-place method is `method` (`__iadd__` of `operator.iadd`).
pub(crate) fn in_place_operator(method: &str) -> Option<BinOpKind> {
    use BinOpKind::{Add, BitAnd, BitOr, BitXor, Mult, Sub};
    [Add, Mult, BitOr, BitAnd, Sub, BitXor]
        .into_iter()
        .find(|op| op.in_place_method() == method)
}

/// What a variable holds where a call reads it.
type Vals<'a, 'v> = &'a dyn Fn(VarId) -> Option<&'v Val>;

impl TypeCtx<'_> {
    /// The positional arguments of a call of the library's `symbol` whose positions are known,
    /// after the instance a method called on its class works on (`random.Random.shuffle(rng, xs)`),
    /// and the iterable the first `*` argument unpacks.
    pub(crate) fn placed<'c>(
        &self,
        symbol: &str,
        args: &'c [VarId],
        star_from: Option<u8>,
        val: Vals<'_, '_>,
    ) -> (&'c [VarId], Option<VarId>) {
        let known = star_from.map_or(args.len(), usize::from).min(args.len());
        let (known, unpacked) = args.split_at(known);
        let class = symbol.rsplit_once('.').map_or("", |(owner, _)| owner);
        let on_class = known
            .first()
            .and_then(|v| val(*v))
            .is_some_and(|v| matches!(v, Val::Inst(c, _) if self.project.derives_from(c, class)));
        (&known[usize::from(on_class)..], unpacked.first().copied())
    }

    /// The container argument a call of `patch`'s callable changes in place, and the container
    /// method the change amounts to: `heapq.heappush(heap, x)` changes `heap` as `heap.append(x)`
    /// does. An in-place operator (`operator.iadd(xs, ys)`) changes only an object whose class
    /// has it, as `xs += ys` does.
    pub(crate) fn changed_argument<'p>(
        &self,
        patch: &'p Patch,
        args: &[VarId],
        kwargs: &[(Option<&str>, VarId)],
        val: Vals<'_, '_>,
    ) -> Option<(VarId, &'p str)> {
        let method = patch.method.as_deref()?;
        let changed = argument_at(patch, args, kwargs, patch.object)?;
        in_place_operator(method)
            .is_none_or(|op| self.operator_changes(val(changed), op))
            .then_some((changed, method))
    }

    /// Whether the in-place operator `op` changes the built-in container `value` is: each class
    /// it may be does (`list[int] | deque[int]`), but `None`, on which the operator raises.
    pub(crate) fn operator_changes(&self, value: Option<&Val>, op: BinOpKind) -> bool {
        let changes = |c: &String| self.project.operator_changes_in_place(c, op);
        match value.map(Val::closed) {
            Some(Val::Inst(class, _)) => changes(class),
            Some(Val::Union(cs)) => (cs.iter().filter(|c| *c != "builtins.NoneType")).all(changes),
            _ => false,
        }
    }

    /// The value the call `kind` changes in place as a builtin container: the receiver of a
    /// container's changing method ([`container_call_receiver`]), or an argument of a library
    /// function ([`Self::argument_changed_by`]). `val` gives what each variable holds there.
    pub fn changed_by(&self, kind: &InstKind, val: Vals<'_, '_>) -> Option<VarId> {
        container_call_receiver(kind).or_else(|| self.argument_changed_by(kind, val))
    }

    /// The argument the library function the call `kind` runs changes in place
    /// (`random.shuffle(xs)`, `operator.setitem(d, k, v)`). A patch the library undoes is no
    /// change of a value the code shares.
    fn argument_changed_by(&self, kind: &InstKind, val: Vals<'_, '_>) -> Option<VarId> {
        let (InstKind::Call {
            args,
            kwargs,
            star_from,
            ..
        }
        | InstKind::MethodCall {
            args,
            kwargs,
            star_from,
            ..
        }) = kind
        else {
            return None;
        };
        let Callee::External(symbol) = resolve_inst_by(self, kind, val) else {
            return None;
        };
        let patch = (self.kb.patch(&symbol)).filter(|p| p.undo.is_none() && !p.patcher)?;
        let (args, unpacked) = self.placed(&symbol, args, *star_from, val);
        let kwargs: Vec<_> = kwargs.iter().map(|(k, v)| (k.as_deref(), *v)).collect();
        match patch_item(patch, args, &kwargs, unpacked) {
            Some((ItemContainer::Arg(container), _)) => Some(container),
            _ => (self.changed_argument(patch, args, &kwargs, val)).map(|(changed, _)| changed),
        }
    }
}

/// The container and the key of the item a call of an item row replaces or deletes: an argument
/// (`monkeypatch.setitem(d, k, v)`), or the library container the row names
/// (`monkeypatch.setenv(k, v)` changes `os.environ`). A key out of the iterable `unpacked`
/// (`operator.setitem(d, *pair)`) is that iterable, which is no key heki can read.
pub(crate) fn patch_item<A: Copy>(
    patch: &Patch,
    args: &[A],
    kwargs: &[(Option<&str>, A)],
    unpacked: Option<A>,
) -> Option<(ItemContainer<A>, A)> {
    (patch.writes == PatchWrites::Item).then_some(())?;
    let slots = slots(patch, args, kwargs);
    let container = match &patch.container {
        Some(dotted) => ItemContainer::Library(dotted.clone()),
        None => ItemContainer::Arg(argument(&slots, patch.object)?),
    };
    Some((container, argument(&slots, patch.name).or(unpacked)?))
}

/// The container whose item a call of an item row changes ([`patch_item`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ItemContainer<A> {
    Arg(A),
    /// A library container by its full dotted name (`os.environ`).
    Library(String),
}

/// What the call of `patch`'s callable with `args` and `kwargs` replaces. `string` tells whether
/// an argument is a string, with the constant it holds when heki can read it. A string target
/// is the dotted spelling unless the object spelling is complete: pytest reads `monkeypatch.setattr("a.b", f)` as a dotted target and
/// `monkeypatch.setattr("text", "upper", f)` as an attribute of a string.
pub(crate) fn patch_writes<A: Copy>(
    patch: &Patch,
    args: &[A],
    kwargs: &[(Option<&str>, A)],
    string: impl Fn(A) -> Option<Option<String>>,
) -> Vec<PatchWrite<A>> {
    let slots = slots(patch, args, kwargs);
    let at = |i: Option<usize>| argument(&slots, i);
    let object_spelling_complete = patch.name.is_some_and(|i| at(Some(i)).is_some())
        && patch.value.is_none_or(|i| at(Some(i)).is_some());
    let dotted = (patch.dotted.as_ref())
        .filter(|_| patch.object.is_none() || !object_spelling_complete)
        .and_then(|d| Some((d, at(Some(d.target))?)))
        .and_then(|(d, target)| match string(target) {
            Some(text) => Some((d, text)),
            // A value other than a string is the object of the other spelling.
            None => patch.object.is_none().then_some((d, None)),
        });
    let (holder, name, value) = if let Some((d, text)) = dotted {
        let value = at(d.value);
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
        (
            at(patch.object).map_or(Holder::Unknown, Holder::Arg),
            at(patch.name).map_or(Name::Unknown, Name::Arg),
            at(patch.value),
        )
    };
    match patch.writes {
        PatchWrites::Attribute => vec![PatchWrite::Attr {
            holder,
            name,
            value,
        }],
        PatchWrites::Attributes => (kwargs.iter())
            .filter(|(k, _)| k.is_none_or(|k| !configures(patch, k)))
            .map(|(k, v)| PatchWrite::Attr {
                holder: holder.clone(),
                name: k.map_or(Name::Unknown, |k| Name::Named(k.to_owned())),
                value: Some(*v),
            })
            .collect(),
        PatchWrites::Item | PatchWrites::State => Vec::new(),
        // The change of an argument as a container method makes it ([`changed_argument`]).
        PatchWrites::Items if patch.method.is_some() => Vec::new(),
        PatchWrites::Items => vec![PatchWrite::Items {
            holder,
            name,
            values: value,
            keys: (kwargs.iter())
                .filter(|(k, _)| k.is_none_or(|k| !configures(patch, k)))
                .map(|(k, _)| k.map_or(Name::Unknown, |k| Name::Named(k.to_owned())))
                .collect(),
        }],
    }
}

/// The rows that replace an attribute ([`PatchWrite::Attr`]), each with the last part of its name.
/// They are few among the rows, so a caller asking for each of its calls picks them once.
pub(crate) fn replacing(kb: &EffectiveEcosystemKb) -> Vec<(&str, &Patch)> {
    use PatchWrites::{Attribute, Attributes};
    (kb.patches.iter())
        .filter(|(_, row)| matches!(row.writes, Attribute | Attributes))
        .filter_map(|(symbol, row)| Some((symbol.rsplit('.').next()?, row)))
        .collect()
}

/// Whether the keyword `name` passes a parameter or an option of `patch`'s callable rather than
/// an attribute or an item it sets (`patch.multiple(target="pkg.api", run=f)`).
fn configures(patch: &Patch, name: &str) -> bool {
    (patch.options.iter())
        .chain(&patch.parameters)
        .any(|o| o == name)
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

/// One thing a patcher decorating a function replaces while the function runs
/// (`@mock.patch("pkg.api.run")`, `@patch.object(api, "run")`), read from the decorator's text.
pub(crate) struct DecoratorWrite<A> {
    /// The holder: a dotted name, the object part of a string target or the name of an argument
    /// the module binds, resolved at module scope; never an argument.
    pub(crate) holder: Holder<A>,
    pub(crate) name: Option<String>,
    /// Items of the container `holder.name` holds or `holder` is, changed in place
    /// ([`PatchWrite::Items`]).
    pub(crate) items: bool,
}

/// What the patchers among `decorators` of a function of `module` replace: a target named by a
/// string constant or by a name the module binds ([`ModuleDecls::resolve_dotted`]).
pub(crate) fn decorator_writes<A: Copy>(
    module: &ModuleDecls,
    kb: &EffectiveEcosystemKb,
    decorators: &[String],
) -> Vec<DecoratorWrite<A>> {
    let mut out = Vec::new();
    for text in decorators {
        let Some(patch) = (module.decorator_symbol(text))
            .and_then(|s| kb.patch(&s))
            .filter(|patch| patch.patcher)
        else {
            continue;
        };
        let (args, kwargs) = resolver::call_text_args(text);
        let constant = |a: &str| resolver::string_literal(a).map(str::to_owned);
        let string = |a: &str| constant(a).map(Some);
        for write in patch_writes(patch, &args, &kwargs, string) {
            let items = matches!(write, PatchWrite::Items { .. });
            let (PatchWrite::Attr { holder, name, .. } | PatchWrite::Items { holder, name, .. }) =
                write;
            let name = match name {
                Name::Arg(a) => constant(a),
                name => name.named(),
            };
            let holder = match holder {
                // A namespace (`vars(pkg.api)`, `pkg.api.__dict__`) whose names the decorator's
                // text does not give: an unresolved write.
                Holder::Arg(a) if items && namespace_text(a) => Holder::Unknown,
                Holder::Arg(a) => {
                    (module.resolve_dotted(a, false)).map_or(Holder::Unknown, Holder::Dotted)
                }
                Holder::Dotted(d) => Holder::Dotted(d),
                Holder::Unknown => Holder::Unknown,
            };
            // The object `patch.dict(os.environ, ...)` is given is the container, which the
            // string spelling names as its holder and its name.
            let (holder, name) = match (&holder, items && name.is_none()) {
                (Holder::Dotted(d), true) if let Some((holder, name)) = d.rsplit_once('.') => {
                    (Holder::Dotted(holder.to_owned()), Some(name.to_owned()))
                }
                _ => (holder, name),
            };
            out.push(DecoratorWrite {
                holder,
                name,
                items,
            });
        }
    }
    out
}

/// Whether the argument text `text` spells the namespace of an object (`vars(pkg.api)`,
/// `pkg.api.__dict__`).
fn namespace_text(text: &str) -> bool {
    let text = text.trim();
    text.ends_with(".__dict__") || text.starts_with("vars(") && text.ends_with(')')
}

#[cfg(test)]
mod tests {
    use heki_kb::EffectiveEcosystemKb;
    use heki_semantic::{LoadKind, analyze_module};

    /// `heki_semantic` reads a module without the catalog, and lists the same calls.
    #[test]
    fn the_patches_of_a_dotted_name_are_the_ones_of_the_load_hints() {
        let kb = EffectiveEcosystemKb::load_builtin(&[]).unwrap();
        for patch in kb.patches.values() {
            // A method is called on any object, a function or a class by its name.
            let (module, _) = patch.symbol.split_once('.').unwrap();
            let methods = ["MonkeyPatch.", "MockerFixture."];
            let method = methods
                .iter()
                .find_map(|class| patch.symbol.split_once(class));
            let called = method.map_or(patch.symbol.clone(), |(_, name)| format!("x.{name}"));
            let called = called.replace("_Patcher", "patch");
            let source = format!("import {module}\n{called}(\"a.b\")\n");
            let module = heki_ast::parse_module(&source).unwrap();
            let model = analyze_module(&module, &source, heki_env::PythonVersion::PY315.into());
            let hints = model.load_hints(&module);
            let is_listed = hints.iter().any(|hint| hint.kind == LoadKind::PatchTarget);
            assert_eq!(is_listed, patch.dotted.is_some(), "{source}");
        }
    }
}
