//! What the decorators of a function leave of a call of it. `@d def f` is `f = d(f)`: the name `d`
//! is read as the callee of any other call is, in the scope holding the `def`, and so is every
//! name in its options ([`TypeCtx::applied`]). A decorator of the table says itself what it keeps
//! ([`Decorator`]); of a project function, completion records the wrapper it gives ([`Wrapper`]).

mod event_loop;

use super::decorated::{Returned, returned};
use super::forwarded::Cells;
use super::{
    Asker, Chase, DecoratorUse, ModuleDecls, ProjectDecls, Symbol, TypeCtx, is_overload,
    is_summarized_function,
};
use crate::ThroughDecorators;
use crate::decorators::{self, Decorator};
use crate::fs_paths::call_operands;
use crate::infer::Inferred;
use crate::lambdas::name_path;
use crate::types::Ty;
use heki_ir::walk::{Answer, Budget, Def, FnShape, Visit, reach};
use heki_ir::{
    BlockId, FnIndex, FunctionId, FunctionKind, GlobalStores, InstKind, IrFunction, ModuleIr,
    PathReader, Paths, Progress, Terminator, VarId,
};
use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};
use std::{cell::RefCell, rc::Rc};

/// A function that decorates: what a call of the one wrapper it gives runs, for a module function,
/// and where what it gives runs a coroutine function ([`super::SparseDecls::wrappers`]).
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
    /// Where the functions it defines and gives run a coroutine function it is handed.
    pub coroutine: Option<ThroughDecorators>,
}

