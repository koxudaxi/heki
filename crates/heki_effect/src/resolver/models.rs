//! What a class body declares about the instances a constructor builds: the length caps, the
//! frozen fields and the validators of a pydantic model, and the `__init__` a class runs.

use super::{
    Chase, ClassDecl, DefinedOn, InitStep, KeyKind, ModuleDecls, PLAIN_BASES, ProjectDecls,
    decorator_parts, head_of, keyword_bool, sentinels, split_top_level, subscript,
};
use crate::decorators::{self, PYDANTIC_VALIDATORS};
use crate::{FuncKey, ModuleInput};
use heki_ir::walk::FnShape;
use heki_ir::{BlockId, CheckedLen, FnIndex, InstKind, IrFunction, LastBindings, ModuleConstants};
use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// The pydantic callables whose length cap constructing an instance validates: a field
/// specifier (`Field(max_length=3)`) and a constrained list type (`conlist(str, max_length=3)`).
const PYDANTIC_LEN_CAPS: &[&str] = &[
    "pydantic.Field",
    "pydantic.fields.Field",
    "pydantic.conlist",
    "pydantic.types.conlist",
];

/// The keywords of [`PYDANTIC_LEN_CAPS`] that cap a length: `max_items` is pydantic 1's name,
/// which pydantic 2's `Field` still reads.
const LEN_CAP_KEYWORDS: &[&str] = &["max_length", "max_items"];

/// The subscripted names an annotation may wrap a capped type in and still type the field
/// with it ([`heki_ast::CapCall::heads`]): `Annotated[list[str], Field(max_length=3)]`,
/// `Optional[conlist(str, max_length=3)]`.
const CAP_WRAPPERS: &[&str] = &[
    "typing.Annotated",
    "typing_extensions.Annotated",
    "typing.Optional",
    "typing_extensions.Optional",
];

/// The pydantic classes a model derives from, whose configuration [`ProjectDecls::held_len`]
/// reads.
pub(super) const PYDANTIC_MODELS: &[&str] = &["pydantic.BaseModel", "pydantic.main.BaseModel"];

/// The attribute holding a pydantic model's merged configuration, which each store reads.
pub(super) const MODEL_CONFIG: &str = "model_config";

