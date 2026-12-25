//! What a class body declares about the instances a constructor builds: the length caps, the
//! frozen fields and the validators of a pydantic model, and the `__init__` a class runs.

use super::stores::CLASS_FIRST_METHODS;
use super::{
    Chase, DefinedOn, Excluded, InitStep, KeyKind, ModuleDecls, PLAIN_BASES, ProjectDecls, TypeCtx,
    decorator_parts, head_of, keyword_bool, sentinels, split_top_level, subscript,
};
use crate::{FuncKey, ModuleInput};
use heki_ast::Branches;
use heki_ir::small::SmallSet;
use heki_ir::walk::FnShape;
use heki_ir::{CheckedLen, FnIndex, InstKind, IrFunction, LastBindings, ModuleConstants};
use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};
use std::rc::Rc;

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
    members: Option<&SmallSet<String>>,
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
    /// By name, how many statements bind or delete it, and where the last of them starts.
    by_name: FxHashMap<&'i str, (usize, u32)>,
}

impl<'i> ClassBinds<'i> {
    pub(super) fn of(f: &'i IrFunction) -> Self {
        let shape = FnShape::new(f);
        let last = LastBindings::of(&shape);
        let mut by_name: FxHashMap<&str, (usize, u32)> = FxHashMap::default();
        for inst in f.blocks.iter().flat_map(|b| &b.insts) {
            let name = match &inst.kind {
                // A class body binds a name as a named copy.
                InstKind::Copy { dst, .. } => f.var_name(*dst),
                InstKind::Delete { name, .. } => Some(name.as_str()),
                _ => None,
            };
            if let Some(name) = name {
                let (count, start) = by_name.entry(name).or_default();
                (*count, *start) = (*count + 1, inst.span.start);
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
                .is_none_or(|&(count, start)| count == 1 && start == ann.span.start)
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

/// The classes a pydantic model derives from, that of version 1 included.
pub(crate) const MODEL_BASES: &[&str] = &[PYDANTIC_MODELS[0], "pydantic.v1.BaseModel"];

/// The modules pydantic hands its validator decorators out of, those of version 1 included.
const PYDANTIC_VALIDATORS: &[&str] = &[
    "pydantic",
    "pydantic.functional_validators",
    "pydantic.class_validators",
    "pydantic.deprecated.class_validators",
    "pydantic.v1",
    "pydantic.v1.class_validators",
];

/// A method a class body has pydantic run when it validates an input for the class
/// ([`super::SparseDecls::validators`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Validator {
    pub class: Box<str>,
    pub name: Box<str>,
    /// What pydantic hands its first parameter.
    pub first: FirstParam,
    /// Declared with a decorator of `pydantic.v1`, which runs the declared function until a
    /// subclass declares one of the same name for the same fields.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub v1: bool,
    /// The fields such a declaration names.
    #[serde(default, skip_serializing_if = "<[_]>::is_empty")]
    pub fields: Box<[Box<str>]>,
    /// It may take the place of the validation of the model, and give an older instance.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub wraps: bool,
}

/// What the first parameter of a method gets ([`TypeCtx::first_param`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FirstParam {
    Class,
    Instance,
    /// The first argument of the call, as pydantic calls a validator with the value alone.
    Argument,
}

/// The most validators of one class heki follows.
const MAX_VALIDATORS: usize = 64;

/// The validators pydantic may run when it builds an instance of a class
/// ([`TypeCtx::validators_run`]).
pub(crate) type ValidatorsRun = Rc<[(FuncKey, Validator)]>;

impl TypeCtx<'_> {
    /// [`super::SparseDecls::validators`] of the module's classes, sorted by class.
    pub(super) fn validators(&self) -> Box<[Validator]> {
        let functions = self.ir().functions.iter();
        let mut found: Vec<Validator> = functions.filter_map(|f| self.validator(f)).collect();
        found.sort_by(|a, b| a.class.cmp(&b.class));
        found.into()
    }

    /// The validator one of its decorators makes of the method `f`.
    fn validator(&self, f: &IrFunction) -> Option<Validator> {
        let class = f.owner_class_qualname.as_deref()?;
        let applied = self.applied(f);
        let (decorator, module, name) = applied.iter().flatten().find_map(|d| {
            let (module, name) = d.object.rsplit_once('.')?;
            let validates = matches!(
                name,
                "field_validator" | "model_validator" | "validator" | "root_validator"
            );
            (validates && PYDANTIC_VALIDATORS.contains(&module)).then_some((d, module, name))
        })?;
        let texts = || (decorator.texts.iter()).map(|(name, text)| (name.as_deref(), &**text));
        let of_model =
            |mode| name == "model_validator" && texts().any(|t| t == (Some("mode"), mode));
        let v1 = module.starts_with("pydantic.v1");
        let fields = texts().filter(|(name, _)| v1 && name.is_none());
        // Pydantic makes a class method of a function whose first parameter is `cls`.
        let takes_class = f.params.first().is_some_and(|p| p.name == "cls")
            || f.has_decorator(&["classmethod"], Branches::Any);
        Some(Validator {
            class: class.into(),
            name: f.name.as_str().into(),
            first: if takes_class {
                FirstParam::Class
            } else if of_model("after") {
                FirstParam::Instance
            } else {
                FirstParam::Argument
            },
            v1,
            fields: fields.map(|(_, field)| field.into()).collect(),
            wraps: name == "model_validator" && !of_model("after") && !of_model("before"),
        })
    }

    /// What the first parameter of the method `f` gets: what pydantic hands a validator, the
    /// class where a decorator says so or Python does ([`CLASS_FIRST_METHODS`]), and else the
    /// instance.
    pub(crate) fn first_param(&self, f: &IrFunction) -> FirstParam {
        if f.has_decorator(&["staticmethod"], Branches::Any) {
            FirstParam::Argument
        } else if let Some(validator) = self.validator(f) {
            validator.first
        } else if f.has_decorator(&["classmethod"], Branches::Any)
            || CLASS_FIRST_METHODS.contains(&f.name.as_str())
        {
            FirstParam::Class
        } else {
            FirstParam::Instance
        }
    }

    /// The validators pydantic may run when it builds an instance of the project class `class`,
    /// `called` or from an input, the first [`MAX_VALIDATORS`] of them: walked once per class of
    /// the module's calls.
    pub(crate) fn validators_run(&self, class: &str, called: bool) -> ValidatorsRun {
        let key = (class.to_owned(), called);
        if let Some(known) = self.validators_run.borrow().get(&key) {
            return known.clone();
        }
        let run = ValidatorsRun::from(self.project.find_validators(class, called));
        (self.validators_run.borrow_mut()).insert(key, run.clone());
        run
    }

    /// Whether the mapping a call validates for the project class `class`, or unless `exact` for a
    /// project subclass, may go further than its entries: with `whole`, pydantic hands it to the
    /// validators; else it calls the class with the entries, but a root model with the mapping.
    /// Of a class with too many subclasses ([`ProjectDecls::every_instance_class`]), it may.
    pub(crate) fn input_goes_on(&self, class: &str, exact: bool, whole: bool) -> bool {
        let stays = |class: &str| match whole {
            true => self.validators_run(class, false).is_empty(),
            false => !self.project.is_root_model(class),
        };
        !match exact {
            true => stays(class),
            false => {
                (self.project).every_instance_class(class, Excluded::NONE, self.asker(), stays)
            }
        }
    }
}

impl ProjectDecls {
    /// Whether the model `class` of pydantic 1 holds one value under `__root__` instead of fields.
    fn is_root_model(&self, class: &str) -> bool {
        let order = self.kept_mro(class, Chase::Reexports).order;
        order.iter().any(|class| {
            self.read(|k| k.note(KeyKind::ClassFact, class));
            (self.class(class)).is_some_and(|decl| decl.members.contains("__root__"))
        })
    }

