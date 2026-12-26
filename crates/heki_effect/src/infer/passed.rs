//! What a call passes: the facts the catalog's argument cases test, the type a type expression
//! names, and the result of a call its row reads off an argument (`$entity()`).

use heki_ir::{InstKind, VarId};
use heki_kb::{ArgCase, EcosystemEntry, depends_on_call};

use super::{Engine, Fact, Passed};
use crate::FuncKey;
use crate::resolver::results_by_argument::Part;
use crate::resolver::{self, Argument, BoundArg, CalledThrough, FunctionDecl, Symbol, TypeCtx};
use crate::stub_types::row_result;
use crate::types::{Args, Elem, Obj, Opening, Ty};

/// What a call its arguments type gives: the result, or that heki knows no type of it, which no
/// other source of its type fills. `None`: its arguments do not type the call.
pub(super) type ByArgument = Option<Option<Ty>>;

impl Engine<'_, '_> {
    /// What a call passes at position `index` or by `keyword`, for the catalog's argument cases
    /// (`resolver::passed_arg`): the argument's constant, its class, and its type. Nothing for the
    /// argument the call is typed without ([`Self::is_left_out`]).
    pub(super) fn passed(
        &self,
        call: Passed<'_>,
        index: Option<u8>,
        keyword: Option<&str>,
    ) -> Option<Argument> {
        if call.unknown {
            return Some(Argument::default());
        }
        if let Some(out) = self.left_out_arg.get()
            && resolver::bound_arg(call.args, call.kwargs, call.star_from, (index, keyword))
                == BoundArg::Var(out)
        {
            return None;
        }
        let class = |v: VarId| Some(self.need(v).ok().flatten()?.obj()?.class.clone());
        let fact = resolver::passed_arg(
            call.args,
            call.kwargs,
            call.star_from,
            (index, keyword),
            |v| {
                let name_of = |n| match self.need(n).ok().flatten()? {
                    Ty::Ref(fqn) => Some(fqn.clone()),
                    _ => None,
                };
                resolver::arg_fact(
                    |d| self.shape.inst(d),
                    class,
                    name_of,
                    &|fqn| {
                        (self.cx.project)
                            .followed_module_variable(fqn, None, &self.cx.library)
                            .map(|o| o.class)
                    },
                    &|inst| self.cx.module_constant(inst, &name_of),
                    &|inst| self.cx.names_file_constant(inst, &name_of),
                    v,
                )
            },
        )?;
        let ty = self.passed_ty(call, (index, keyword));
        Some(Argument { fact, ty })
    }