/// `ClassDecl::field_len_caps` and `ClassDecl::init_len_caps` of the module's classes: the cap
/// of a pydantic `Field(...)` or `conlist(...)` an annotated statement of a class body types
/// the field with ([`heki_ast::len_cap_calls`]: its value, its annotation, inside
/// `Annotated[...]` or `Optional[...]`), an integer literal or a module constant
/// ([`heki_ir::ModuleConstants::ints`]) the class body does not bind, and the attributes a
/// `__post_init__` caps through `self` at every return. Any other cap is `CheckedLen::Unread`.
pub(super) fn len_caps(input: &ModuleInput<'_>, decls: &mut ModuleDecls) {
    let init_names = init_names(input);
    for f in &input.ir.functions {
        if f.is_class_body {
            let members = decls.classes.get(&f.qualname).map(|c| &c.members);
            let imported =
                |dotted: &str, among: &[&str]| imported_among(decls, members, dotted, among);
            let value = |cap: heki_ast::CapValue| match cap {
                heki_ast::CapValue::Int(n) => CheckedLen::At(n),
                // A name the class body binds is that binding.
                heki_ast::CapValue::Name(name) => (members.is_none_or(|m| !m.contains(&name)))
                    .then(|| input.ir.constants.ints.get(&name))
                    .flatten()
                    .map_or(CheckedLen::Unread, |n| {
                        CheckedLen::At(u32::try_from((*n).max(0)).unwrap_or(u32::MAX))
                    }),
                heki_ast::CapValue::Bool(_) | heki_ast::CapValue::Other => CheckedLen::Unread,
            };
            let mut caps: Vec<(Box<str>, CheckedLen, bool)> = Vec::new();
            for a in (f.local_annotations.iter()).filter(|a| !a.target.contains('.')) {
                // A type the module names through `Annotated[...]` metadata, whose validator may
                // cap the field at a length heki does not read.
                let resolve = |head: &str| decls.resolve_dotted(head, true);
                if let Some(head) = head_of(&a.annotation, &resolve)
                    && head.args.is_none()
                    && members.is_none_or(|m| !m.contains(head.head))
                    && decls.metadata_type_names.contains(head.head)
                {
                    caps.push((a.target.as_str().into(), CheckedLen::Unread, false));
                }
                // A module input built from other text than its IR (a unit test's) holds no
                // statement there.
                let Some(text) = input.source.get(a.span.start as usize..a.span.end as usize)
                else {
                    continue;
                };
                if !LEN_CAP_KEYWORDS.iter().any(|k| text.contains(k)) {
                    continue;
                }
                let defaulted = heki_ast::unchecked_default(text, LEN_CAP_KEYWORDS);
                for call in heki_ast::len_cap_calls(text, LEN_CAP_KEYWORDS) {
                    let read = imported(&call.callee, PYDANTIC_LEN_CAPS)
                        && call.heads.iter().all(|h| imported(h, CAP_WRAPPERS));
                    if read {
                        caps.push((a.target.as_str().into(), value(call.cap), defaulted));
                    }
                }
            }
            caps.sort_by(|a, b| a.0.cmp(&b.0));
            // A `def __init__` only type checkers see is none of the class's own.
            let own_init = members.is_some_and(|m| m.contains("__init__"))
                && (decls.classes.get(&f.qualname))
                    .is_none_or(|c| c.defined_on("__init__") != DefinedOn::NoPath);
            let step = init_step(
                f,
                own_init,
                init_names.get(f.qualname.as_str()),
                decls,
                &input.ir.constants,
            );
            if let Some(class) = decls.classes.get_mut(&f.qualname) {
                class.field_len_caps = caps.into();
                class.init_step = step.map(Box::new);
            }
            continue;
        }
        let (Some(owner), Some(receiver)) = (&f.owner_class_qualname, f.params.first()) else {
            continue;
        };
        if f.name != "__post_init__"
            || f.has_decorator(&["staticmethod", "classmethod"], heki_ast::Branches::Any)
        {
            continue;
        }
        let caps = FnIndex::new(f, &input.ir.constants).attr_len_caps_at_returns(receiver.var);
        if let Some(class) = decls.classes.get_mut(owner) {
            class.init_len_caps = (caps.into_iter())
                .map(|(attr, cap)| (attr.into_boxed_str(), cap))
                .collect();
        }
    }
}

/// The pydantic callables that give a field its settings (`Field(frozen=True)`).
const PYDANTIC_FIELDS: &[&str] = &["pydantic.Field", "pydantic.fields.Field"];

/// Whether `dotted`, a name written in the body of a class binding `members`, is an import of one
/// of `among` ([`len_caps`], [`field_is_frozen`]): a name the class body binds is no import.
fn imported_among(
    decls: &ModuleDecls,
    members: Option<&BTreeSet<String>>,
    dotted: &str,
    among: &[&str],
) -> bool {
    let head = dotted.split('.').next().unwrap_or(dotted);
    !members.is_some_and(|m| m.contains(head))
        && (decls.fixed_import_dotted(dotted)).is_some_and(|fqn| among.contains(&fqn.as_str()))
}

/// The names a class body binds or deletes, for its annotated assignments.
pub(super) struct ClassBinds<'i> {
    shape: FnShape<'i>,
    last: LastBindings,
    /// By name, how many statements bind or delete it, and where the last of them is.
    by_name: FxHashMap<&'i str, (usize, u32, BlockId)>,
}

impl<'i> ClassBinds<'i> {
    pub(super) fn of(f: &'i IrFunction) -> Self {
        let shape = FnShape::new(f);
        let last = LastBindings::of(&shape);
        let mut by_name: FxHashMap<&str, (usize, u32, BlockId)> = FxHashMap::default();
        let insts = f
            .blocks
            .iter()
            .flat_map(|b| b.insts.iter().map(move |i| (b.id, i)));
        for (block, inst) in insts {
            let name = match &inst.kind {
                // A class body binds a name as a named copy, and a method or a class it
                // defines as the closure itself.
                InstKind::Copy { dst, .. } | InstKind::MakeClosure { dst, .. } => f.var_name(*dst),
                InstKind::Delete { name, .. } => Some(name.as_str()),
                _ => None,
            };
            if let Some(name) = name {
                let last = by_name.entry(name).or_insert((0, 0, block));
                *last = (last.0 + 1, inst.span.start, block);
            }
        }
        Self {
            shape,
            last,
            by_name,
        }
    }

