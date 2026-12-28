//! What the decorators of a function leave of a call of it. `@d def f` is `f = d(f)`: the name `d`
//! is read as the callee of any other call is, in the scope holding the `def`, and so is every
//! name in its options ([`TypeCtx::applied`]). A decorator of the table says itself what it keeps
//! ([`Decorator`]); of a project function, completion records the wrapper it gives ([`Wrapper`]).

use super::decorated::{is_own_accessor, returned, uses_cell_only};
use super::fixtures::is_mark_object;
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
use heki_ir::walk::{Answer, Budget, Def, FnShape, Use, Visit, reach};
use heki_ir::{
    BlockId, FnIndex, FunctionId, FunctionKind, GlobalStores, InstKind, IrFunction, ModuleIr,
    ParamInfo, PathReader, Paths, Progress, Terminator, VarId,
};
use heki_kb::EcosystemEntry;
use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};
use std::cell::RefCell;

/// What a module function gives for the function it decorates, and what a call of that runs
/// ([`super::SparseDecls::wrappers`]).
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
    /// It runs the body of a coroutine function on the thread of an event loop, if at all.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub on_loop: bool,
    /// The same of each function it gives when it is called with its options (`@d(...)`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub gives_on_loop: bool,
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
    /// That object leaves the body of a coroutine function on the thread of an event loop.
    on_loop: bool,
    /// It is a method of an application the scope makes, which registers the function it is handed.
    registers: bool,
    /// It leaves the body to Python ([`TypeCtx::leaves_body_to_python`]).
    keeps_body: bool,
}

enum Known {
    /// A row of the table, and whether a call that returns has run the body under the options
    /// passed.
    Library(&'static Decorator, bool),
    Project(Wrapper),
}

/// What the decorators of the functions of a module do.
#[derive(Default)]
pub(super) struct AppliedByFunction {
    /// Those of a function, `None` for one whose name is not one the module binds or the scope
    /// imports (a parameter, a name a class body binds, a value it computes).
    decorators: FxHashMap<FunctionId, Box<[Option<Applied>]>>,
    /// Of each function of the module in turn, [`TypeCtx::leaves_body_to_python`].
    to_python: Vec<bool>,
}

impl<'a> TypeCtx<'a> {
    /// What the decorators of `f`, a function of the module, leave of a call of it. A call that
    /// returns has run the body when every decorator is a row of the table that says so or a
    /// project function whose wrapper does, and none is written above one that gives a
    /// descriptor. Calling a generator function runs none of its body. That of a coroutine function
    /// stays on the event loop up to a decorator not known to leave it there but by registering it.
    pub(crate) fn through_decorators(&self, f: &IrFunction) -> ThroughDecorators {
        if self.all_keep(f, |row| row.keeps_return) {
            return ThroughDecorators::default();
        }
        let known = (self.applied(f).iter()).map(|d| d.as_ref()?.known.as_ref());
        let runs = |(at, d): (usize, Option<&Known>)| match (d, f.kind) {
            (Some(Known::Library(row, runs)), _) => *runs && (at == 0 || !row.gives_descriptor()),
            (Some(Known::Project(w)), FunctionKind::Async) => w.runs_coroutine,
            (Some(Known::Project(w)), _) => w.runs_plain,
            (None, _) => false,
        };
        let has_body = matches!(f.kind, FunctionKind::Sync | FunctionKind::Async);
        let on_a_loop = matches!(f.kind, FunctionKind::Async | FunctionKind::AsyncGenerator);
        let other = (self.applied(f).iter()).rfind(|d| !d.as_ref().is_some_and(|d| d.on_loop));
        ThroughDecorators {
            may_replace: true,
            may_skip: !(has_body && known.enumerate().all(runs)),
            may_leave_loop: on_a_loop
                && other.is_some_and(|d| !d.as_ref().is_some_and(|d| d.registers)),
        }
    }