    /// [`TypeCtx::validators_run`] of `class`, none for a class that is no pydantic model.
    fn find_validators(&self, class: &str, called: bool) -> Vec<(FuncKey, Validator)> {
        let order = self.kept_mro(class, Chase::Reexports).order;
        let mut found = Vec::new();
        let Some(base) = (order.iter()).position(|c| MODEL_BASES.contains(&c.as_str())) else {
            return found;
        };
        let mut declared: FxHashSet<(&str, &[Box<str>])> = FxHashSet::default();
        for (at, class) in order.iter().enumerate() {
            self.read(|k| k.note(KeyKind::ClassFact, class));
            // An `__init__` that names no next one keeps a call of the class from pydantic's.
            let init = (self.class(class)).and_then(|d| d.init_step.as_deref());
            if called && at < base && init == Some(&InitStep::Own) {
                return Vec::new();
            }
            for v in self.class_validators(class) {
                // The nearest declaration of a name replaces the others.
                if !declared.insert((&v.name, &v.fields)) {
                    continue;
                }
                if declared.len() > MAX_VALIDATORS {
                    return found;
                }
                // Pydantic 2 runs what the class holds under the name, pydantic 1 the function
                // the declaration registered.
                let binds = |c: &&String| {
                    (self.class(c)).is_some_and(|decl| decl.members.contains(&*v.name))
                };
                let holder = if v.v1 {
                    Some(class)
                } else {
                    order.iter().find(binds)
                };
                let key = holder.and_then(|c| self.own_method(c, &v.name));
                found.extend(key.map(|key| (key, v.clone())));
            }
        }
        found
    }

    /// The validators the body of the project class `class` declares.
    fn class_validators(&self, class: &str) -> &[Validator] {
        let Some((module, rest)) = self.split_module(class) else {
            return &[];
        };
        let all = module.sparse.as_deref().map_or(&[][..], |s| &s.validators);
        let start = all.partition_point(|v| *v.class < *rest);
        let end = all.partition_point(|v| *v.class <= *rest);
        &all[start..end]
    }
}