    /// Whether the statement of `ann` alone decides what its name is once the body has run:
    /// every path runs it, and no other statement binds or deletes the name (`number: int =
    /// Field(0, frozen=True)`, then `number = Field(0)`).
    pub(super) fn decides(&self, ann: &heki_ir::LocalAnnotation) -> bool {
        self.last.always_runs(&self.shape, ann.block)
            && (self.by_name.get(ann.target.as_str()))
                .is_none_or(|&(count, start, _)| count == 1 && start == ann.span.start)
    }

    /// Whether one statement binds `name`, on every path through the body.
    fn binds_once(&self, name: &str) -> bool {
        (self.by_name.get(name)).is_some_and(|&(count, _, block)| {
            count == 1 && self.last.always_runs(&self.shape, block)
        })
    }
}

/// Whether the class-body annotation `ann` of the class `qualname` gives a pydantic field
/// `frozen=True` for good ([`ClassDecl::field_frozen`]): every call passing `frozen` at the
/// places that type the field ([`heki_ast::len_cap_calls`]) is a pydantic `Field` of the value or
/// of the top-level `Annotated` and passes `True`, and heki reads every metadata item of that
/// `Annotated` (a string, a pydantic or `annotated_types` call) and its value (no name or call
/// but a `Field`): a name, a `**` mapping, a union or another call may bring a `frozen` that
/// comes later or wins, and the store stays a write.
pub(super) fn field_is_frozen(
    source: &str,
    ann: &heki_ir::LocalAnnotation,
    qualname: &str,
    decls: &ModuleDecls,
) -> bool {
    let text = source.get(ann.span.start as usize..ann.span.end as usize);
    let Some(text) = text.filter(|t| t.contains("frozen") && !t.contains("**")) else {
        return false;
    };
    let members = decls.classes.get(qualname).map(|c| &c.members);
    let imported = |dotted: &str, among: &[&str]| imported_among(decls, members, dotted, among);
    let annotated =
        |head: &str| imported(head, &["typing.Annotated", "typing_extensions.Annotated"]);
    let calls = heki_ast::len_cap_calls(text, &["frozen"]);
    let metadata =
        subscript(&ann.annotation).filter(|_| split_top_level(&ann.annotation, '|').len() == 1);
    let readable = metadata.is_none_or(|(head, inner)| {
        !annotated(head)
            || split_top_level(inner, ',').iter().skip(1).all(|item| {
                let item = item.trim();
                item.is_empty()
                    || item.starts_with(['"', '\''])
                    || item.split_once('(').is_some_and(|(callee, _)| {
                        imported(callee, PYDANTIC_FIELDS)
                            || decls.fixed_import_dotted(callee).is_some_and(|f| {
                                f.starts_with("annotated_types.")
                                    || f.starts_with("pydantic.") && !f.contains("FieldInfo")
                            })
                    })
            })
    });
    let at_places = |c: &heki_ast::CapCall| match &c.heads[..] {
        [] => true,
        [head] => annotated(head) && metadata.is_some_and(|(h, _)| h == head),
        _ => false,
    };
    // A name or a call as the value may be a `Field(frozen=False)` that wins over the metadata.
    let value = (text.split_once(ann.annotation.as_str())).map_or("", |(_, rest)| {
        rest.trim_start().trim_start_matches('=').trim_start()
    });
    let plain = value.is_empty()
        || !value.starts_with(|c: char| c.is_alphabetic() || c == '_' || c == '(')
        || ["True", "False", "None"]
            .iter()
            .any(|k| value.starts_with(k))
        || value
            .split_once('(')
            .is_some_and(|(callee, _)| imported(callee, PYDANTIC_FIELDS));
    readable
        && plain
        && !calls.is_empty()
        && calls.iter().all(|c| {
            at_places(c)
                && imported(&c.callee, PYDANTIC_FIELDS)
                && c.cap == heki_ast::CapValue::Bool(true)
        })
}

