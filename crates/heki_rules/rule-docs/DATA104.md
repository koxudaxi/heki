## What it does
Checks the regular expressions pydantic compiles when it builds a model: a string literal passed
as `pattern` to `Field`, `StringConstraints` or `constr` in a field of a model class, in its
value or in its annotation (`Annotated[str, StringConstraints(pattern=...)]`). pydantic compiles
it with the engine the model's configuration chooses: the Rust `regex` crate unless
`regex_engine` is `"python-re"`. The Rust engine has no look-around and no backreferences, so a
pattern such as `^(?!draft-)` or `^(\w)\1$` makes the model raise `SchemaError` when it is
built, which is usually when its module is imported.

The configuration is read along the model's bases: the class keywords and the `model_config` of
each project class (a dict display or a `ConfigDict(...)` call), merged as pydantic merges it. A
class's own setting decides, else its direct bases' merged configurations in the order the class
statement names them, a later base overriding an earlier one. A base that is no pydantic model
(a mixin) gives the `model_config` of the first class along its own MRO that binds one, as an
attribute lookup does, and its bases are not merged. A model whose configuration
chooses `"python-re"` is not checked here.

This rule is opt-in: select it by its code.

## What a report states

A report states that the Rust `regex` crate refuses the pattern, with the crate's own reason,
and that the model building with it raises.

Its premises:

- **Pattern argument**: the literal is the `pattern` argument of a call of a library callable
  the catalog lists as taking a regular expression, named through an import of the module.
- **Default engine**: the model's merged configuration leaves `regex_engine` unset or sets it to
  `"rust-regex"`, and heki reads every base the merge reaches short of `pydantic.BaseModel`.
  Open in a heuristic report: a library base other than `BaseModel`, `RootModel` or a class of
  the standard library, a `Config` class, unpacked keywords, or a `model_config` heki does not
  read whole.
- **Engine refuses**: the parser of the `regex` crate refuses it. Every pydantic-core since
  2.14.1 (pydantic 2.5) builds with `regex` 1.10 or later, which gives the same verdict;
  older ones refuse more.

Not part of the claim: the size limit of the compiled program, which a very large repetition
passes.

## Why is this bad?
The model cannot be built: its module fails at import, or the first use fails when the model
defers its build.

## Example
```python
from pydantic import BaseModel, Field


class Release(BaseModel):
    tag: str = Field(pattern=r"^(?!draft-)")  # DATA104
```

Use instead:
```python
from pydantic import BaseModel, ConfigDict, Field


class Release(BaseModel):
    model_config = ConfigDict(regex_engine="python-re")

    tag: str = Field(pattern=r"^(?!draft-)")
```

## Fix safety
No automatic fix.

## Known limitations
Patterns handed to Python's `re` (`re.compile`, a model choosing `"python-re"`) are not checked
yet, nor patterns held in module constants or passed outside a model class body.