    /// Whether Python runs the body of `f` as it is written: no decorator of `f`, or of a function
    /// or class around it, may compile the source instead. A library that does gives the syntax its
    /// own meaning, in the functions defined inside too: `yield` may end a step of a loop, and a
    /// call of such a function may be inlined. Known not to are the decorators of the table, of the
    /// standard library and those the catalog says it of ([`Names::keeps_body`]), a method that
    /// registers the function, the accessor of a property, and a project decorator that gives the
    /// function it is handed or one that calls it.
    pub fn leaves_body_to_python(&self, f: &IrFunction) -> bool {
        self.applied_by_function().to_python[f.id.0 as usize]
    }

    fn applied_by_function(&self) -> &AppliedByFunction {
        self.applied.get_or_init(|| self.apply_all())
    }

    /// The methods of what calling `class` makes that register what they decorate: those of
    /// [`decorators::registering_methods`], which may call one another, each the library's own.
    fn registering(&self, class: &str) -> Option<&'static str> {
        let (project, mro) = (self.project, self.project.mro(class));
        let external = |c: &str| matches!(self.called_symbol(c), Symbol::External);
        let library = |c: &str| decorators::registering_methods(c).filter(|_| external(c));
        let own = |m| project.row_along(&mro, m, library, |_| None).is_some();
        (mro.iter().find_map(|c| library(c))).filter(|all| {
            (all.split_whitespace().filter(|m| *m != "|")).all(own)
                && project.known_by_last_statements(class, class)
                && !project.hooks_attribute_reads(&mro)
                && !project.construction_unknown(class, self.asker())
        })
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
        &self.applied_by_function().decorators[&f.id]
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
        let objects = RefCell::default();
        let mut scopes = FxHashMap::default();
        let mut found = AppliedByFunction::default();
        for f in &self.ir.functions {
            // A scope comes after the one around it.
            let around = f.enclosing.map(|outer| found.to_python[outer.0 as usize]);
            found.to_python.push(around.unwrap_or(true));
            if f.decorators.is_empty() {
                continue;
            }
            let holder = f.enclosing.unwrap_or(self.ir.module_fn);
            let (scope, budget, options) = &*scopes.entry(holder).or_insert_with(|| {
                let f = self.ir.function(holder);
                let budget = Budget::of_function("resolver::applied", f);
                (FnShape::new(f), budget, RefCell::default())
            });
            let names = Names {
                cx: self,
                scope,
                budget,
                options,
                stores: &stores,
                bound_again: &bound_again,
                objects: &objects,
            };
            let mut all = Vec::with_capacity(f.decorators.len());
            for (at, written) in f.decorators.iter().enumerate() {
                let value = decorator_value(self.ir, f, at);
                let given = value.map_or_else(|| vec![None], |v| names.decorators(v));
                let keeps = |d: &Option<Applied>| d.as_ref().is_some_and(|d| d.keeps_body);
                found.to_python[f.id.0 as usize] &=
                    is_own_accessor(f, written) || given.iter().all(keeps);
                all.extend(given);
            }
            found.decorators.insert(f.id, all.into());
        }
        found
    }