/// By class qualname, what the `__init__` methods of the class name: `(__init__,
/// __post_init__)` (`super().__init__(...)`, `self.__post_init__()`), for [`init_step`].
fn init_names<'i>(input: &'i ModuleInput<'_>) -> FxHashMap<&'i str, (bool, bool)> {
    let mut out: FxHashMap<&str, (bool, bool)> = FxHashMap::default();
    for f in &input.ir.functions {
        let Some(owner) = f
            .owner_class_qualname
            .as_deref()
            .filter(|_| f.name == "__init__")
        else {
            continue;
        };
        let names = |name: &str| {
            (f.blocks.iter().flat_map(|b| &b.insts)).any(|i| match &i.kind {
                InstKind::MethodCall { method, .. } => method == name,
                InstKind::Call { callee, .. } => callee.rsplit('.').next() == Some(name),
                InstKind::AttrLoad { attr, .. } => attr == name,
                _ => false,
            })
        };
        let entry = out.entry(owner).or_default();
        entry.0 |= names("__init__");
        entry.1 |= names("__post_init__");
    }
    out
}

/// `ClassDecl::init_step` of the class whose body is `body`, which has an `__init__` of its own
/// when `own_init`, whose `def __init__` methods name what `names` says ([`init_names`]; `None`
/// when the body binds `__init__` to another value). A stdlib `@dataclass` keeps an `__init__`
/// of the class's own and adds none with `init=False`; another decorator of the standard
/// library leaves the `__init__` alone.
fn init_step(
    body: &IrFunction,
    own_init: bool,
    names: Option<&(bool, bool)>,
    decls: &ModuleDecls,
    constants: &ModuleConstants,
) -> Option<InitStep> {
    let mut step = match (own_init, names) {
        (false, _) => None,
        (true, Some(&(false, false))) => Some(InitStep::Own),
        (true, Some(&(true, false))) => Some(InitStep::NamesInit),
        (true, _) => Some(InitStep::Open),
    };
    for d in &body.decorators {
        let (head, args) = decorator_parts(d);
        let made = match decls.resolve_dotted(head, true).as_deref() {
            Some("dataclasses.dataclass")
                if own_init || keyword_bool(args, "init") == Some(false) =>
            {
                continue;
            }
            Some("dataclasses.dataclass") if sentinels::init_left_on(args, constants) => {
                InitStep::StdDataclass
            }
            Some("pydantic.dataclasses.dataclass") if !own_init => InitStep::PydanticDataclass,
            Some(fqn)
                if fqn != "dataclasses.dataclass"
                    && fqn
                        .rsplit_once('.')
                        .is_some_and(|(m, _)| heki_env::is_stdlib_module(m)) =>
            {
                continue;
            }
            _ => InitStep::Open,
        };
        step = step.max(Some(made));
    }
    step
}

/// Whether the class `fqn`, which is no project class, runs no length check a subclass
/// declares: `object`, or a class of the standard library, which calls no `__post_init__`
/// and validates no field specifier.
pub(super) fn runs_no_subclass_check(fqn: &str) -> bool {
    PLAIN_BASES.contains(&fqn)
        || (fqn.rsplit_once('.'))
            .is_some_and(|(m, _)| m == "builtins" || heki_env::is_stdlib_module(m))
}

/// The classes a pydantic model derives from, those of version 1 included.
pub(crate) const MODEL_BASES: &[&str] = &[
    PYDANTIC_MODELS[0],
    PYDANTIC_MODELS[1],
    "pydantic.v1.BaseModel",
    "pydantic.v1.main.BaseModel",
];

/// The validators a class body declares ([`super::SparseDecls::validators`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClassValidators {
    pub class: Box<str>,
    pub validators: Box<[Validator]>,
    /// The fields of those validators the body declares without a default.
    #[serde(default, skip_serializing_if = "<[_]>::is_empty")]
    pub required: Box<[RequiredField]>,
}

