//! Which calls build an instance of a class of the project ([`Extractor::build`]), and what
//! building one runs: the `__call__` of the metaclass, `__new__`, `__init__`, the `__post_init__`
//! of a dataclass ([`Extractor::calls_of_building`]), and the validators of a pydantic model
//! ([`Extractor::validators_of`]).

use super::{Call, Callee, Extractor, HeldKeywords, Passed, Targets};
use crate::resolver::{self, FirstParam, InitStep, MODEL_BASES, Val, Validator};
use crate::{
    ArgOrigin, BoundCallee, CallSite, CallTarget, FuncKey, NewArg, NewCond, NewKind, Runner,
};
use heki_ast::Span;
use heki_ir::VarId;
use heki_kb::{ClassCode, FieldValues};

/// An instance a call builds ([`Extractor::build`]).
pub(super) struct Build {
    /// The project class.
    class: String,
    /// The class object a library calls, `None` for `callee` itself.
    of: Option<Val>,
    /// What the call runs of the class.
    runs: ClassCode,
    /// Whether the instance is new for certain: a library may hand on an input that is one.
    new: bool,
    /// Whether the method of the library builds it: a class of the project may bind one of those
    /// it goes by ([`FieldValues::through`]).
    by_library: bool,
}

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
    /// The instance of a project class that `call` of `callee` builds: by calling the class, by a
    /// library method called on the class or on an instance (`EcosystemEntry::builds_receiver`), by
    /// copying an object ([`Self::copied_class`]), or by replacing its fields
    /// ([`Self::replaced_class`]). `object.__new__(User)` only makes the object.
    pub(super) fn build(&self, callee: &Callee, call: &Call<'_>) -> Option<Build> {
        let built = |class: String, runs| Build {
            of: Some(Val::Class(class.clone())),
            class,
            runs,
            new: true,
            by_library: true,
        };
        let symbol = match callee {
            Callee::External(symbol) => symbol.as_str(),
            _ => "",
        };
        if let Some(class) = &call.constructs {
            let bare = call.method == Some("__new__") || symbol.ends_with(".__new__");
            let called = || Build {
                of: None,
                ..built(class.clone(), ClassCode::Call)
            };
            return (!bare).then(called);
        }
        let Some(fields) = self.cx.catalog(symbol)?.builds_receiver.as_deref() else {
            return match resolver::replace_protocol(symbol) {
                Some(how) => Some(built(self.replaced_class(how, call)?, ClassCode::Call)),
                None => Some(built(self.copied_class(symbol, call)?, ClassCode::New)),
            };
        };
        let model = self.val(call.recv_var?)?.closed();
        let (Val::Ref(class) | Val::Class(class) | Val::Inst(class, _)) = model else {
            return None;
        };
        if !self.cx.project.is_project_class(class) {
            return None;
        }
        let input = (call.passed()).var((fields.arg, fields.param.as_deref()));
        // The attributes of an object that is no dict are read into the fields.
        let project = self.cx.project;
        let object = fields.only_from_dict
            && matches!(input.and_then(|input| self.val(input)), Some(Val::Inst(of, _))
                if MODEL_BASES.contains(&of.as_str())
                    || project.is_project_class(of) && !project.is_typed_dict(of));
        let by_library = self.builder(symbol, model).is_some();
        Some(Build {
            class: class.clone(),
            of: Some(match model {
                Val::Ref(_) => model.clone(),
                _ => Val::Class(class.clone()),
            }),
            // `parse_file` hands what it read to `cls.parse_obj` in both versions, and heki does not
            // know what one of the project runs.
            runs: if !by_library && symbol.ends_with(".parse_file") {
                ClassCode::New
            } else if object {
                ClassCode::Validators
            } else {
                fields.runs
            },
            new: !fields.only_from_dict || input.is_some_and(|input| self.is_a_dict(input)),
            by_library,
        })
    }

    /// The project class whose instance `call` of `callee` makes for certain, by `object.__new__`
    /// too.
    pub(super) fn constructed(&self, callee: &Callee, call: &Call<'_>) -> Option<String> {
        let built = || self.build(callee, call).filter(|b| b.new && b.by_library);
        (call.constructs.clone()).or_else(|| Some(built()?.class))
    }

    /// The calls that building an instance makes of the project's code where `call` of `callee`
    /// builds one, for the rules that follow the calls the code does not write ([`Self::apart`]).
    /// The `__init__` a call of the class runs is among them only where `call` has no site of its
    /// own (`unseen`).
    pub(super) fn calls_of_building<'c>(
        &self,
        callee: &Callee,
        call: &Call<'c>,
        unseen: bool,
    ) -> Vec<(Callee, Call<'c>)> {
        let built = (self.opt_in.callbacks).then(|| self.build(callee, call));
        let Some(build) = built.flatten().filter(|build| build.by_library) else {
            return Vec::new();
        };
        let (project, class) = (self.cx.project, build.class.as_str());
        let called = build.of.is_none();
        // A library passes the class arguments heki does not see, as a generated `__init__` does
        // its `__post_init__`.
        let on_the_instance = Call {
            dst: None,
            value: None,
            recv: None,
            recv_var: None,
            args: &[],
            kwargs: &[],
            star_from: Some(0),
            args_at: None,
            is_awaited: false,
            recv_is_self: false,
            constructs: Some(class.to_owned()),
            method: Some("__init__"),
            held: HeldKeywords::NONE,
            ..call.clone()
        };
        let new = match called {
            true => Call {
                dst: None,
                args_at: None,
                recv: None,
                recv_var: None,
                constructs: None,
                method: None,
                is_awaited: false,
                ..call.clone()
            },
            false => Call {
                constructs: None,
                ..on_the_instance.clone()
            },
        };
        let metaclass = called.then(|| project.metaclass_call(class)).flatten();
        let mut calls: Vec<_> = [metaclass, project.mro_definition(class, "__new__", false)]
            .into_iter()
            .flatten()
            .map(|f| (Callee::Project(vec![f], true), new.clone()))
            .collect();
        if build.runs == ClassCode::Call {
            let init = match &build.of {
                Some(class) => Some(self.cx.resolve_call(Some(class))),
                None => unseen.then(|| callee.clone()),
            };
            let init = init.filter(|init| matches!(init, Callee::Project(..)));
            let post_init = (self.post_init(class)).map(|f| Callee::Project(vec![f], true));
            let runs = init.into_iter().chain(post_init);
            calls.extend(runs.map(|f| (f, on_the_instance.clone())));
        }
        calls
    }

    /// The `__post_init__` a construction of `class` runs: the first class along the MRO whose
    /// `__init__` calls no next one has one that `@dataclass` generated, which calls the method if
    /// that class has one, as the instance finds it.
    fn post_init(&self, class: &str) -> Option<FuncKey> {
        let project = self.cx.project;
        let hook = |class: &str| project.mro_definition(class, "__post_init__", false);
        let generated = project.mro_of(class).into_iter().find_map(|c| {
            let decl = project.class_decl(&c)?;
            let generated = match decl.init_step.as_deref()? {
                InitStep::NamesInit => return None,
                InitStep::Own => false,
                InitStep::StdDataclass | InitStep::PydanticDataclass => true,
                // Another decorator beside `@dataclass`.
                InitStep::Open => decl.dataclass.is_some() && !decl.members.contains("__init__"),
            };
            Some(generated && hook(&c).is_some())
        });
        generated.unwrap_or(false).then(|| hook(class)).flatten()
    }

    /// What building an instance runs besides an `__init__` that the call has a site of, where an
    /// API or a function of the project calls `callable`, which resolves to `callee`: a class, or a
    /// library method that builds one. `passed`: what it is called with, `None` where heki does
    /// not see it and records no call of `callee`. `constructs`: whether the site of a project
    /// `__init__` is recorded as a construction, which records the validators too ([`Self::call`]).
    pub(super) fn handed_construction<'c>(
        &self,
        (callable, callee, constructs): (VarId, &Callee, bool),
        passed: Option<Passed<'c>>,
        (span, loop_depth): (Span, u16),
    ) -> Construction<'c> {
        let unseen = passed.is_none();
        let passed = passed.unwrap_or(Passed::written(&[], &[], Some(0)));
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
        let built = (unseen || call.constructs.is_none())
            .then(|| self.constructed(callee, &call))
            .flatten();
        let validators = match callee {
            Callee::Project(..) if constructs => Vec::new(),
            _ if !self.opt_in.callbacks => Vec::new(),
            _ => self.validators_of(callee, &call),
        };
        let site =
            |class| CallSite::project(self.key.clone(), span, loop_depth, Vec::new(), Some(class));
        let calls = self.calls_of_building(callee, &call, unseen);
        (calls, validators, built.map(site))
    }

    /// The project class of the object a call of the copy protocol `symbol`
    /// ([`resolver::copy_protocol_depth`]) makes a new instance of: its argument's, when the
    /// protocol copies the attributes there ([`resolver::ProjectDecls::copy_of`]). A hook of the
    /// project making the copy (`__copy__`, `__deepcopy__`, `__reduce_ex__`, a `copyreg`
    /// registration) decides what it returns, a deep copy handed a `memo` returns what the memo
    /// already holds for the original, and an object of no class heki knows, or one `*` or `**`
    /// unpacking passes, may be of any class: none is a construction here.
    fn copied_class(&self, symbol: &str, call: &Call<'_>) -> Option<String> {
        use resolver::BoundArg;
        let depth = resolver::copy_protocol_depth(symbol)?;
        let passed = |index: u8, keyword: &str| call.passed().bound((Some(index), Some(keyword)));
        let memo = depth == heki_kb::CopyDepth::Deep && passed(1, "memo") != BoundArg::Unbound;
        let BoundArg::Var(original) = passed(0, "x") else {
            return None;
        };
        if memo {
            return None;
        }
        let Val::Inst(class, _) = self.val(original)?.tied() else {
            return None;
        };
        let project = self.cx.project;
        let copied = project.is_project_class(class)
            && project.copy_of(class, depth, self.cx.kb) == resolver::CopyMade::Attributes;
        copied.then(|| class.clone())
    }

    /// The project class of the object a replace (`how`, [`resolver::replace_protocol`]) makes
    /// a new instance of by calling the original's class ([`resolver::ProjectDecls::replace_constructs`]):
    /// the original's, passed first by position. An object of no class heki knows, or one `*`
    /// unpacking passes, may be of any class. The changes bind fields by keyword, as a call of
    /// the class does, also from a `**` mapping.
    fn replaced_class(&self, how: resolver::Replace, call: &Call<'_>) -> Option<String> {
        let at = (Some(0), None);
        let resolver::BoundArg::Var(original) =
            resolver::bound_arg(call.args, call.kwargs, call.star_from, at)
        else {
            return None;
        };
        let Val::Inst(class, _) = self.val(original)?.tied() else {
            return None;
        };
        let project = self.cx.project;
        let built = project.is_project_class(class) && project.replace_constructs(class, how);
        built.then(|| class.clone())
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
        // The construction that runs this `__init__` runs the validators.
        let inner = call.method == Some("__init__");
        let build = self.build(callee, call).filter(|_| !inner);
        let Some(Build {
            class, runs, new, ..
        }) = build
        else {
            return Vec::new();
        };
        if runs == ClassCode::New {
            return Vec::new();
        }
        let runs = (self.cx).validators_run(&class, new && runs == ClassCode::Call);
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
}