    /// The case of `row` that holds for `call`.
    pub(super) fn case<'e>(
        &self,
        row: &'e EcosystemEntry,
        call: Passed<'_>,
    ) -> Option<&'e ArgCase> {
        row.case_for(|i, k| Some(self.passed(call, i, k)?.fact))
    }

    /// [`TypeCtx::call_result`] of a call that passes `call`, or what its arguments say it gives.
    pub(super) fn named_result(
        &self,
        fqn: &str,
        through: CalledThrough,
        call: Passed<'_>,
    ) -> Option<Ty> {
        self.typed_by_argument(fqn, through, call)
            .unwrap_or_else(|| {
                self.cx
                    .call_result(fqn, through, |i, k| self.passed(call, i, k))
            })
    }

    fn typed_by_argument(&self, fqn: &str, through: CalledThrough, call: Passed<'_>) -> ByArgument {
        let cx = self.cx;
        match cx.called_symbol(fqn) {
            Symbol::External => self.row_result(cx.catalog(fqn)?, None, call),
            Symbol::Function(key, decl)
                if through != CalledThrough::Name
                    || cx.project.holds_definition(fqn, cx.asker()) =>
            {
                self.function_result(&key, decl, (u8::from(decl.is_classmethod), None), call)
            }
            _ => None,
        }
    }

    /// What `call`, a call of the project function `key` that binds its `first` parameters to the
    /// receiver, an instance of the class `on` or that class, gives where the configuration names
    /// a value it passes, or else where its signature does.
    pub(super) fn function_result(
        &self,
        key: &FuncKey,
        decl: &FunctionDecl,
        (first, on): (u8, Option<&Ty>),
        call: Passed<'_>,
    ) -> ByArgument {
        // The receiver is what `Self` stands for; an argument gives one candidate.
        let argument = |k: u8| match on.filter(|_| k < first) {
            Some(Ty::Inst(o)) if decl.is_classmethod => {
                Some(Ty::Class(o.class.clone()).opened_as(o.open))
            }
            Some(on) => Some(on.clone()),
            None => (self.passed_ty(call, decl.passed_slot(k, first)))
                .map(|t| t.opened_as(Some(Opening::Candidate))),
        };
        let symbol = key.fqn();
        let row = self.cx.kb.declared(&symbol);
        let Some(text) = row.and_then(|row| row.declared_return_in(self.case(row, call))) else {
            return self.signed_result(key, decl, argument).map(Some);
        };
        let parameter = |name: &str| match name.parse::<u8>() {
            Ok(position) => position.checked_add(u8::from(decl.is_method && !decl.is_staticmethod)),
            Err(_) => decl.parameter_named(name),
        };
        let on = symbol.rsplit_once('.').map(|(class, _)| class).zip(on);
        let result = self.dependent_result(text, on, |name| argument(parameter(name)?))?;
        Some(result.map(|t| decl.call_type(t)))
    }

    /// What the signature of `key` says a call gives of its arguments
    /// ([`ProjectDecls::result_by_argument`](resolver::ProjectDecls::result_by_argument)). Where
    /// they say no more than its declared type (a bound of the type variable), that one still types
    /// the call.
    fn signed_result(
        &self,
        key: &FuncKey,
        decl: &FunctionDecl,
        argument: impl Fn(u8) -> Option<Ty>,
    ) -> Option<Ty> {
        let read = (self.cx.project.result_by_argument(key)?.read.as_ref())
            .filter(|_| decl.called_as_defined)?;
        let argument = argument(read.param)?;
        let given = match read.part {
            Part::Instance => self.instance_of(&argument)?,
            Part::Element => self.items(Some(&argument)).ty()?,
        };
        let Some(class) = &read.container else {
            let project = self.cx.project;
            let declared = (decl.return_type.as_ref()).and_then(|t| project.declared_ty(t));
            let more = declared.is_none_or(|d| project.narrower(&given, &d, self.cx.kb));
            return more.then(|| decl.call_type(given));
        };
        Some(decl.call_type(Ty::container(class, Args::items(Elem::Of(given)))))
    }

    /// What `call`, a call of the library function or method of `row`, gives where its row names a
    /// type argument of the receiver `on` (its class there, and its type) or a value the call
    /// passes.
    pub(super) fn row_result(
        &self,
        row: &EcosystemEntry,
        on: Option<(&str, &Ty)>,
        call: Passed<'_>,
    ) -> ByArgument {
        let text = row.declared_return_in(self.case(row, call))?;
        let argument = |name: &str| self.passed_ty(call, row.parameter(name));
        let result = self.dependent_result(text, on, argument)?;
        // The row of a class itself says what its instance holds (`closing(x)`): of an unknown
        // value it says nothing, and `with` would read the instance as what it holds.
        let of_nothing =
            |t: &Ty| (t.obj()).is_some_and(|o| o.class == row.symbol && o.args == Args::None);
        Some(result.filter(|t| !of_nothing(t)))
    }

    /// What `text` gives of the receiver `on` and of the values `argument` says a call passes.
    fn dependent_result(
        &self,
        text: &str,
        on: Option<(&str, &Ty)>,
        argument: impl Fn(&str) -> Option<Ty>,
    ) -> ByArgument {
        let passed = |name: &str, instance| match (argument(name)?, instance) {
            (class, true) => self.instance_of(&class),
            (value, false) => Some(value),
        };
        depends_on_call(text).then(|| row_result(&self.cx.library, text, on, &passed))
    }

    /// The type of what a call binds to the parameter at a position or of a keyword.
    fn passed_ty(&self, call: Passed<'_>, slot: (Option<u8>, Option<&str>)) -> Option<Ty> {
        match resolver::bound_arg(call.args, call.kwargs, call.star_from, slot) {
            BoundArg::Var(v) if !self.is_left_out(v) => self.need(v).ok().flatten().cloned(),
            BoundArg::Var(_) | BoundArg::Unbound | BoundArg::Unpacked => None,
        }
    }

    /// An instance of the project class whose class object `class` is. A library class stays
    /// untyped: a call taking one often gives a value made for it (`get(int, "limit")`).
    fn instance_of(&self, class: &Ty) -> Option<Ty> {
        let project = self.cx.project;
        let (fqn, held) = match class.through_open() {
            Ty::Ref(fqn) => (fqn, project.holds_definition(fqn, self.cx.asker())),
            Ty::Class(fqn) => (fqn, true),
            _ => return None,
        };
        (held && project.is_project_class(fqn))
            .then(|| Ty::inst(fqn.as_str()).opened_as(class.opening()))
    }

    /// The type the type expression in `var` names (`typing.cast`'s first argument): what its
    /// text names as an annotation (a string, `list[Model]`, `Model | None`, an alias), or else
    /// a class object (`Exception`, a local bound to a class, an item of a tuple of classes). A
    /// subscript of a builtin container class whose text names nothing (`list[kind]`) names no
    /// type, though it is an alias of its class.
    pub(super) fn type_form(&self, var: VarId) -> Option<Ty> {
        let cx = self.cx;
        let named = resolver::type_expression_text(self.shape, cx.module, var)
            .and_then(|text| cx.module.resolve_annotation_ty(&text))
            .and_then(|t| cx.project.declared_ty(&t))
            .and_then(|t| t.bind_self(self.self_ty.as_ref()));
        if named.is_some() {
            return named;
        }
        let subscripted_class = match self.shape.inst(self.shape.copy_root(var)).map(|i| &i.kind) {
            Some(InstKind::SubscriptLoad { obj, .. }) => {
                matches!(self.fact(*obj), Fact::Known(Ty::Ref(class)) if crate::types::runtime_generic(&class))
            }
            _ => false,
        };
        if subscripted_class {
            return None;
        }
        match self.fact(var) {
            Fact::Known(Ty::Ref(class) | Ty::Class(class)) => Some(Ty::inst(class)),
            _ => None,
        }
    }
}