/// A method pydantic runs when it validates an input for the class.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Validator {
    pub name: Box<str>,
    pub runs: ValidatorRuns,
    /// Declared with the decorators of pydantic 1 (`validator`, `root_validator`), which it also
    /// runs as version 1 does.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub v1: bool,
    /// Imported from `pydantic.v1`, whose models alone run it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub from_v1: bool,
    /// The fields it validates; `*` is each field.
    #[serde(default, skip_serializing_if = "<[_]>::is_empty")]
    pub fields: Box<[Box<str>]>,
}

/// When pydantic runs a [`Validator`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ValidatorRuns {
    /// On the instance it validated, also one it is handed (`model_validator(mode="after")`).
    After,
    /// On an input that is no instance of the model yet (`mode="before"`, `root_validator`).
    Before,
    /// As [`Self::Before`], in place of the validation of the model, which it may skip.
    ModelWrap,
    /// On the input of one of its fields, which a field with a default may leave out.
    Field,
    /// As [`Self::Field`], in place of the other validators of the field.
    FieldReplacing,
    /// Unknown: a computed mode or field name, a validator of each item, or another decorator
    /// beside it.
    Open,
}

/// A field a class body declares without a default.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequiredField {
    pub name: Box<str>,
    /// The annotation allows `None` or any value: pydantic 1 gives such a field the default
    /// `None`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub optional: bool,
    /// What the names of its annotation name.
    pub types: Box<[Box<str>]>,
}

/// Whether `name` is `pydantic.v1` or a name under it.
fn is_v1(name: &str) -> bool {
    (name.strip_prefix("pydantic.v1")).is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
}

/// The input a pydantic model is built from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ModelInput {
    /// Values of the fields.
    New,
    /// Perhaps an instance of the model, which only its [`ValidatorRuns::After`] validators see.
    Unknown,
}

/// A validator a construction may run ([`ProjectDecls::validators_run`]).
pub(crate) struct ValidatorRun {
    pub validator: FuncKey,
    /// It has run whenever the construction ends normally.
    pub always: bool,
    /// Its first parameter is the instance built, not the class.
    pub on_instance: bool,
}

/// The methods a class may bind to build its instances another way than pydantic does.
const VALIDATION_HOOKS: &[&str] = &["__init__", "__new__", "__get_pydantic_core_schema__"];

/// The most validators of one class whose runs heki follows.
const MAX_VALIDATORS: usize = 64;

/// [`super::SparseDecls::validators`] of the module's classes, sorted by class.
pub(super) fn record_validators(input: &ModuleInput<'_>, decls: &mut ModuleDecls) {
    let mut by_class: FxHashMap<&str, Vec<Validator>> = FxHashMap::default();
    for f in &input.ir.functions {
        if let Some(owner) = f.owner_class_qualname.as_deref()
            && let Some(validator) = validator(f, decls)
        {
            by_class.entry(owner).or_default().push(validator);
        }
    }
    if by_class.is_empty() {
        return;
    }
    let mut found: Vec<ClassValidators> = Vec::new();
    for body in input.ir.functions.iter().filter(|f| f.is_class_body) {
        let Some(mut validators) = by_class.remove(body.qualname.as_str()) else {
            continue;
        };
        let binds = ClassBinds::of(body);
        // A method another statement of the body binds again, or only some paths bind.
        for v in validators.iter_mut().filter(|v| !binds.binds_once(&v.name)) {
            v.runs = ValidatorRuns::Open;
        }
        let validated: FxHashSet<&str> = validators
            .iter()
            .flat_map(|v| v.fields.iter().map(|f| &**f))
            .collect();
        let required = (body.local_annotations.iter())
            .filter(|a| validated.contains(a.target.as_str()) && binds.decides(a))
            .filter_map(|a| required_field(input.source, a, &body.qualname, decls))
            .collect();
        found.push(ClassValidators {
            class: body.qualname.as_str().into(),
            validators: validators.into(),
            required,
        });
    }
    found.sort_by(|a, b| a.class.cmp(&b.class));
    decls.sparse.get_or_insert_with(Box::default).validators = found.into();
}

