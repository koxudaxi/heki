//! What building an instance runs besides its `__init__`: the `__new__` of its class, the
//! `__call__` of its metaclass, and the validators of a pydantic model, which a call of the class
//! (`User(email=...)`) runs or one of a class method that validates an input
//! (`User.model_validate(data)`).

use super::{Call, Callee, Extractor, HeldKeywords, Passed, Targets};
use crate::resolver::{FirstParam, MODEL_BASES, Val, Validator};
use crate::{
    ArgOrigin, BoundCallee, CallSite, CallTarget, FuncKey, NewArg, NewCond, NewKind, Runner,
};
use heki_ast::Span;
use heki_ir::VarId;
use heki_kb::FieldValues;

/// The class methods of a model that validate an input.
const VALIDATING: &[&str] = &[
    "model_validate",
    "model_validate_json",
    "model_validate_strings",
    "parse_obj",
    "parse_raw",
    "parse_file",
];

/// The calls the construction of an instance makes, and the validators it runs.
pub(super) type Construction<'c> = (Vec<(Callee, Call<'c>)>, Vec<(CallTarget, Targets)>);

/// What makes the instance where a library method builds one of the class it is called on
/// ([`Extractor::maker`]).
pub(super) enum Maker<'k> {
    /// The library alone, which takes the values of the fields from there.
    Library(&'k FieldValues),
    /// Methods of the project the library calls to make it, and whether they bind the class.
    Project(Vec<FuncKey>, bool),
}

/// Whether the library method `symbol` is a class method of a model that validates an input.
fn validates(symbol: &str) -> bool {
    let method = |base: &&str| symbol.strip_prefix(*base)?.strip_prefix('.');
    (MODEL_BASES.iter().find_map(method)).is_some_and(|m| VALIDATING.contains(&m))
}

/// The class of the model `value` holds, the one after `super()` too, and whether it is exactly
/// that class.
fn model_of(value: &Val) -> Option<(&str, bool)> {
    match value {
        Val::Ref(class) => Some((class, true)),
        Val::Inst(class, reach) => Some((class, reach.is_exact())),
        Val::Class(class) | Val::Super(class) => Some((class, false)),
        Val::Union(_) | Val::OneOf(_) | Val::Open(_) => None,
    }
}

/// The call `site` as one of a validator, which pydantic makes.
pub(super) fn run(site: CallSite) -> CallSite {
    CallSite {
        runner: Runner::Validation { on_worker: false },
        ..site
    }
}