    /// [`super::SparseDecls::wrappers`] of the module: of the functions no decorator and no other
    /// definition of the name replaces. Where each `return` gives one function defined in it, only
    /// `functools.wraps(fn)` of the function decorated may stand on that, which hands it back; of
    /// another object it may copy the mark of a coroutine function, which a retry above reads.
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
                let one = wrapper_of(f, ir, &mut cells).filter(|(w, name)| {
                    (w.decorators.iter()).all(|d| d.ends_with(&format!("({name})")))
                        && self.only_wraps(w)
                });
                let runs = one.map(|(w, name)| runs_wrapped(w, name, ir));
                let (runs_plain, runs_coroutine) = runs.unwrap_or_default();
                let on_loop = self.leaves_on_loop(f);
                let given = |w: &Option<&_>| w.is_some_and(|w| self.leaves_on_loop(w));
                let gives_on_loop = returned(f, ir).is_some_and(|(_, d)| d.iter().all(given));
                (runs_plain || runs_coroutine || on_loop || gives_on_loop).then(|| Wrapper {
                    decorator: f.qualname.as_str().into(),
                    runs_plain,
                    runs_coroutine,
                    on_loop,
                    gives_on_loop,
                })
            })
            .collect();
        found.sort_by(|a, b| a.decorator.cmp(&b.decorator));
        found.into()
    }

    /// Whether no other decorator than `functools.wraps(...)` stands on `w`.
    fn only_wraps(&self, w: &IrFunction) -> bool {
        w.decorators.len() <= 1 && self.all_keep(w, |row| row.name == "wraps")
    }

    /// Whether a call of what `d` gives for a coroutine function runs its body on the thread of an
    /// event loop, if at all. `d` returns the function, or the one function it defines and uses for
    /// nothing else: an `async def` that awaits calls of the function (`x = fn()`, `await x`), or a
    /// plain one that returns them to its caller. Of the function it only reads what describes it,
    /// and passes it to `functools.wraps`. Any other use of either may run the body elsewhere.
    fn leaves_on_loop(&self, d: &IrFunction) -> bool {
        let Some((Some(handed), all)) = returned(d, self.ir) else {
            return false;
        };
        let mut defined = all.into_iter().flatten();
        let (given, another) = (defined.next(), defined.next());
        let literal = |p: &ParamInfo| !p.has_default || p.default.is_some();
        let as_written = |w: &IrFunction| {
            matches!(w.kind, FunctionKind::Sync | FunctionKind::Async)
                && self.only_wraps(w)
                && w.params.iter().all(literal)
        };
        let is_given = |id: Option<FunctionId>| id.is_some() && id == given.map(|w| w.id);
        let wraps = given.and_then(|w| decorator_value(self.ir, w, 0));
        let describes = |k: &InstKind| {
            matches!(k, InstKind::AttrLoad { attr, .. }
                if ["__doc__", "__module__", "__name__", "__qualname__"].contains(&&**attr))
        };
        let shape = FnShape::new(d);
        let is_wrapper = |v: &VarId| {
            matches!(shape.inst(shape.copy_root(*v)).map(|i| &i.kind),
                Some(InstKind::MakeClosure { func_id, .. }) if is_given(*func_id))
        };
        let vars = (0..d.var_names.len() as u32).map(VarId);
        let wrappers: FxHashSet<VarId> = vars.filter(is_wrapper).collect();
        let names: FxHashSet<&str> = wrappers.iter().filter_map(|v| d.var_name(*v)).collect();
        let only = |v: VarId, allowed: &dyn Fn(&InstKind) -> bool| {
            shape.readers(v).iter().all(|u| match *u {
                Use::Phi(..) => false,
                Use::Terminator(b) => matches!(d.block(b).terminator, Terminator::Return(_)),
                Use::Inst(b, i) => allowed(&d.block(b).insts[i as usize].kind),
            })
        };
        let hands_to_wrapper = |k: &InstKind| match k {
            InstKind::MakeClosure { func_id, .. } => is_given(*func_id),
            _ => describes(k) || wraps.is_some() && k.dst() == wraps,
        };
        let is_copy = |k: &InstKind| matches!(k, InstKind::Copy { .. });
        let used_below = |g: &IrFunction| {
            let shape = FnShape::new(g);
            let use_of = |k: &InstKind| match shape.readers(k.dst()?) {
                [Use::Inst(b, i)] => Some(&g.block(*b).insts[*i as usize].kind),
                _ => None,
            };
            let runs = |v: VarId, k: &InstKind| {
                let named = use_of(k).filter(|used| is_copy(used));
                let awaited = matches!(use_of(named.unwrap_or(k)), Some(InstKind::Await { .. }));
                let returned = matches!(k.dst().map(|v| shape.readers(v)), Some([Use::Terminator(b)])
                    if matches!(g.block(*b).terminator, Terminator::Return(_)));
                matches!(k, InstKind::Call { callee_var: Some(f), .. } if *f == v)
                    && k.operands().iter().filter(|o| **o == v).count() == 1
                    && [returned, awaited][usize::from(g.kind == FunctionKind::Async)]
            };
            let allowed = |v, k: &InstKind| describes(k) || is_given(Some(g.id)) && runs(v, k);
            // A statement uses a value no instruction does (`@fn`), and `functools.wraps` leaves the
            // function in the wrapper, which other names give too.
            let open = |k: &InstKind| match k {
                InstKind::LoadDeref { dst, name } => {
                    names.contains(&**name)
                        || *name == handed.name && shape.readers(*dst).is_empty()
                }
                InstKind::AttrLoad { attr: read, .. }
                | InstKind::MethodCall { method: read, .. } => **read == *"__wrapped__",
                _ => false,
            };
            !(g.blocks.iter().flat_map(|b| &b.insts)).any(|i| open(&i.kind))
                && uses_cell_only(&shape, &handed.name, allowed)
        };
        let nested = |g: &&IrFunction| self.ir.enclosing_functions(g).any(|o| o.id == d.id);
        let after = &self.ir.functions[d.id.0 as usize + 1..];
        (d.decorators.is_empty() && another.is_none() && given.is_none_or(as_written))
            && only(handed.var, &hands_to_wrapper)
            && wrappers.iter().all(|v| only(*v, &is_copy))
            && !(self.ir.statement_uses_of(d.id)).any(|(v, _)| v == handed.var || is_wrapper(&v))
            && after.iter().take_while(nested).all(used_below)
    }
}