/// The validator the method `f` of a class body is, when one of its decorators makes it one.
fn validator(f: &IrFunction, decls: &ModuleDecls) -> Option<Validator> {
    let mut found: Option<Validator> = None;
    let mut others = false;
    for d in &f.decorators {
        let made = decls.decorator_symbol(d).and_then(|symbol| {
            let (module, name) = symbol.rsplit_once('.')?;
            let made = (PYDANTIC_VALIDATORS.contains(&module)).then(|| validator_of(name, d))??;
            Some(Validator {
                from_v1: is_v1(module),
                ..made
            })
        });
        others |= match made {
            Some(made) => found.replace(made).is_some(),
            None => !decorators::is(d, decls, |k| {
                matches!(k.name, "classmethod" | "staticmethod")
            }),
        };
    }
    let found = found?;
    Some(Validator {
        name: f.name.as_str().into(),
        runs: if others {
            ValidatorRuns::Open
        } else {
            found.runs
        },
        ..found
    })
}

/// The validator the decorator `text`, pydantic's `decorator`, makes of a method, without its
/// name. `None` for a function of pydantic that makes none.
fn validator_of(decorator: &str, text: &str) -> Option<Validator> {
    use ValidatorRuns::{After, Before, Field, FieldReplacing, ModelWrap, Open};
    let (strings, keywords) = heki_ast::literal_arguments(text).unwrap_or_default();
    let passed = |name: &str| {
        let keyword = keywords.iter().find(|(k, _)| k == name);
        keyword.map(|(_, value)| value.as_deref().unwrap_or_default())
    };
    let runs = match (decorator, passed("mode")) {
        ("root_validator", _) => Before,
        ("validator" | "field_validator", _) if strings.is_empty() => Open,
        ("validator", _) if passed("each_item").is_none_or(|v| v == "False") => Field,
        ("field_validator", None | Some("after" | "before")) => Field,
        ("field_validator", Some("wrap" | "plain")) => FieldReplacing,
        ("model_validator", Some("after")) => After,
        ("model_validator", Some("before")) => Before,
        ("model_validator", Some("wrap")) => ModelWrap,
        ("validator" | "field_validator" | "model_validator", _) => Open,
        _ => return None,
    };
    Some(Validator {
        name: Box::default(),
        runs,
        v1: matches!(decorator, "validator" | "root_validator"),
        from_v1: false,
        fields: strings.iter().map(|s| s.as_str().into()).collect(),
    })
}

/// The field the annotation `ann` of the class `class` declares without a default
/// ([`heki_ast::required_field`]), when heki knows what each name of its type names. A type named
/// through `Annotated` may bring a default in its metadata.
fn required_field(
    source: &str,
    ann: &heki_ir::LocalAnnotation,
    class: &str,
    decls: &ModuleDecls,
) -> Option<RequiredField> {
    let text = source.get(ann.span.start as usize..ann.span.end as usize)?;
    let field = heki_ast::required_field(text)?;
    let members = decls.classes.get(class).map(|c| &c.members);
    let specified = (field.specifier.as_deref())
        .is_none_or(|callee| imported_among(decls, members, callee, PYDANTIC_FIELDS));
    let types: Box<[Box<str>]> = (field.names.iter())
        .map(|name| {
            let head = name.split('.').next().unwrap_or(name);
            let own = members.is_some_and(|m| m.contains(head));
            (!own)
                .then(|| decls.resolve_dotted(name, true))?
                .map(Box::from)
        })
        .collect::<Option<_>>()?;
    let any = ["typing.Optional", "typing.Any", "builtins.object"];
    (specified && !types.iter().any(|t| &**t == "typing.Annotated")).then(|| RequiredField {
        name: ann.target.as_str().into(),
        optional: field.none || types.iter().any(|t| any.contains(&&**t)),
        types,
    })
}

