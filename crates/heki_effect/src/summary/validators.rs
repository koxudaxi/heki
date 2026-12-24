//! The validators of a pydantic model, which building an instance of it runs: a call of the class
//! (`User(email=...)`) or of a class method that validates an input (`User.model_validate(data)`).

use super::{Call, Extractor};
use crate::resolver::{FirstParam, MODEL_BASES, Val, Validator};
use crate::{ArgOrigin, BoundCallee, NewArg, NewCond, NewKind};
use heki_ir::{BlockId, InstKind};

impl Extractor<'_> {
    /// The validators the call of the library function `symbol` may run
    /// ([`crate::resolver::TypeCtx::validators_run`]). Whether pydantic runs one depends on
    /// the input and on the others, so heki never takes one for a call that is made.
    pub(super) fn validators_of(
        &self,
        bb: BlockId,
        symbol: &str,
        call: &Call<'_>,
    ) -> Vec<BoundCallee> {
        let Some((class, new)) = self.validated(bb, symbol, call) else {
            return Vec::new();
        };
        let runs = self.cx.validators_run(&class);
        let (project, asker) = (self.cx.project, self.cx.asker());
        let new = new
            && !runs.iter().any(|(_, v)| v.wraps)
            && !project.may_reuse_instances(&class, asker);
        // Of what pydantic hands a validator, heki follows the new instance alone.
        let params = |v: &Validator| match v.first {
            FirstParam::Instance => vec![self.made_instance(call, new)],
            FirstParam::Class | FirstParam::Argument => Vec::new(),
        };
        (runs.iter())
            .map(|(callee, v)| BoundCallee {
                callee: callee.clone(),
                params: params(v),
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
    fn validated(&self, bb: BlockId, symbol: &str, call: &Call<'_>) -> Option<(String, bool)> {
        if let Some(class) = &call.constructs {
            // `object.__new__(User)` validates nothing.
            return (!symbol.ends_with(".__new__")).then(|| (class.clone(), true));
        }
        let method =
            (MODEL_BASES.iter()).find_map(|base| symbol.strip_prefix(base)?.strip_prefix('.'))?;
        let new = match method {
            "model_validate_json" | "model_validate_strings" | "parse_raw" => true,
            "model_validate" | "parse_obj" => self.passes_a_dict(bb, call),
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
    /// a display, what `dict(...)` gives, or a value whose class the code states.
    fn passes_a_dict(&self, bb: BlockId, call: &Call<'_>) -> bool {
        const DICT: &str = "builtins.dict";
        let Some(input) = call.passed().var((Some(0), Some("obj"))) else {
            return false;
        };
        match self
            .shape
            .inst(self.shape.copy_root(input))
            .map(|i| &i.kind)
        {
            Some(InstKind::DictLiteral { .. }) => true,
            Some(InstKind::Call {
                callee_var: Some(callee),
                ..
            }) => matches!(self.val(*callee), Some(Val::Ref(name)) if name == DICT),
            _ => {
                let value = self.narrowed.certain_val_at(bb, input, &self.types);
                matches!(value, Some(Val::Inst(class, _)) if class == DICT)
            }
        }
    }
}