impl Extractor<'_> {
    /// The calls of the project's `__new__` and of its metaclass's `__call__` that the
    /// construction `call` of `class` runs, for the rules that follow the calls the code does not
    /// write ([`Self::apart`]).
    pub(super) fn calls_of_new<'c>(&self, class: &str, call: &Call<'c>) -> Vec<(Callee, Call<'c>)> {
        // `super().__new__(cls)` is no call of the class.
        if !self.opt_in.callbacks || call.method == Some("__new__") {
            return Vec::new();
        }
        let project = self.cx.project;
        let run = [
            project.metaclass_call(class),
            project.mro_definition(class, "__new__", false),
        ];
        let call = Call {
            dst: None,
            recv: None,
            recv_var: None,
            constructs: None,
            method: None,
            is_awaited: false,
            ..call.clone()
        };
        (run.into_iter().flatten())
            .map(|f| (Callee::Project(vec![f], true), call.clone()))
            .collect()
    }

    /// The calls an API makes for `call` constructing instances of the class `class`, which the
    /// variable `target` holds, of arguments heki does not see.
    pub(super) fn unseen_construction<'c>(
        &self,
        (target, class): (VarId, &str),
        call: &Call<'c>,
    ) -> Vec<(Callee, Call<'c>)> {
        if !self.opt_in.callbacks {
            return Vec::new();
        }
        let construction = Call {
            dst: None,
            value: Some(target),
            recv: None,
            recv_var: None,
            args: &[],
            kwargs: &[],
            star_from: Some(0),
            args_at: None,
            constructs: Some(class.to_owned()),
            method: None,
            ..call.clone()
        };
        let mut calls = self.calls_of_new(class, &construction);
        calls.push((self.callable_callee(target).0, construction));
        calls
    }

    /// What building an instance runs besides an `__init__` where an API calls `callable`, which
    /// resolves to `callee`, passing `passed`: a class, or a class method of a model.
    pub(super) fn handed_construction<'c>(
        &self,
        (callable, callee): (VarId, &Callee),
        passed: Passed<'c>,
        span: Span,
    ) -> Construction<'c> {
        if !self.opt_in.callbacks {
            return Construction::default();
        }
        // What `*` unpacks binds no parameter heki knows.
        let known =
            (passed.star_from).map_or(passed.args.len(), |s| passed.args.len().min(usize::from(s)));
        let call = Call {
            dst: None,
            value: Some(callable),
            recv: None,
            recv_var: passed.recv,
            args: &passed.args[..known],
            kwargs: passed.kwargs,
            star_from: passed.star_from,
            args_at: None,
            is_awaited: false,
            recv_is_self: false,
            constructs: self.class_called(callable),
            per_item: None,
            held: HeldKeywords::NONE,
            span,
            member: None,
            method: None,
        };
        let new = (call.constructs.as_deref()).map(|class| self.calls_of_new(class, &call));
        let validators = self.validators_of(callee, &call);
        (new.unwrap_or_default(), validators)
    }

    /// What makes the instance where the library method `symbol` is called on `model`. The library
    /// looks up the methods it goes through ([`FieldValues::through`]) on the class: each is its
    /// own method, or the first that is not decides. `None` for a method that builds nothing, and
    /// where the class binds one of the names to an object that is neither.
    pub(super) fn maker(&self, symbol: &str, model: &Val) -> Option<Maker<'_>> {
        let fields = self.cx.catalog(symbol)?.builds_receiver.as_deref()?;
        let (library, _) = symbol.rsplit_once('.')?;
        let class = match model {
            Val::Super(class) => Val::Class(class.clone()),
            model => model.clone(),
        };
        // A class body binding the name to an object heki does not name leaves the library's method
        // as the target.
        let replaced = |method: &str| {
            model_of(model)
                .is_none_or(|(c, _)| self.cx.project.binds_unnamed(c, method, false, true))
        };
        for method in &fields.through {
            match self.cx.resolve_method(Some(&class), method) {
                Callee::External(found)
                    if found == format!("{library}.{method}") && !replaced(method) => {}
                Callee::Project(methods, binds) => return Some(Maker::Project(methods, binds)),
                _ => return None,
            }
        }
        Some(Maker::Library(fields))
    }

    /// Whether the library method `symbol`, called on `model`, may keep the mapping it takes the
    /// `fields` from, or hand it to code of the project ([`crate::resolver::TypeCtx::input_goes_on`]).
    pub(super) fn hands_input_on(&self, symbol: &str, model: &Val, fields: &FieldValues) -> bool {
        validates(symbol)
            && model_of(model).is_none_or(|(class, exact)| {
                self.cx.input_goes_on(class, exact, fields.only_from_dict)
            })
    }

    /// The validators the call of `callee`, a library function or a project `__init__`, may run
    /// ([`crate::resolver::TypeCtx::validators_run`]), or the method of the project that a library
    /// method calls instead of building the instance itself. Whether pydantic runs one depends on
    /// the input and on the others, so heki never takes one for a call that is made.
    pub(super) fn validators_of(
        &self,
        callee: &Callee,
        call: &Call<'_>,
    ) -> Vec<(CallTarget, Targets)> {
        let Some(class) = self.validated(callee, call) else {
            return Vec::new();
        };
        let run = |callee: &FuncKey, params: Vec<ArgOrigin>, new_params: u64| {
            let bound = BoundCallee {
                callee: callee.clone(),
                params,
                new_params,
            };
            (CallTarget::Project(vec![bound]), Targets::Incomplete)
        };
        if let Callee::External(symbol) = callee
            && call.constructs.is_none()
        {
            match self.maker(symbol, &Val::Ref(class.clone())) {
                Some(Maker::Library(_)) => {}
                Some(Maker::Project(methods, binds)) => {
                    let first = u64::from(binds);
                    return methods.iter().map(|m| run(m, Vec::new(), first)).collect();
                }
                None => return Vec::new(),
            }
        }
        let runs = (self.cx).validators_run(&class, call.constructs.is_some());
        let (project, asker) = (self.cx.project, self.cx.asker());
        if runs.is_empty() {
            return Vec::new();
        }
        // Pydantic hands an instance it is passed on.
        let builds = |s: &String| self.built_receiver(s, call).is_some();
        let new = (call.constructs.is_some() || matches!(callee, Callee::External(s) if builds(s)))
            && !runs.iter().any(|(_, v)| v.wraps)
            && !project.may_reuse_instances(&class, asker);
        // Of what pydantic hands a validator, heki follows the new instance alone.
        let handed = |v: &Validator| match v.first {
            FirstParam::Instance => (vec![self.made_instance(call, new)], u64::from(new)),
            FirstParam::Class => (Vec::new(), 1),
            FirstParam::Argument => (Vec::new(), 0),
        };
        (runs.iter())
            .map(|(callee, v)| {
                let (params, new_params) = handed(v);
                run(callee, params, new_params)
            })
            .collect()
    }

    /// What a construction binds to the `self` of a method run on the object it makes: a new
    /// object, or, unless `new`, perhaps one the class handed out before.
    pub(super) fn made_instance(&self, call: &Call<'_>, new: bool) -> ArgOrigin {
        let (class, exact) = call.dst.map_or((None, false), |made| self.class_line(made));
        ArgOrigin {
            new_object: if new {
                NewArg::New {
                    kind: NewKind::Own,
                    cond: NewCond::default(),
                }
            } else {
                NewArg::Old
            },
            class,
            exact,
            ..ArgOrigin::default()
        }
    }

    /// The project class the call validates an input for.
    fn validated(&self, callee: &Callee, call: &Call<'_>) -> Option<String> {
        let symbol = match callee {
            Callee::External(symbol) => symbol.as_str(),
            _ => "",
        };
        if let Some(class) = &call.constructs {
            // `object.__new__(User)` validates nothing.
            return (!symbol.ends_with(".__new__")).then(|| class.clone());
        }
        let model = self.val(call.recv_var?)?;
        (validates(symbol).then(|| model_of(model))?).map(|(class, _)| class.to_owned())
    }
}
