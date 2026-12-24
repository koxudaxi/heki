//! What the decorators of a function leave of a call of it. `@d def f` is `f = d(f)`: the name `d`
//! is read as the callee of any other call is, in the scope holding the `def`, and so is every
//! name in its options ([`TypeCtx::applied`]). A decorator of the table says itself what it keeps
//! ([`Decorator`]); of a project function, completion records the wrapper it gives ([`Wrapper`]).

use super::decorated::{Returned, returned};
use super::forwarded::Cells;
use super::{
    Asker, Chase, DecoratorUse, ModuleDecls, ProjectDecls, Symbol, TypeCtx, is_overload,
    is_summarized_function,
};
use crate::ThroughDecorators;
use crate::decorators::{self, Decorator};
use crate::fs_paths::call_operands;
use crate::lambdas::name_path;
use crate::types::Ty;
use heki_ir::walk::{Answer, Budget, Def, FnShape, Visit, reach};
use heki_ir::{
    BlockId, FnIndex, FunctionId, FunctionKind, GlobalStores, InstKind, IrFunction, ModuleIr,
    PathReader, Paths, Progress, Terminator, VarId,
};
use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};

/// A module function that gives one wrapper of the function it decorates, and what a call of the
/// wrapper runs ([`super::SparseDecls::wrappers`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Wrapper {
    pub decorator: Box<str>,
    /// A call that ends normally has run a plain function to its normal end, during the call and
    /// on its thread.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub runs_plain: bool,
    /// The same for a coroutine function: the call gives an awaitable, and once awaiting that
    /// ends normally the coroutine was awaited to its normal end, in the same task.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub runs_coroutine: bool,
}

/// A decorator as the scope holding the `def` evaluates it ([`TypeCtx::applied`]).
pub(crate) struct Applied {
    /// The object its name gives, by its fqn.
    pub object: String,
    /// It is called with its options (`@d(...)`).
    called: bool,
    /// The strings its call is passed, by position (`None`) or by keyword.
    pub texts: Vec<(Option<String>, String)>,
    /// What heki knows that object does, where a call of the name runs it for certain.
    known: Option<Known>,
}

enum Known {
    /// A row of the table, and whether a call that returns has run the body under the options
    /// passed.
    Library(&'static Decorator, bool),
    Project(Wrapper),
}

/// The decorators of the functions of a module, `None` for one whose name is not one the module
/// binds or the scope imports (a parameter, a name a class body binds, a value it computes).
pub(super) type AppliedByFunction = FxHashMap<FunctionId, Box<[Option<Applied>]>>;

impl<'a> TypeCtx<'a> {
    /// What the decorators of `f`, a function of the module, leave of a call of it. A call that
    /// returns has run the body when every decorator is a row of the table that says so or a
    /// project function whose wrapper does, and none is written above one that gives a
    /// descriptor. Calling a generator function runs none of its body.
    pub(crate) fn through_decorators(&self, f: &IrFunction) -> ThroughDecorators {
        if self.all_keep(f, |row| row.keeps_return) {
            return ThroughDecorators::AsWritten;
        }
        let known = (self.applied(f).iter()).map(|d| d.as_ref()?.known.as_ref());
        let runs = |(at, d): (usize, Option<&Known>)| match (d, f.kind) {
            (Some(Known::Library(row, runs)), _) => *runs && (at == 0 || !row.gives_descriptor()),
            (Some(Known::Project(w)), FunctionKind::Async) => w.runs_coroutine,
            (Some(Known::Project(w)), _) => w.runs_plain,
            (None, _) => false,
        };
        let has_body = matches!(f.kind, FunctionKind::Sync | FunctionKind::Async);
        if has_body && known.enumerate().all(runs) {
            ThroughDecorators::RunsBody
        } else {
            ThroughDecorators::MayReplace
        }
    }

    /// Whether each decorator of `f` is a row of the table that has `keep`.
    pub(crate) fn all_keep(&self, f: &IrFunction, keep: impl Fn(&Decorator) -> bool) -> bool {
        let row = |d: &Applied| matches!(&d.known, Some(Known::Library(row, _)) if keep(row));
        (self.applied(f).iter()).all(|d| d.as_ref().is_some_and(row))
    }

    /// The decorators of `f` as written, from the outermost one.
    pub(crate) fn applied(&self, f: &IrFunction) -> &[Option<Applied>] {
        if f.decorators.is_empty() {
            return &[];
        }
        &self.applied.get_or_init(|| self.apply_all())[&f.id]
    }

