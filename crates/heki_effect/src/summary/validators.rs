//! What building an instance runs besides its `__init__`: the `__new__` of its class, the
//! `__call__` of its metaclass, and the validators of a pydantic model, which a call of the class
//! (`User(email=...)`) runs or one of a class method that validates an input
//! (`User.model_validate(data)`).

use super::{Call, Callee, Extractor, HeldKeywords, Passed, Targets};
use crate::resolver::{FirstParam, MODEL_BASES, Val, Validator};
use crate::{ArgOrigin, BoundCallee, CallSite, CallTarget, NewArg, NewCond, NewKind, Runner};
use heki_ast::Span;
use heki_ir::VarId;
use heki_kb::FieldValues;

/// The calls the construction of an instance makes, the validators it runs, and the construction
/// itself where a library method makes it.
pub(super) type Construction<'c> = (
    Vec<(Callee, Call<'c>)>,
    Vec<(CallTarget, Targets)>,
    Option<CallSite>,
);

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
            args_at: None,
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
    /// resolves to `callee`, passing `passed`: a class, or a library method that builds one.
    /// `constructs`: whether the site of a project `__init__` is recorded as a construction, which
    /// records the validators too ([`Self::call`]).
    pub(super) fn handed_construction<'c>(
        &self,
        (callable, callee, constructs): (VarId, &Callee, bool),
        passed: Passed<'c>,
        (span, loop_depth): (Span, u16),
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
        let built = match callee {
            Callee::External(symbol) if new.is_none() => self.built_receiver(symbol, &call),
            _ => None,
        };
        let validators = match callee {
            Callee::Project(..) if constructs => Vec::new(),
            _ => self.validators_of(callee, &call),
        };
        let site =
            |class| CallSite::project(self.key.clone(), span, loop_depth, Vec::new(), Some(class));
        (new.unwrap_or_default(), validators, built.map(site))
    }

    /// Where the library method `symbol`, called on what `model` holds, takes the fields of the
    /// instance it builds from: `None` for a method that builds none, and where a class of the
    /// project may run a method of its own instead ([`FieldValues::through`]).
    pub(super) fn builder(&self, symbol: &str, model: &Val) -> Option<&FieldValues> {
        let fields = self.cx.catalog(symbol)?.builds_receiver.as_deref()?;
        let library = |class: &str| !self.cx.project.binds_before_model(class, &fields.through);
        (fields.through.is_empty() || self.cx.every_model(model, library)).then_some(fields)
    }

    /// The validators the call of `callee`, a library function or a project `__init__`, may run
    /// ([`crate::resolver::TypeCtx::validators_run`]). Whether pydantic runs one depends on
    /// the input and on the others, so heki never takes one for a call that is made.
    pub(super) fn validators_of(
        &self,
        callee: &Callee,
        call: &Call<'_>,
    ) -> Vec<(CallTarget, Targets)> {
        let Some((class, new)) = self.validated(callee, call) else {
            return Vec::new();
        };
        let runs = (self.cx).validators_run(&class, call.constructs.is_some());
        let (project, asker) = (self.cx.project, self.cx.asker());
        if runs.is_empty() {
            return Vec::new();
        }
        let new = new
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
                let validator = BoundCallee {
                    callee: callee.clone(),
                    params,
                    new_params,
                };
                (CallTarget::Project(vec![validator]), Targets::Incomplete)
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

    /// The project class the call validates an input for, and whether that input is no instance
    /// of the class, which pydantic would hand on.
    fn validated(&self, callee: &Callee, call: &Call<'_>) -> Option<(String, bool)> {
        let symbol = match callee {
            Callee::External(symbol) => symbol.as_str(),
            _ => "",
        };
        if let Some(class) = &call.constructs {
            // `object.__new__(User)` validates nothing.
            return (!symbol.ends_with(".__new__")).then(|| (class.clone(), true));
        }
        let method =
            (MODEL_BASES.iter()).find_map(|base| symbol.strip_prefix(base)?.strip_prefix('.'))?;
        let model = self.val(call.recv_var?)?;
        let new = match method {
            "model_validate_json" | "model_validate_strings" | "parse_raw" => true,
            "parse_file" if self.builder(symbol, model).is_some() => true,
            "model_validate" | "parse_obj" => (call.passed().var((Some(0), Some("obj"))))
                .is_some_and(|input| self.is_a_dict(input)),
            _ => return None,
        };
        let (Val::Ref(class) | Val::Class(class) | Val::Inst(class, _)) = model else {
            return None;
        };
        Some((class.clone(), new))
    }
}
