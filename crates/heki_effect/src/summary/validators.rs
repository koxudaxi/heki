//! The validators of a pydantic model, which building an instance of it runs: a call of the class
//! (`User(email=...)`) or of a class method that validates an input (`User.model_validate(data)`).

use super::{Call, Callee, Extractor};
use crate::resolver::{FirstParam, MODEL_BASES, Val, Validator};
use crate::{ArgOrigin, BoundCallee, NewArg, NewCond, NewKind};
use heki_ir::InstKind;

impl Extractor<'_> {
    /// The validators the call of `callee`, a library function or a project `__init__`, may run
    /// ([`crate::resolver::TypeCtx::validators_run`]). Whether pydantic runs one depends on
    /// the input and on the others, so heki never takes one for a call that is made.
    pub(super) fn validators_of(&self, callee: &Callee, call: &Call<'_>) -> Vec<BoundCallee> {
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
                BoundCallee {
                    callee: callee.clone(),
                    params,
                    new_params,
                }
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