    /// Records what completion finds of the decorators of the module.
    pub(super) fn record_decorators(&self, decls: &mut ModuleDecls) {
        let defined = |f: &&IrFunction| is_summarized_function(f) && !is_overload(f);
        for f in self.ir.functions.iter().filter(defined) {
            let Some(decl) = decls.functions.get_mut(&f.qualname) else {
                continue;
            };
            for d in self.applied(f) {
                let (object, called) = d.as_ref().map_or(("", false), |d| (&d.object, d.called));
                let object = object.into();
                let one = DecoratorUse { object, called };
                if !decorators::keeps_arguments(&one.object, called)
                    && !decl.call_arguments.contains(&one)
                {
                    decl.call_arguments.push(one);
                }
            }
        }
        let (wrappers, validators) = (self.wrappers(), self.validators());
        if !(wrappers.is_empty() && validators.is_empty()) {
            let sparse = decls.sparse.get_or_insert_with(Box::default);
            (sparse.wrappers, sparse.validators) = (wrappers, validators);
        }
    }

    fn apply_all(&self) -> AppliedByFunction {
        let stores = GlobalStores::of(&self.ir.functions);
        let mut scopes: FxHashMap<FunctionId, FnShape<'a>> = FxHashMap::default();
        let decorated = (self.ir.functions.iter()).filter(|f| !f.decorators.is_empty());
        let read = |f: &'a IrFunction| {
            let holder = f.enclosing.unwrap_or(self.ir.module_fn);
            let scope =
                (scopes.entry(holder)).or_insert_with(|| FnShape::new(self.ir.function(holder)));
            let names = Names {
                cx: self,
                scope,
                stores: &stores,
            };
            let apply = |at| match decorator_value(self.ir, f, at) {
                Some(value) => names.decorators(value),
                None => vec![None],
            };
            (f.id, (0..f.decorators.len()).flat_map(apply).collect())
        };
        decorated.map(read).collect()
    }

    /// [`super::SparseDecls::wrappers`] of the module: the functions no decorator and no other
    /// definition of the name replaces, each `return` of which gives one function defined in it.
    /// Only `functools.wraps` may stand on that, which hands it back.
    fn wrappers(&self) -> Box<[Wrapper]> {
        let ir = self.ir;
        let mut cells = Cells::new(ir);
        let own = |f: &&'a IrFunction| {
            f.enclosing == Some(ir.module_fn)
                && f.decorators.is_empty()
                && !self.defined_more_than_once(&f.qualname)
        };
        let mut found: Vec<Wrapper> = (ir.functions.iter().filter(own))
            .filter_map(|f| {
                let (w, name) = wrapper_of(f, ir, &mut cells)?;
                if w.decorators.len() > 1 || !self.all_keep(w, |row| row.name == "wraps") {
                    return None;
                }
                let (runs_plain, runs_coroutine) = runs_wrapped(w, name, ir);
                (runs_plain || runs_coroutine).then(|| Wrapper {
                    decorator: f.qualname.as_str().into(),
                    runs_plain,
                    runs_coroutine,
                })
            })
            .collect();
        found.sort_by(|a, b| a.decorator.cmp(&b.decorator));
        found.into()
    }
}

/// What the names a scope holding a `def` reads for its decorators give.
struct Names<'c, 'a> {
    cx: &'c TypeCtx<'a>,
    scope: &'c FnShape<'a>,
    stores: &'c GlobalStores<'a>,
}

impl Names<'_, '_> {
    fn made(&self, v: VarId) -> Option<&InstKind> {
        Some(&self.scope.inst(self.scope.copy_root(v))?.kind)
    }

    /// The decorator `value` holds, or each of a conditional one (`@a if c else b`), which is one
    /// of them.
    fn decorators(&self, value: VarId) -> Vec<Option<Applied>> {
        match self.scope.def(value) {
            // The builder names the value of one itself (`.ifexpr_3`).
            Def::Phi(b, i)
                if self
                    .scope
                    .f
                    .var_name(value)
                    .is_some_and(|n| n.starts_with('.')) =>
            {
                let branches = self.scope.f.block(b).phis[i as usize].incoming.iter();
                let branch = |v| {
                    Some(Applied {
                        known: None,
                        ..self.decorator(v)?
                    })
                };
                branches.map(|(_, v)| branch(*v)).collect()
            }
            _ => vec![self.decorator(value)],
        }
    }