/// What the names a scope holding a `def` reads for its decorators give.
struct Names<'c, 'a> {
    cx: &'c TypeCtx<'a>,
    scope: &'c FnShape<'a>,
    budget: &'c Budget,
    /// Of each decorator value of the scope, [`Self::library_runs`] (`true`) and
    /// [`Self::takes_callable`].
    options: &'c RefCell<FxHashMap<(VarId, bool), bool>>,
    stores: &'c GlobalStores<'a>,
    bound_again: &'c FxHashSet<&'a str>,
    objects: &'c RefCell<FxHashMap<String, OfObject>>,
}

/// [`ProjectDecls::call_rebound`] of an object, [`TypeCtx::registering`] and, applied itself and
/// called with its options, [`ProjectDecls::hands_call_on`], once asked.
type OfObject = (bool, Option<&'static str>, [Option<bool>; 2]);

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
                        on_loop: false,
                        registers: false,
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
        let made = self.made(value);
        let call = made.filter(|k| call_operands(k).is_some());
        let (name, member) = call.and_then(callee).unwrap_or((value, None));
        let once = |runs: bool, find: &dyn Fn() -> bool| {
            let key = (self.scope.copy_root(value), runs);
            *(self.options.borrow_mut().entry(key)).or_insert_with(find)
        };
        let takes_callable = |named| once(false, &|| self.takes_callable(call, named));
        let registers = made.and_then(callee).and_then(|(instance, method)| {
            let maker = self.made(instance).filter(|k| call_operands(k).is_some());
            let (class, member) = maker.and_then(callee)?;
            let (class, certain) = self.named_object(class, member)?;
            let (_, registering, _) = self.objects.borrow()[&class];
            let listed = |names: &str| names.split_whitespace().any(|m| Some(m) == method);
            let mut forms = registering?.split('|').map(listed);
            let (applied, called) = (forms.next()?, forms.next()?);
            let called = called && !(applied && takes_callable(true));
            Some(certain && if call.is_some() { called } else { applied })
        }) == Some(true);
        let named = || self.named_object(name, member);
        let (object, certain) = registers.then(Default::default).or_else(named)?;
        let runs = |row| once(true, &|| self.library_runs(&object, call, row));
        let (project, asker) = (self.cx.project, self.cx.asker());
        let wrapper = project.wrapper(&object).filter(|_| certain);
        let held = project.method_of_held(&object);
        let symbol = held.as_deref().unwrap_or(&object);
        let known = match self.cx.called_symbol(symbol) {
            _ if !certain => None,
            Symbol::External => decorators::applied_symbol(symbol, call.is_some())
                .map(|row| Known::Library(row, runs(row))),
            _ if call.is_none() => wrapper.cloned().map(Known::Project),
            _ => None,
        };
        // The object held may be of a class of the project, with another method.
        let derived = |c: &&str| !project.direct_subclasses(c, asker).is_empty();
        let on_loop = match &known {
            Some(Known::Library(row, _)) if matches!(row.name, "atomic" | "retry") => {
                !takes_callable(row.name != "retry")
            }
            Some(Known::Library(row, _)) => {
                (row.modules).is_some_and(|all| held.is_none() || !all.iter().any(derived))
            }
            _ => wrapper.is_some_and(|w| [w.on_loop, w.gives_on_loop][usize::from(call.is_some())]),
        };
        let keeps_body = match &known {
            _ if registers || on_loop => true,
            Some(Known::Project(w)) if w.runs_plain || w.runs_coroutine => true,
            _ if !certain => false,
            _ => match self.cx.called_symbol(symbol) {
                Symbol::External => self.keeps_body(symbol, &|| takes_callable(true)),
                _ => {
                    let called = call.is_some();
                    let mut objects = self.objects.borrow_mut();
                    let kept = &mut objects.get_mut(&object)?.2[usize::from(called)];
                    *kept.get_or_insert_with(|| project.hands_call_on(&object, called))
                }
            },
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
            on_loop,
            registers,
            keeps_body,
        })
    }

    /// Whether the library decorator `symbol` leaves the body to Python: a mark of pytest, one the
    /// catalog says reads the annotations, runs the function on a worker or is a getter, or one of
    /// the standard library. One of the last three that `takes_callable` may call that instead
    /// (`functools.partial(jit)`), but for `unittest`: it tests a condition or patches a class
    /// (`skipIf(OLD)`). Any other entry of the catalog says nothing of the body.
    fn keeps_body(&self, symbol: &str, takes_callable: &dyn Fn() -> bool) -> bool {
        let kb = self.cx.kb;
        let offloads = |entry: &EcosystemEntry| entry.offloads_blocking_arg == Some(0);
        is_mark_object(symbol)
            || kb.decorator_reads_annotations(symbol).is_some()
            || (heki_env::is_stdlib_module(symbol)
                || kb.entries.get(symbol).is_some_and(offloads)
                || kb.cached_property(symbol).is_some())
                && (symbol.starts_with("unittest.") || !takes_callable())
    }

    /// Whether `call` may pass the library a callable, which that takes for the function it
    /// decorates (`@retry(offload)`): by position or, with `named`, as the parameter it reads.
    fn takes_callable(&self, call: Option<&InstKind>, named: bool) -> bool {
        let (_, args, options, _) = call.and_then(call_operands).unwrap_or_default();
        let other = |v: &VarId| !matches!(self.made(*v), Some(InstKind::Const { .. }));
        let read = |k: Option<&str>| matches!(k, None | Some("using" | "obj" | "name_or_fn"));
        args.iter().any(other)
            || named && (options.iter()).any(|(k, v)| read(k.as_deref()) && other(v))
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
        let (project, asker) = (self.cx.project, self.cx.asker());
        let rebound = |o: &String| project.call_rebound(o, asker);
        let find = |o: &String| (rebound(o), self.cx.registering(o), [None; 2]);
        let mut objects = self.objects.borrow_mut();
        let (rebound, ..) = *objects.entry(read.clone()).or_insert_with_key(find);
        let certain = (!self.stores.binds(name) && read.strip_prefix("builtins.") == Some(name))
            || once && !rebound && project.is_only(&spelled, !name.is_empty(), &read, asker);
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
    let [Some(w)] = all[..] else {
        return None;
    };
    let (object, _) = cells.binding(w, &decorated.name)?;
    (object == decorated.var).then_some((w, &decorated.name))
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
