//! What building an instance runs besides its `__init__`: the `__new__` of its class, the
//! `__call__` of its metaclass, and the validators of a pydantic model, which a call of the class
//! (`User(email=...)`) runs or one of a class method that validates an input
//! (`User.model_validate(data)`).

use super::{Call, Callee, Extractor, Targets, run_on_worker};
use crate::partial::PartialCall;
use crate::resolver::{FirstParam, MODEL_BASES, Val, Validator};
use crate::{ArgOrigin, BoundCallee, CallSite, CallTarget, NewArg, NewCond, NewKind, Runner};
use heki_ir::{InstKind, VarId};
use heki_kb::OffloadsTo;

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
    /// variable `target` holds. `passed` is what it hands the class, `None` for arguments heki
    /// does not see.
    pub(super) fn unseen_construction<'c>(
        &self,
        (target, class): (VarId, &str),
        (call, passed): (&Call<'c>, Option<&'c PartialCall>),
    ) -> Vec<(Callee, Call<'c>)> {
        if !self.opt_in.callbacks {
            return Vec::new();
        }
        let construction = Call {
            dst: None,
            value: Some(target),
            recv: None,
            recv_var: None,
            args: passed.map_or(&[], |p| &p.args),
            kwargs: passed.map_or(&[], |p| &p.kwargs),
            star_from: passed.map_or(Some(0), |p| p.star_from),
            args_at: None,
            constructs: Some(class.to_owned()),
            method: None,
            ..call.clone()
        };
        let mut calls = self.calls_of_new(class, &construction);
        calls.push((self.callable_callee(target).0, construction));
        calls
    }

    /// Puts the calls recorded beside the written ones from the place `first` on on the worker
    /// `on`, when one runs them.
    pub(super) fn callbacks_run_on(&mut self, on: Option<OffloadsTo>, first: usize) {
        if let Some(on) = on {
            let sites = self.callbacks[first..].chunks_mut(1);
            sites.for_each(|site| run_on_worker(site, on, false));
        }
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
        let new = match method {
            "model_validate_json" | "model_validate_strings" | "parse_raw" => true,
            "model_validate" | "parse_obj" => self.passes_a_dict(call),
            _ => return None,
        };
        let (Val::Ref(class) | Val::Class(class) | Val::Inst(class, _)) =
            self.val(call.recv_var?)?
        else {
            return None;
        };
        Some((class.clone(), new))
    }

    /// Whether the input the call passes first is a dict for certain, so no instance of the model:
    /// a display, or what `dict(...)` gives.
    fn passes_a_dict(&self, call: &Call<'_>) -> bool {
        let input = (call.passed().var((Some(0), Some("obj"))))
            .and_then(|input| self.shape.inst(self.shape.copy_root(input)));
        match input.map(|i| &i.kind) {
            Some(InstKind::DictLiteral { .. }) => true,
            Some(InstKind::Call {
                callee_var: Some(callee),
                ..
            }) => matches!(self.val(*callee), Some(Val::Ref(name)) if name == "builtins.dict"),
            _ => false,
        }
    }
}