    /// The decorator `value` holds: a name, or a call of one passing its options (`@d(...)`).
    fn decorator(&self, value: VarId) -> Option<Applied> {
        let call = self.made(value).filter(|k| callee(k).is_some());
        let (name, member) = call.and_then(callee).unwrap_or((value, None));
        let (object, certain) = self.named_object(name, member)?;
        let known = match self.cx.called_symbol(&object) {
            _ if !certain => None,
            Symbol::External => decorators::applied_symbol(&object, call.is_some())
                .map(|row| Known::Library(row, self.library_runs(&object, call, row))),
            _ if call.is_none() => (self.cx.project.wrapper(&object).cloned()).map(Known::Project),
            _ => None,
        };
        let (_, args, options, _) = call.and_then(call_operands).unwrap_or_default();
        let passed = args
            .iter()
            .map(|v| (None, *v))
            .chain(options.iter().cloned());
        let text = |(name, v)| Some((name, self.scope.str_const(v)?.to_owned()));
        Some(Applied {
            object,
            called: call.is_some(),
            texts: passed.filter_map(text).collect(),
            known,
        })
    }

    /// The object the value `v` of the scope, or its attribute `member`, names as a callee, and
    /// whether a call runs that object for certain. A decorator may run while the module loads: a
    /// name the module binds twice may hold either object then.
    fn named_object(&self, v: VarId, member: Option<&str>) -> Option<(String, bool)> {
        let (value, attrs) = name_path(self.scope, v)?;
        let root = self.scope.copy_root(value);
        let made = self.scope.inst(root);
        let name = match made.map(|i| &i.kind) {
            Some(InstKind::LoadGlobal { name, .. }) => name,
            _ if self.scope.f.is_module_body => {
                let named = self.scope.f.var_name(value);
                named.or_else(|| self.scope.f.var_name(root))?
            }
            Some(InstKind::Import { .. }) => "",
            _ => return None,
        };
        let (base, mut spelled) = match name {
            "" => {
                let span = made?.span;
                let target = self.cx.import_target(span)?.to_owned();
                (self.cx.import_type(span)?, target)
            }
            name => (
                self.cx.global(name),
                format!("{}.{name}", self.cx.module_name()),
            ),
        };
        // An attribute of an object that is not a definition goes by where the module holds that.
        let object = |ty: &Ty, path: &str| match ty.through_open() {
            Ty::Ref(object) => object.clone(),
            _ => path.to_owned(),
        };
        let mut read = object(&base, &spelled);
        for attr in attrs.into_iter().chain(member) {
            read = format!("{read}.{attr}");
            read = object(&self.cx.named(&read), &read);
            spelled = format!("{spelled}.{attr}");
        }
        let bound = self.stores.binds(name);
        let project = self.cx.project;
        let certain = (!bound && read.strip_prefix("builtins.") == Some(name))
            || (!bound || self.stores.once(name))
                && project.is_only(&spelled, !name.is_empty(), &read, self.cx.asker());
        Some((read, certain))
    }

    /// Whether a call through the row `row`, the library decorator `named` with the options of
    /// `call`, that returns has run the body: each option is one that leaves it so, and is a
    /// constant, or a name of the decorator's own library or a call of one with such arguments.
    /// Any other object may be code that changes what the library does.
    fn library_runs(&self, named: &str, call: Option<&InstKind>, row: &Decorator) -> bool {
        let Some(without) = row.runs else {
            return false;
        };
        let Some((_, args, options, unpacked)) = call.and_then(call_operands) else {
            return true;
        };
        let own = |v, member| {
            self.named_object(v, member)
                .is_some_and(|(object, certain)| {
                    certain
                        && object.split('.').next() == named.split('.').next()
                        && matches!(self.cx.called_symbol(&object), Symbol::External)
                })
        };
        let passed = |args: &[VarId], options: &[(Option<String>, VarId)]| -> Vec<VarId> {
            let named = options.iter().map(|(_, v)| *v);
            args.iter().copied().chain(named).collect()
        };
        let foreign = reach(
            &Budget::of_function("resolver::applied", self.scope.f),
            passed(args, options),
            |v, next| {
                if let Some((_, args, options, _)) = self.made(v).and_then(call_operands) {
                    next.extend(passed(args, options));
                }
            },
            |v| match self.made(v) {
                Some(InstKind::Const { .. }) => Visit::Prune,
                Some(k) if callee(k).is_some_and(|(name, member)| own(name, member)) => {
                    Visit::Expand
                }
                _ if own(v, None) => Visit::Prune,
                _ => Visit::Stop(()),
            },
        );
        let named = (options.iter()).map(|(k, _)| k.as_deref().unwrap_or_default());
        let mut taken = named.chain((!args.is_empty()).then_some(""));
        unpacked.is_none()
            && taken.all(|option| !without.contains(&option))
            && matches!(foreign, Answer::Known(None))
    }
}

impl ProjectDecls {
    /// Whether the name `spelled` holds the object `object` whenever the code `asker` names reads
    /// it, `bare` for a name of the module that reads it ([`Chase::Exact`]).
    fn is_only(&self, spelled: &str, bare: bool, object: &str, asker: Asker) -> bool {
        (self.follow(spelled, Chase::Exact(asker, bare))).is_some_and(|f| f.name == object)
            && !self.call_rebound(object, asker)
    }