/// A decorator as the scope holding the `def` evaluates it ([`TypeCtx::applied`]).
pub(crate) struct Applied {
    /// The object its name gives, by its fqn.
    pub object: String,
    /// It is called with its options (`@d(...)`).
    called: bool,
    /// The strings the call of one of pydantic is passed, by position (`None`) or by keyword.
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
pub(super) type AppliedByFunction = (
    FxHashMap<FunctionId, Box<[Option<Applied>]>>,
    // The types of the scopes that decorate a coroutine function.
    RefCell<FxHashMap<FunctionId, Rc<Inferred>>>,
);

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
            (self.coroutine_runs(f)).unwrap_or(ThroughDecorators::MayReplace)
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
        &self.applied.get_or_init(|| self.apply_all()).0[&f.id]
    }

    /// Records what completion finds of the decorators of the module.
    pub(super) fn record_decorators(&self, decls: &mut ModuleDecls) {
        let defined = |f: &&IrFunction| is_summarized_function(f) && !is_overload(f);
        for f in self.ir.functions.iter().filter(defined) {
            for d in self.applied(f) {
                let (object, called) = (d.as_ref()).map_or(("", false), |d| (&d.object, d.called));
                let object = object.into();
                let one = DecoratorUse { object, called };
                if !decorators::keeps_arguments(&one.object, called)
                    && let Some(decl) = decls.functions.get_mut(&f.qualname)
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
        let module = FnShape::new(self.ir.function(self.ir.module_fn));
        let bound_again = names_bound_again(&module, &stores);
        let mut scopes = FxHashMap::default();
        let decorated = (self.ir.functions.iter()).filter(|f| !f.decorators.is_empty());
        let read = |f: &'a IrFunction| {
            let holder = f.enclosing.unwrap_or(self.ir.module_fn);
            let (scope, budget, runs) = &*scopes.entry(holder).or_insert_with(|| {
                let f = self.ir.function(holder);
                let budget = Budget::of_function("resolver::applied", f);
                (FnShape::new(f), budget, RefCell::default())
            });
            let names = Names {
                cx: self,
                scope,
                budget,
                runs,
                stores: &stores,
                bound_again: &bound_again,
            };
            let apply = |at| match decorator_value(self.ir, f, at) {
                Some(value) => names.decorators(value),
                None => vec![None],
            };
            (f.id, (0..f.decorators.len()).flat_map(apply).collect())
        };
        (decorated.map(read).collect(), RefCell::default())
    }

    /// [`super::SparseDecls::wrappers`] of the module: of the functions no decorator and no other
    /// definition of the name replaces. Only `functools.wraps(fn)` of the function decorated may
    /// stand on the one function each `return` gives, which hands it back; of another object it may
    /// copy the mark of a coroutine function, which a retry above reads.
    fn wrappers(&self) -> Box<[Wrapper]> {
        let ir = self.ir;
        let mut cells = Cells::new(ir);
        let own = |f: &&'a IrFunction| {
            f.decorators.is_empty() && !self.defined_more_than_once(&f.qualname)
        };
        let wraps_it = |(w, name): &(&IrFunction, &str)| {
            let of_the_function = |d: &String| d.ends_with(&format!("({name})"));
            w.decorators.len() <= 1
                && w.decorators.iter().all(of_the_function)
                && self.all_keep(w, |row| row.name == "wraps")
        };
        let mut found: Vec<Wrapper> = (ir.functions.iter().filter(own))
            .filter_map(|f| {
                let coroutine = self.runs_given(f, &mut cells);
                let wrapper = wrapper_of(f, ir, &mut cells).filter(wraps_it);
                let runs = wrapper.map(|(w, name)| runs_wrapped(w, name, ir));
                let (runs_plain, runs_coroutine) = runs.unwrap_or_default();
                (runs_plain || runs_coroutine || coroutine.is_some()).then(|| Wrapper {
                    decorator: f.qualname.as_str().into(),
                    runs_plain,
                    runs_coroutine,
                    coroutine,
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
    budget: &'c Budget,
    /// [`Self::library_runs`] of each decorator value of the scope.
    runs: &'c RefCell<FxHashMap<VarId, bool>>,
    stores: &'c GlobalStores<'a>,
    bound_again: &'c FxHashSet<&'a str>,
}

impl Names<'_, '_> {
    /// What makes the value `v`, none under a name of the module that may hold another object when
    /// a decorator runs (`patient = retry(...)`, which a function binds again).
    fn made(&self, v: VarId) -> Option<&InstKind> {
        let held = self.scope.f.is_module_body && self.scope.f.var_name(v).is_some();
        let certain = !held || self.named_object(v, None)?.1;
        certain.then_some(&self.scope.inst(self.scope.copy_root(v))?.kind)
    }

    /// The decorator `value` holds, or each of a conditional one (`@a if c else b`), which is one
    /// of them.
    fn decorators(&self, value: VarId) -> Vec<Option<Applied>> {
        let f = self.scope.f;
        match self.scope.def(value) {
            // The builder names the value of one itself (`.ifexpr_3`).
            Def::Phi(b, i) if f.var_name(value).is_some_and(|n| n.starts_with('.')) => {
                let branches = f.block(b).phis[i as usize].incoming.iter();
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
        let call = self.made(value).filter(|k| call_operands(k).is_some());
        let (name, member) = call.and_then(callee).unwrap_or((value, None));
        let (object, certain) = self.named_object(name, member)?;
        let runs = |row| {
            let find = || self.library_runs(&object, call, row);
            *(self.runs.borrow_mut().entry(self.scope.copy_root(value))).or_insert_with(find)
        };
        let known = match self.cx.called_symbol(&object) {
            _ if !certain => None,
            Symbol::External => decorators::applied_symbol(&object, call.is_some())
                .map(|row| Known::Library(row, runs(row))),
            _ if call.is_none() => (self.cx.project.wrapper(&object).cloned()).map(Known::Project),
            _ => None,
        };
        let validates = call.filter(|_| object.starts_with("pydantic"));
        let (_, args, options, _) = validates.and_then(call_operands).unwrap_or_default();
        let passed = (args.iter().map(|v| (None, *v))).chain(options.iter().cloned());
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
        let f = self.scope.f;
        let (value, attrs) = name_path(self.scope, v)?;
        let root = self.scope.copy_root(value);
        let made = self.scope.inst(root);
        let name = match made.map(|i| &i.kind) {
            Some(InstKind::LoadGlobal { name, .. }) => name,
            _ if f.is_module_body => f.var_name(value).or_else(|| f.var_name(root))?,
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
        let held = f.var_name(v).filter(|_| f.is_module_body);
        let once = ([held, Some(name)].iter().flatten()).all(|n| !self.bound_again.contains(*n));
        let project = self.cx.project;
        let certain = (!self.stores.binds(name) && read.strip_prefix("builtins.") == Some(name))
            || once && project.is_only(&spelled, !name.is_empty(), &read, self.cx.asker());
        Some((read, certain))
    }

    /// Whether a call through the row `row`, the library decorator `named` with the options of
    /// `call`, that returns has run the body: the row lists each option, and one the library uses
    /// before that is a constant, a name of the decorator's own library, a call of one with such
    /// arguments, or two of these under an operator. Any other object may be code that changes what
    /// the library does.
    fn library_runs(&self, named: &str, call: Option<&InstKind>, row: &Decorator) -> bool {
        let Some(first) = row.runs else {
            return false;
        };
        let Some((_, args, options, unpacked)) = call.and_then(call_operands) else {
            return true;
        };
        let by_index = (args.iter().enumerate()).map(|(at, v)| (at.to_string(), *v));
        let by_name = (options.iter()).map(|(k, v)| (k.clone().unwrap_or_default(), *v));
        let listed = |names: &str, o: &str| names.split_whitespace().any(|name| name == o);
        let used_first: Vec<(String, VarId)> = (by_index.chain(by_name))
            .filter(|(option, _)| !listed(row.any_value, option))
            .collect();
        if unpacked.is_some() || !used_first.iter().all(|(o, _)| listed(first, o)) {
            return false;
        }
        let own = |(v, member)| {
            let (object, certain) = self.named_object(v, member)?;
            let same = object.split('.').next() == named.split('.').next()
                && matches!(self.cx.called_symbol(&object), Symbol::External);
            (certain && same).then_some(object)
        };
        let foreign = reach(
            self.budget,
            used_first.iter().map(|(_, v)| *v),
            |v, next| {
                if let Some(InstKind::BinOp { lhs, rhs, .. }) = self.made(v) {
                    next.extend([lhs, rhs]);
                } else if let Some((_, args, options, _)) = self.made(v).and_then(call_operands) {
                    next.extend(args.iter().chain(options.iter().map(|(_, v)| v)));
                }
            },
            |v| match self.made(v) {
                Some(InstKind::Const { .. }) => Visit::Prune,
                Some(InstKind::BinOp { .. }) => Visit::Expand,
                made => match own(made.and_then(callee).unwrap_or((v, None))) {
                    Some(object) if decorators::hands_an_outcome(&object) => Visit::Prune,
                    Some(_) => Visit::Expand,
                    None => Visit::Stop(()),
                },
            },
        );
        matches!(foreign, Answer::Known(None))
    }
}

/// The names of the module with the body `body` that may hold another object while it loads: those
/// it binds twice or deletes, and those given what such a name holds (`other = patient`).
pub(super) fn names_bound_again<'i>(
    body: &FnShape<'i>,
    stores: &GlobalStores<'i>,
) -> FxHashSet<&'i str> {
    let mut again: FxHashSet<&str> = stores.names().filter(|n| !stores.once(n)).collect();
    for inst in body.f.blocks.iter().flat_map(|b| &b.insts) {
        if let InstKind::StoreGlobal { name, value } = &inst.kind
            && let Some((root, _)) = name_path(body, *value)
            && ([*value, root].iter())
                .any(|v| body.f.var_name(*v).is_some_and(|n| again.contains(n)))
        {
            again.insert(name);
        }
    }
    again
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

/// What the call `kind` calls, or the read of an attribute gives: a value, or the attribute of one.
fn callee(kind: &InstKind) -> Option<(VarId, Option<&str>)> {
    match kind {
        InstKind::Call { callee_var, .. } => Some(((*callee_var)?, None)),
        InstKind::MethodCall { recv, method, .. } => Some((*recv, Some(method))),
        InstKind::AttrLoad { obj, attr, .. } => Some((*obj, Some(attr))),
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
