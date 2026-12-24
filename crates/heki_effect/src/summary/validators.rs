//! The validators of a pydantic model, which building an instance of it runs: a call of the class
//! (`User(email=...)`) or of a class method that validates an input (`User.model_validate(data)`).

use super::{Call, Extractor};
use crate::resolver::{MODEL_BASES, ModelInput, Val, ValidatorRun};
use crate::{ArgOrigin, BoundCallee, NewArg, NewCond, NewKind};
use heki_ir::{BlockId, InstKind, VarId};

impl Extractor<'_> {
    /// The validators the call of the library function `symbol` may run
    /// ([`crate::resolver::ProjectDecls::validators_run`]), each with whether it runs whenever
    /// the call returns: not where the call may leave it out, or may build another class than
    /// the one it names (`cls(...)`).
    pub(super) fn validators_of(
        &self,
        bb: BlockId,
        symbol: &str,
        call: &Call<'_>,
    ) -> Vec<(BoundCallee, bool)> {
        let Some((class, named, input)) = self.validated(bb, symbol, call) else {
            return Vec::new();
        };
        let bound = |run: ValidatorRun| {
            // Of what pydantic hands a validator, heki follows the new instance alone.
            let params = if run.on_instance {
                vec![self.made_instance(call, input == ModelInput::New)]
            } else {
                Vec::new()
            };
            let callee = run.validator;
            (BoundCallee { callee, params }, run.always && named)
        };
        let runs = self.cx.project.validators_run(&class, input);
        runs.into_iter().map(bound).collect()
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

    /// The project class whose instance the call builds, whether the call names it, and what it
    /// builds it from.
    fn validated(
        &self,
        bb: BlockId,
        symbol: &str,
        call: &Call<'_>,
    ) -> Option<(String, bool, ModelInput)> {
        let names = |v: VarId| matches!(self.val(v), Some(Val::Ref(_)));
        if let Some(class) = &call.constructs {
            let named = call.value.or(call.recv_var).is_some_and(names);
            return Some((class.clone(), named, ModelInput::New));
        }
        let method =
            (MODEL_BASES.iter()).find_map(|base| symbol.strip_prefix(base)?.strip_prefix('.'))?;
        let input = match method {
            "model_validate_json" | "model_validate_strings" => ModelInput::New,
            // An option of `parse_raw` lets it unpickle an instance.
            "parse_raw" if call.kwargs.is_empty() => ModelInput::New,
            "model_validate" | "parse_obj" if self.passes_a_dict(bb, call) => ModelInput::New,
            "model_validate" | "parse_obj" | "parse_raw" => ModelInput::Unknown,
            _ => return None,
        };
        let recv = call.recv_var?;
        let (Val::Ref(class) | Val::Class(class) | Val::Inst(class, _)) = self.val(recv)? else {
            return None;
        };
        Some((class.clone(), names(recv), input))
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