    /// What the module function `function` gives for a function it decorates.
    fn wrapper(&self, function: &str) -> Option<&Wrapper> {
        let (module, name) = self.split_module(function)?;
        let all = &module.sparse.as_deref()?.wrappers;
        let at = (all.binary_search_by(|w| (*w.decorator).cmp(name))).ok()?;
        Some(&all[at])
    }
}

/// The value of the decorator `at` of `f`, computed by the scope holding the `def`. `None` where
/// that lowers the statement more than once (a `finally` body, once per way into it).
fn decorator_value(ir: &ModuleIr, f: &IrFunction, at: usize) -> Option<VarId> {
    let (holder, span) = (f.enclosing?, *f.decorator_spans.get(at)?);
    let uses = &ir.statement_uses;
    let start = uses.partition_point(|u| (u.0, u.2.start) < (holder, span.start));
    let mut found = (uses[start..].iter()).take_while(|u| (u.0, u.2) == (holder, span));
    found.next().filter(|_| found.next().is_none()).map(|u| u.1)
}

/// What the call `kind` calls: a value, or the attribute of one.
fn callee(kind: &InstKind) -> Option<(VarId, Option<&str>)> {
    match kind {
        InstKind::Call { callee_var, .. } => Some(((*callee_var)?, None)),
        InstKind::MethodCall { recv, method, .. } => Some((*recv, Some(method))),
        _ => None,
    }
}

/// The one function the module's function `f` gives, one it defines, and the name under which
/// that reads the function `f` decorates.
fn wrapper_of<'i>(
    f: &'i IrFunction,
    ir: &'i ModuleIr,
    cells: &mut Cells<'i>,
) -> Option<(&'i IrFunction, &'i str)> {
    let (decorated, all) = returned(f, ir)?;
    let decorated = decorated?;
    let Some(Returned::Defined(w)) = all.first() else {
        return None;
    };
    let one = |r: &Returned<'_>| matches!(r, Returned::Defined(g) if g.id == w.id);
    let (object, _) = cells.binding(w, &decorated.name)?;
    (object == decorated.var && all.iter().all(one)).then_some((w, &decorated.name))
}

/// Whether the wrapper `w`, whose cell `name` holds the function it wraps, runs a plain one, and
/// a coroutine function: a plain `def` that has called it on every path to a `return` runs a
/// plain function, one each `return` of which gives what the call returns a coroutine function,
/// and an `async def` that has awaited what the call returns on every path a coroutine function.
/// Another callable `w` hands the function to (`executor.submit(fn)`) may run it on another
/// thread or not at all, and so may a call past the budget.
fn runs_wrapped(w: &IrFunction, name: &str, ir: &ModuleIr) -> (bool, bool) {
    let ix = FnIndex::new(w, &ir.constants);
    let shape = &ix.shape;
    let is_call = |v: VarId| {
        matches!(shape.inst(shape.copy_root(v)).map(|i| &i.kind), Some(InstKind::Call {
            callee_var: Some(callee), ..
        }) if matches!(shape.inst(shape.copy_root(*callee)).map(|i| &i.kind),
            Some(InstKind::LoadDeref { name: n, .. }) if n == name))
    };
    let on_every_return = |runs: &dyn Fn(&InstKind) -> bool| {
        let at = |b: &heki_ir::BasicBlock| {
            let found = (0..b.insts.len()).filter(|i| runs(&b.insts[*i].kind));
            found.map(|i| (b.id, i)).collect::<Vec<_>>()
        };
        let points: Vec<(BlockId, usize)> = w.blocks.iter().flat_map(at).collect();
        let budget = Budget::of_function("resolver::applied", w);
        !points.is_empty()
            && Paths::new(&ix, &PathReader::ir(), &budget)
                .on_every_return_passes_one_of(&points, Progress::Returned)
                .open_means(false)
    };
    match w.kind {
        FunctionKind::Sync => {
            let gives_call = |b: &heki_ir::BasicBlock| match b.terminator {
                Terminator::Return(value) => value.is_some_and(is_call),
                _ => true,
            };
            let plain =
                on_every_return(&|k| matches!(k, InstKind::Call { dst, .. } if is_call(*dst)));
            (plain, plain && w.blocks.iter().all(gives_call))
        }
        FunctionKind::Async => (
            false,
            on_every_return(&|k| matches!(k, InstKind::Await { value, .. } if is_call(*value))),
        ),
        FunctionKind::Generator | FunctionKind::AsyncGenerator => (false, false),
    }
}