impl Fact {
    /// The fact with the classes it names as the catalog names them ([`TypeCtx::listed`]).
    pub(super) fn listed(self, cx: &TypeCtx<'_>) -> Fact {
        match self {
            Fact::Known(t) => Fact::Known(cx.listed(t)),
            fact => fact,
        }
    }
}

impl TypeCtx<'_> {
    /// `t` with a library class that an import names by another public name
    /// (`django.db.models.QuerySet`) under the name the catalog lists it by: the rows of the
    /// class and the project classes deriving from it are found by that one. A read of an object
    /// that only stands for the class (`typing_extensions.NamedTuple`) keeps its own name.
    pub(super) fn listed(&self, t: Ty) -> Ty {
        let listed = |name: &str| {
            (self.kb.class_aliases.get(name).cloned())
                .filter(|_| !self.project.in_project_module(name))
        };
        let named = match t.through_open() {
            Ty::Ref(name) | Ty::Class(name) => {
                heki_kb::stubs::names_a_class(name) && listed(name).is_some()
            }
            t => t.members().iter().any(|o| listed(&o.class).is_some()),
        };
        (named.then(|| t.renamed(&listed)).flatten()).unwrap_or(t)
    }

    /// What the attribute a row of `[[class_attributes]]` types as `row` holds on the class object
    /// `class` (`django.db.models.Manager[Self]`).
    pub(crate) fn class_row(&self, row: &str, class: &str) -> Option<Ty> {
        let instance = Ty::inst(class);
        row_result(&self.library, row, Some((class, &instance)), &|_, _| None)
    }

    /// What an instance of a library class the catalog gives the items of holds
    /// ([`EcosystemEntry::item_type`]).
    pub(super) fn held_item(&self, o: &Obj) -> Elem {
        let row = self.catalog(self.kb.listed_class(&o.class));
        let text = row.and_then(|row| row.item_type.as_deref());
        let held = Ty::Inst(o.clone());
        let on = Some((o.class.as_str(), &held));
        Elem::of(text.and_then(|text| row_result(&self.library, text, on, &|_, _| None)))
    }
}