impl ProjectDecls {
    /// The validators pydantic may run when it builds an instance of the project class `class`
    /// from `input`. Empty for a class that is no pydantic model, and past [`MAX_VALIDATORS`].
    pub(crate) fn validators_run(&self, class: &str, input: ModelInput) -> Vec<ValidatorRun> {
        let kept = self.kept_mro(class, Chase::Reexports);
        let is_base = |c: &String| MODEL_BASES.contains(&c.as_str());
        if !kept.order.iter().any(is_base) {
            return Vec::new();
        }
        let is_model = |c: &str| self.mro(c).iter().any(is_base);
        let of_v1 = kept.order.iter().any(|c| is_v1(c));
        let classes: Vec<(&String, Option<&ClassDecl>)> = (kept.order.iter())
            .filter(|c| !is_base(c))
            .map(|c| {
                self.read(|k| k.note(KeyKind::ClassFact, c));
                (c, self.class(c))
            })
            .collect();
        // Pydantic's own `__init__` validates, and heki reads every class that may say otherwise.
        let validates = !kept.switched
            && classes.iter().all(|(c, decl)| {
                decl.map_or(PLAIN_BASES.contains(&c.as_str()), |d| {
                    !(VALIDATION_HOOKS.iter()).any(|hook| d.members.contains(*hook))
                        && (input == ModelInput::New || is_model(c))
                })
            });
        let mut found: Vec<(FuncKey, &Validator, bool)> = Vec::new();
        for (at, (class, _)) in classes.iter().enumerate() {
            // A class before this one along the MRO binds the name again.
            let rebound = |name: &str| {
                (classes[..at].iter().filter_map(|(_, d)| *d)).any(|d| d.members.contains(name))
            };
            let Some((module, own)) = self.class_validators(class) else {
                continue;
            };
            for v in own.validators.iter().filter(|v| !rebound(&v.name)) {
                if found.len() == MAX_VALIDATORS {
                    return Vec::new();
                }
                // An input without the field raises.
                let given = |field: &RequiredField| {
                    v.fields.contains(&field.name)
                        && !rebound(&field.name)
                        && !(v.v1 && field.optional)
                        && field.types.iter().all(|t| self.brings_no_default(t))
                };
                let runs = match v.runs {
                    ValidatorRuns::After => true,
                    ValidatorRuns::Before | ValidatorRuns::ModelWrap => input == ModelInput::New,
                    ValidatorRuns::Field | ValidatorRuns::FieldReplacing => {
                        input == ModelInput::New && own.required.iter().any(given)
                    }
                    ValidatorRuns::Open => false,
                };
                let key = FuncKey {
                    module: module.to_owned(),
                    qualname: format!("{}.{}", own.class, v.name),
                };
                // Pydantic 1 collects the validators of models alone.
                let collected = v.from_v1 == of_v1 && (!v.v1 || is_model(class));
                found.push((key, v, runs && collected));
            }
        }
        // A validator in place of the validation of the model or of a field may skip the others.
        let skipped = |v: &Validator| {
            (found
                .iter()
                .filter(|(_, other, _)| !std::ptr::eq(*other, v)))
            .any(|(_, other, _)| match other.runs {
                ValidatorRuns::ModelWrap | ValidatorRuns::Open => true,
                ValidatorRuns::FieldReplacing => {
                    (v.fields.iter()).any(|f| other.fields.iter().any(|o| o == f || &**o == "*"))
                }
                _ => false,
            })
        };
        (found.iter())
            .map(|(key, v, runs)| ValidatorRun {
                always: validates && *runs && !skipped(v),
                on_instance: v.runs == ValidatorRuns::After
                    && self.function_decl(key).is_some_and(|d| !d.is_classmethod),
                validator: key.clone(),
            })
            .collect()
    }

    /// The validators the body of the project class `class` declares, and its module.
    fn class_validators(&self, class: &str) -> Option<(&str, &ClassValidators)> {
        let (module, rest) = self.split_module(class)?;
        let all = &module.sparse.as_deref()?.validators;
        let at = all.binary_search_by(|v| (*v.class).cmp(rest)).ok()?;
        Some((&module.module_name, &all[at]))
    }

    /// Whether the type `name` names in an annotation gives a field no default: a class. A type
    /// alias may hold one in the metadata of an `Annotated`.
    fn brings_no_default(&self, name: &str) -> bool {
        runs_no_subclass_check(name)
            || name.starts_with("pydantic.")
            || self.is_project_class(&self.canonical(name))
    }
}
