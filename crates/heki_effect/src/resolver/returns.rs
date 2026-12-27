//! What calling a project function gives by what every `return` of it gives
//! ([`super::FunctionDecl::returns`]), and what the items of a call's result are
//! ([`TypeCtx::call_items`]): the one reading of a call's result that typing and the rules'
//! item origins share.
//!
//! The return fact is pass 1 ([`record_return_facts`]): it is inferred against the module's own
//! declarations, completed against themselves (the globals and attributes the module's own code
//! stores), so it stays a function of the module's text and the declarations do not depend on
//! the order in which modules were edited. A value another module gives is of no type there, and
//! a function returning one gets no fact.

use super::batches::{Batches, Batching};
use super::{
    Argument, Asker, Callee, ClassBinding, FunctionDecl, KeyKind, LookupOn, MADE, ModuleDecls,
    ProjectDecls, Ty, TypeCtx, Val, complete_decls, is_generator_function, is_overload,
    is_summarized_function, keeps_body_result, reads_body_result,
};
use crate::infer::{Called, HandedArgs, Inferred, MAX_HANDED_CALLS};
use crate::partial::Partial;
use crate::types::{Args, Elem, Excluded, Opening};
use crate::{ConstClass, FuncKey, ModuleInput};
use heki_ir::walk::{Answer, Budget, FnShape};
use heki_ir::{
    BuiltinKind, FnIndex, FunctionKind, Inst, InstKind, IrFunction, ItemOrigins, ItemSource,
    Terminator, VarId,
};
use heki_kb::{EffectiveEcosystemKb, LiteralValue, ResultItems};
use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::cell::RefCell;
use std::rc::Rc;

/// What every `return` of a function gives, past what its annotation says
/// ([`super::FunctionDecl::returns`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReturnFact {
    /// The items of the returned value, when the data decides how many there are: the rows,
    /// lines, or entries of a catalog call, or what a project function or an offloaded call
    /// returns of them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub items: Option<ReturnedItems>,
    /// The class of the value every return gives, when it is narrower than the annotation
    /// ([`ProjectDecls::narrower`]: a connection on a file of `-> sqlite3.Connection`, a subclass
    /// of the annotated class): calling the function gives that, as a local or a global
    /// annotated with the class keeps it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ty: Option<Ty>,
    /// The parameters (bit `i`: parameter `i < 64`, the receiver counted) that default to `None`
    /// and that a return gives as it is besides `ty` (`super().get(key, default)`): `ty` is what
    /// the function returns where they hold `None`, and a call gives it joined with what it passes
    /// them ([`super::FunctionDecl::forwarded_return`]).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub forwarded: u64,
    /// The module globals the definitions read (fqns), which `ty` is inferred from as their
    /// module binds them: once another module rebinds one, `ty` says nothing
    /// ([`super::FunctionDecl::declared_return`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ty_globals: Vec<String>,
    /// For a method, the attribute of its receiver every return gives (`return self._db`, also
    /// awaited of an `async def`): what a call on an instance gives is the one class the stores
    /// of that attribute bind, which the whole project decides ([`ProjectDecls::held_attr`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub self_attr: Option<Box<str>>,
    /// The attribute of a module global every return gives (`return _DB.conn`): `(global_fqn,
    /// attr)`, resolved through the whole project's stores ([`ProjectDecls::global_held_attr`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub global_attr: Option<(Box<str>, Box<str>)>,
    /// The parameter whose items every return gives, and how ([`PassedItems`]): what a call
    /// returns of them are those of the argument it binds to that parameter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub passed: Option<PassedItems>,
    /// The class of the value every return gives exactly, by its constants and displays
    /// ([`crate::guards::agreed_class`]): a call gives an instance of that class and of no
    /// subclass, which decides the callee's tests of the class of such an argument.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub class: Option<ConstClass>,
    /// Every definition returns `None` only after entering one of its own `except` clauses
    /// ([`heki_ir::FnIndex::returns_none_only_after_a_catch`]): a call giving `None` reports a
    /// failed attempt, which decides the loops going round on it
    /// ([`TypeCtx::none_only_after_a_catch`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub none_after_catch: bool,
    /// The truth on Windows of what every definition returns there, each a test of the platform
    /// (`return sys.platform in ("linux", "darwin")`,
    /// [`crate::fs_paths::PathCx::returned_on_windows`]): a branch on a call of the function is
    /// decided on Windows as on the test (`EFF125`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub windows: Option<bool>,
    /// Each item every definition gives is a batch of its input's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub batches: Option<Batches>,
}

impl ReturnFact {
    /// Resolve [`Self::global_attr`] through `project`'s module globals and attribute stores.
    pub(crate) fn global_attr_ty(&self, project: &ProjectDecls, asker: Asker) -> Option<Ty> {
        let (global, attr) = self.global_attr.as_ref()?;
        project.global_held_attr(global, attr, asker)
    }
}

fn is_zero(bits: &u64) -> bool {
    *bits == 0
}

/// Items of a positional parameter that a function returns ([`ReturnFact::passed`]): `return
/// sorted(set(xs))`, `return [f(x) for x in xs]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PassedItems {
    /// The parameter's position, a method's receiver included.
    pub param: u8,
    /// Some of the parameter's items may be left out, by a filter or by a return giving none.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dropped: bool,
    /// Only their count follows the parameter's: one item for each of its items.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub counted: bool,
}

/// The argument a call binds to the parameter whose items the callee returns, and how the
/// callee reads them ([`NoItems::Passed`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PassedArgument {
    pub argument: VarId,
    pub items: PassedItems,
}

/// Items whose number the data decides ([`ReturnFact::items`], [`CallItems`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReturnedItems {
    /// What the catalog call they come from gives ([`heki_kb::EcosystemEntry::items`]).
    pub kind: ResultItems,
    /// They are the pieces `str.splitlines` cuts the call's text into.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pieces: bool,
    /// Some of the call's items may be left out (a filter, a condition of a comprehension).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dropped: bool,
    /// Only their count follows the call's: one item for each of its items (`[f(r) for r in
    /// rows]`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub counted: bool,
    /// The library API of the call, as reports name it.
    pub api: String,
}

/// The items of a call's result ([`TypeCtx::call_items`]), and the project function that
/// returns them, when the call is of one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallItems {
    pub items: ReturnedItems,
    pub through: Option<FuncKey>,
}

/// Why a call's result has no items [`TypeCtx::call_items`] follows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoItems {
    /// A project call heki does not follow to items, or a call it does not resolve.
    NotFollowed,
    /// A library call the catalog does not size.
    Unsized,
    /// A project call returning items of the argument it is passed ([`ReturnFact::passed`]):
    /// the argument's origins are the result's.
    Passed(PassedArgument),
}

/// The most passes deciding a module's return facts ([`ReturnFacts::in_passes`]): a function
/// returning what another returns (`a` returning `b()` returning `c()`) is decided a pass after
/// it, so a function more than this many functions down such a chain gets no fact.
const MAX_RETURN_PASSES: usize = 8;

impl TypeCtx<'_> {
    /// What the items of the result of the call `inst` are, when the data decides how many
    /// there are: those the catalog gives a library call ([`heki_kb::EcosystemEntry::items`]),
    /// those `returned` gives a project function (its [`ReturnFact::items`]), and for a call
    /// handing back what a callable it is handed returns ([`heki_kb::ResultOf`]:
    /// `asyncio.to_thread(f, x)`), those of calling the callable, through at most
    /// [`MAX_HANDED_CALLS`] such calls, as typing follows them. A `functools.partial` object
    /// calls the callable it holds. `val` and `def` give the value and the definition of a
    /// variable of the function making the call.
    pub fn call_items<'i, 'v>(
        &self,
        val: &dyn Fn(VarId) -> Option<Cow<'v, Val>>,
        def: &dyn Fn(VarId) -> Option<&'i Inst>,
        inst: &'i Inst,
        returned: &dyn Fn(&FuncKey) -> Option<ReturnedItems>,
        passed_items: &dyn Fn(&FuncKey) -> Option<PassedItems>,
    ) -> Result<CallItems, NoItems> {
        let (mut called, mut passed) = match &inst.kind {
            InstKind::Call {
                callee_var: Some(c),
                args,
                kwargs,
                star_from,
                ..
            } => (Called::Value(*c), HandedArgs::new(args, kwargs, *star_from)),
            InstKind::MethodCall {
                recv,
                method,
                args,
                kwargs,
                star_from,
                ..
            } => (
                Called::Method(*recv, method),
                HandedArgs::new(args, kwargs, *star_from),
            ),
            _ => return Err(NoItems::NotFollowed),
        };
        let mut handed_calls = 0;
        loop {
            if let Called::Value(v) = called
                && let Some(partial) = self.partial_object(val, def, v)
            {
                let (callable, args) = passed
                    .through_partial(partial)
                    .ok_or(NoItems::NotFollowed)?;
                (called, passed) = (Called::Value(callable), args);
            }
            let callee = match called {
                Called::Value(v) => match bound_method(def, v) {
                    Some((recv, method)) => self.resolve_method(val(recv).as_deref(), method),
                    None => self.resolve_call(val(v).as_deref()),
                },
                Called::Method(recv, method) => self.resolve_method(val(recv).as_deref(), method),
            };
            let symbol = match callee {
                Callee::External(symbol) => symbol,
                Callee::Project(keys, binds_recv) => {
                    return project_items(&keys, returned).map_err(|no| {
                        self.passed_argument(&keys, binds_recv, passed.passed(), passed_items)
                            .map_or(no, NoItems::Passed)
                    });
                }
                Callee::TooMany(_) | Callee::Unresolved => return Err(NoItems::NotFollowed),
            };
            let entry = self.catalog(&symbol).ok_or(NoItems::Unsized)?;
            let Some(of) = entry.result_of else {
                let kind = entry.items.ok_or(NoItems::Unsized)?;
                let api = entry.api.clone().unwrap_or(symbol);
                return Ok(CallItems {
                    items: ReturnedItems::of_call(kind, api),
                    through: None,
                });
            };
            let (callable, handed) = HandedArgs::of(of, passed.passed())
                .filter(|_| handed_calls < MAX_HANDED_CALLS)
                .ok_or(NoItems::NotFollowed)?;
            handed_calls += 1;
            called = Called::Value(callable);
            passed = handed;
        }
    }

    /// [`Self::call_items`] of a call in `f`, with the return facts of the declarations. Reads
    /// the few values it needs from the types of `f`: each scope nested in `f` asks again.
    pub fn call_items_by_declarations<'i>(
        &self,
        f: &IrFunction,
        def: &dyn Fn(VarId) -> Option<&'i Inst>,
        inst: &'i Inst,
    ) -> Result<CallItems, NoItems> {
        let project = self.project;
        let types = self.infer_types(f);
        self.call_items(
            &|v| types.seen_val(v).map(Cow::Owned),
            def,
            inst,
            &|key| returned_items(project, key),
            &|key| project.function_decl(key)?.returns.as_ref()?.passed,
        )
    }

    /// [`Self::infer`] of the values `inst` of `f` reads and makes alone.
    pub fn infer_at(&self, f: &IrFunction, inst: &Inst) -> FxHashMap<VarId, Val> {
        let types = self.infer_types(f);
        let values = inst.kind.operands().into_iter().chain(inst.kind.dst());
        (values.filter_map(|v| Some((v, types.seen_val(v)?)))).collect()
    }

    /// The argument `passed` binds to the parameter whose items every one of the project
    /// functions `keys` returns (`passed_items`), when they agree on it and on how they read it;
    /// `binds_recv` when the call binds a receiver to each but a static method.
    fn passed_argument(
        &self,
        keys: &[FuncKey],
        binds_recv: bool,
        passed: crate::infer::Passed<'_>,
        passed_items: &dyn Fn(&FuncKey) -> Option<PassedItems>,
    ) -> Option<PassedArgument> {
        let mut agreed: Option<(PassedItems, usize)> = None;
        let mut decls = Vec::with_capacity(keys.len());
        for key in keys {
            let decl = self.project.function_decl(key)?;
            let items = passed_items(key)?;
            let binds = binds_recv && !decl.is_staticmethod;
            let this = (
                items,
                usize::from(items.param).checked_sub(usize::from(binds))?,
            );
            if *agreed.get_or_insert(this) != this {
                return None;
            }
            decls.push(decl);
        }
        let (items, position) = agreed?;
        let param = usize::from(items.param);
        let argument = passed.bound_argument(position, |name| {
            decls.iter().all(|d| d.keyword_param(name) == Some(param))
        })?;
        Some(PassedArgument { argument, items })
    }

    /// The `functools.partial` object this function makes that `v` holds ([`Partial::of`]).
    pub(crate) fn partial_object<'i, 'v>(
        &self,
        val: &dyn Fn(VarId) -> Option<Cow<'v, Val>>,
        def: &dyn Fn(VarId) -> Option<&'i Inst>,
        v: VarId,
    ) -> Option<Partial> {
        let copied = |v: VarId| {
            let mut cur = v;
            while let Some(InstKind::Copy { src, .. }) = def(cur).map(|i| &i.kind) {
                cur = *src;
            }
            cur
        };
        Partial::of(v, copied, |object| {
            self.partial_parts(&def(object)?.kind, val)
        })
    }

    /// Where the positional arguments the call `kind` writes go: the slot the first one takes,
    /// past the arguments a `functools.partial` object it calls holds, and how many at the end
    /// take a slot heki cannot tell, those from the first one `*` unpacks on, or all of them
    /// where the object unpacks one. `types` are the values of the calling function.
    pub fn own_slots<'i>(
        &self,
        kind: &InstKind,
        def: &dyn Fn(VarId) -> Option<&'i Inst>,
        types: &FxHashMap<VarId, Val>,
    ) -> (usize, usize) {
        let Some((_, args, _, star_from)) = crate::fs_paths::call_operands(kind) else {
            return (0, 0);
        };
        let callee = match kind {
            InstKind::Call { callee_var, .. } => *callee_var,
            _ => None,
        };
        let val = |v| types.get(&v).map(Cow::Borrowed);
        let held = callee.and_then(|v| self.partial_object(&val, def, v));
        let all = args.len();
        let starred = star_from.map_or(0, |s| all.saturating_sub(s.into()));
        held.map_or((0, starred), |p| {
            (p.args.len(), if p.open { all } else { starred })
        })
    }

    /// The parts of a `functools.partial(f, ...)` call `kind` ([`crate::partial::parts`]): `f`,
    /// the positional arguments after it up to the first one `*` unpacks, the keywords, and
    /// whether one is unpacked; `val` gives the values the call's operands hold.
    #[allow(clippy::type_complexity)]
    pub(crate) fn partial_parts<'k, 'v>(
        &self,
        kind: &'k InstKind,
        val: &dyn Fn(VarId) -> Option<Cow<'v, Val>>,
    ) -> Option<(VarId, &'k [VarId], &'k [(Option<String>, VarId)], bool)> {
        let (callee, args, kwargs, star_from) = match kind {
            InstKind::Call {
                callee_var: Some(c),
                args,
                kwargs,
                star_from,
                ..
            } => (
                self.resolve_call(val(*c).as_deref()),
                args,
                kwargs,
                star_from,
            ),
            InstKind::MethodCall {
                recv,
                method,
                args,
                kwargs,
                star_from,
                ..
            } => (
                self.resolve_method(val(*recv).as_deref(), method),
                args,
                kwargs,
                star_from,
            ),
            _ => return None,
        };
        matches!(callee, Callee::External(s) if s == "functools.partial").then_some(())?;
        crate::partial::parts(args, kwargs, *star_from)
    }

    /// The most items the load of an attribute `inst` gives when constructing the instance
    /// it reads checked its length at [`heki_ir::SMALL_MAX`] or fewer
    /// ([`ProjectDecls::validated_len`]: `req.tags` with `tags: list[str] =
    /// Field(max_length=3)`). The list may grow after construction, so this bounds a loop only
    /// for the exact tiers ([`Self::bounded_items`]). `types` are those of the function making
    /// the load.
    pub fn validated_attr_len(&self, types: &FxHashMap<VarId, Val>, inst: &Inst) -> Option<u32> {
        let InstKind::AttrLoad { obj, attr, .. } = &inst.kind else {
            return None;
        };
        let Some(Val::Inst(class, _)) = types.get(obj) else {
            return None;
        };
        self.project.validated_len(class, attr, self.asker())
    }

    /// [`Self::validated_attr_len`] where the attribute keeps for good the value construction
    /// checked ([`ProjectDecls::held_len`]: an immutable field no code rebinds): a loop over it
    /// is bounded for every tier.
    pub fn held_attr_len(&self, types: &FxHashMap<VarId, Val>, inst: &Inst) -> Option<u32> {
        let InstKind::AttrLoad { obj, attr, .. } = &inst.kind else {
            return None;
        };
        let Some(Val::Inst(class, _)) = types.get(obj) else {
            return None;
        };
        self.project.held_len(class, attr, self.asker())
    }

    /// The most items a call or the load of an attribute `inst` gives, for the exact tier of a
    /// rule whose claim rests on a loop over data: [`Self::fixed_call_items`], or a length
    /// constructing the instance checked ([`Self::validated_attr_len`]), which only bounds the
    /// loop.
    pub fn bounded_items<'i>(
        &self,
        types: &FxHashMap<VarId, Val>,
        def: &dyn Fn(VarId) -> Option<&'i Inst>,
        inst: &'i Inst,
    ) -> Option<u32> {
        (self.fixed_call_items(types, def, inst)).or_else(|| self.validated_attr_len(types, inst))
    }

    /// The value the call `inst` returns some of the items of, as the catalog says
    /// ([`heki_kb::EcosystemEntry::drops_items_of`]: `arr` of `numpy.delete(arr, obj)`).
    /// `types` are those of the function making the call.
    pub fn drops_items_of(&self, types: &FxHashMap<VarId, Val>, inst: &Inst) -> Option<VarId> {
        let (callee, args, kwargs, star_from) = match &inst.kind {
            InstKind::Call {
                callee_var,
                args,
                kwargs,
                star_from,
                ..
            } => (
                self.resolve_call(callee_var.and_then(|c| types.get(&c))),
                args,
                kwargs,
                *star_from,
            ),
            InstKind::MethodCall {
                recv,
                method,
                args,
                kwargs,
                star_from,
                ..
            } => (
                self.resolve_method(types.get(recv), method),
                args,
                kwargs,
                *star_from,
            ),
            _ => return None,
        };
        let Callee::External(symbol) = callee else {
            return None;
        };
        let slot = self.catalog(&symbol)?.drops_items_of.as_ref()?;
        super::passed_var(args, kwargs, star_from, (slot.arg, slot.param.as_deref()))
    }

    /// The most items the call `inst` gives when the code fixes how many: the count of a
    /// statement whose text fixes its rows (`LIMIT 3`, an aggregate without `GROUP BY`), the
    /// integer passed where the catalog says the call gives at most that many
    /// ([`heki_kb::EcosystemEntry::items_up_to`]: `fetchmany(3)`), and for a call on a receiver
    /// that a call giving the same kind of items made (`fetchall()` of what `execute(...)`
    /// returns), at most the receiver's. `types` and `def` are those of the function making the
    /// call.
    pub fn fixed_call_items<'i>(
        &self,
        types: &FxHashMap<VarId, Val>,
        def: &dyn Fn(VarId) -> Option<&'i Inst>,
        inst: &'i Inst,
    ) -> Option<u32> {
        let mut fewest: Option<u32> = None;
        let mut at = inst;
        let mut kind: Option<ResultItems> = None;
        // A chain of calls on the result of the one before (`execute(...).fetchall()`).
        for _ in 0..MAX_HANDED_CALLS {
            let (callee, recv, args, kwargs, star_from) = match &at.kind {
                InstKind::Call {
                    callee_var,
                    args,
                    kwargs,
                    star_from,
                    ..
                } => (
                    self.resolve_call(callee_var.and_then(|c| types.get(&c))),
                    None,
                    args,
                    kwargs,
                    *star_from,
                ),
                InstKind::MethodCall {
                    recv,
                    method,
                    args,
                    kwargs,
                    star_from,
                    ..
                } => (
                    self.resolve_method(types.get(recv), method),
                    Some(*recv),
                    args,
                    kwargs,
                    *star_from,
                ),
                _ => break,
            };
            let Callee::External(symbol) = callee else {
                break;
            };
            let Some(entry) = self.catalog(&symbol) else {
                break;
            };
            if entry.items.is_none() || kind.is_some_and(|k| Some(k) != entry.items) {
                break;
            }
            kind = entry.items;
            let up_to = entry.items_up_to.as_ref().and_then(|slot| {
                let v =
                    super::passed_var(args, kwargs, star_from, (slot.arg, slot.param.as_deref()))?;
                match super::literal(def, &|i| self.module_constant(i, &|_| None), v)? {
                    LiteralValue::Int(n) => u32::try_from(n.max(0)).ok(),
                    _ => None,
                }
            });
            let statement = crate::summary::statements::runs_statement(&symbol)
                .then(|| args.first())
                .flatten()
                .and_then(|v| self.str_constant_with(*v, def, types))
                .and_then(|text| crate::summary::statements::fixed_rows(&text));
            for n in [up_to, statement].into_iter().flatten() {
                fewest = Some(fewest.map_or(n, |f| f.min(n)));
            }
            let Some(next) = recv.and_then(def) else {
                break;
            };
            at = next;
        }
        fewest
    }
}

impl TypeCtx<'_> {
    /// Whether every function `callee` runs returns `None` only after entering one of its
    /// own `except` clauses ([`ReturnFact::none_after_catch`]), as defined (no decorator
    /// replaces it): a `None` the call gives reports a failed attempt, as a caught exception
    /// does ([`heki_ir::NaturalLoop::none_retries`]). What a coroutine function returns is what
    /// `await` gives (`awaited`), and calling one gives a coroutine. A library call, or one heki
    /// does not resolve to every function it may run, does not.
    pub fn none_only_after_a_catch(&self, callee: &Callee, awaited: bool) -> bool {
        let Callee::Project(keys, _) = callee else {
            return false;
        };
        !keys.is_empty()
            && keys.iter().all(|key| {
                self.project.function_decl(key).is_some_and(|d| {
                    d.called_as_defined
                        && d.is_async == awaited
                        && d.returns.as_ref().is_some_and(|r| r.none_after_catch)
                })
            })
    }

    /// What calling `method` on an instance of the project class `class` gives by the return
    /// facts of the definitions the call may run: `found`, the one the MRO finds, and the
    /// override of every project subclass ([`ProjectDecls::method_targets`]), when they are every
    /// definition an instance may run ([`ProjectDecls::instance_targets_complete`]), or the
    /// class may find another one through another `class` statement, which leaves the result
    /// one candidate ([`ProjectDecls::method_alike_on_paths`]). Each gives
    /// its fact ([`FunctionDecl::inferred_return`], or the class of the attribute it returns,
    /// [`ProjectDecls::held_attr`]) or else its annotation, `Self` bound to `self_ty`; the call
    /// gives what they agree on. A type checker holds every override to the annotation of the
    /// definition it overrides, which `None` leaves the call; the fact of one definition says
    /// nothing of another. Without a fact of `found`, what they agree on is its annotation.
    pub(crate) fn dispatched_return(
        &self,
        class: &str,
        method: &str,
        found: &FunctionDecl,
        self_ty: &Ty,
        mut arg: impl FnMut(Option<u8>, Option<&str>) -> Option<Argument>,
    ) -> Option<Ty> {
        let handed = matches!(found.returns_param, Some((_, None)));
        let facts =
            (found.returns.as_deref()).is_some_and(|r| r.self_attr.is_some() || r.ty.is_some());
        if !handed && !facts {
            return None;
        }
        let project = self.project;
        let callee =
            project.method_targets(class, method, false, Excluded::NONE, self.kb, self.asker());
        let Callee::Project(keys, _) = &callee else {
            return None;
        };
        let decls: Vec<&FunctionDecl> = (keys.iter())
            .map(|k| project.function_decl(k))
            .collect::<Option<_>>()?;
        // Built once for every reader of the declarations: asks as production code. Where
        // another `class` statement's class may run another definition, the call's result is
        // one candidate whatever they agree on (`infer::Engine::member_result` opens it).
        let mut open = None;
        if project.method_alike_on_paths(
            class,
            (method, LookupOn::Instance),
            None,
            Asker::Production,
        ) && !project.instance_targets_complete(
            (class, LookupOn::Instance),
            method,
            Excluded::NONE,
            &callee,
            self.kb,
            Asker::Production,
        ) {
            // Past a base that may be another class, and where only a class a call makes replaces
            // the method, the result is one candidate too.
            let (on, own) = ((class, LookupOn::Instance), project.canonical(class));
            let runs = |c: &str| {
                let (on, asker) = ((c, LookupOn::Instance), Asker::Production);
                c.contains(MADE) || project.runs_a_target(on, &own, method, &callee, self.kb, asker)
            };
            let made = project.made_below(class, method, Asker::Production)
                && project.every_instance_class(class, Excluded::NONE, Asker::Production, runs);
            open = (project.rebound_on(on, (false, None), method, Asker::Production))
                .or(made.then_some(Opening::Candidate));
            (open == Some(Opening::Candidate)).then_some(())?;
        }
        let mut each: Vec<Ty> = Vec::with_capacity(decls.len());
        for d in decls {
            if d.reads_as_property() || d.returned_import.is_some() {
                return None;
            }
            let attr = d.returns.as_deref().and_then(|r| r.self_attr.as_deref());
            let first = u8::from(!d.is_staticmethod);
            let inferred = d.forwarded_return(project, self.asker(), first, &mut arg);
            let declared = match (attr, inferred) {
                (Some(attr), _) => project.held_attr(class, attr),
                (None, Some(t)) => project.declared_ty(&t),
                (None, None) => d.return_type.as_ref().and_then(|t| project.declared_ty(t)),
            };
            let returned = d.handed_back_for(project, self.kb, first, declared, &mut arg)?;
            each.push(d.call_type(returned.bind_self(Some(self_ty))?));
        }
        let first = each.pop()?;
        (each.iter().all(|t| *t == first)).then(|| first.opened_as(open))
    }
}

impl ProjectDecls {
    /// The class of the value reading `attr` on an instance held by module global `global` gives,
    /// marked open so unannotated attribute returns stay heuristic.
    pub(crate) fn global_held_attr(&self, global: &str, attr: &str, asker: Asker) -> Option<Ty> {
        let (module_name, name) = global.rsplit_once('.')?;
        let module = self.module(module_name)?;
        let ty = self
            .global_type(module, name, asker)
            .and_then(|t| self.declared_ty(&t))?;
        let class = ty.obj().map(|o| o.class.as_str())?;
        self.held_attr(class, attr).map(|t| t.opened())
    }

    /// The class of the value reading `attr` on an instance of the project class `class` gives,
    /// when the class's own methods decide it: its Priority 3 type ([`Self::member_type`]: an
    /// annotation, or the join of the stores where `__init__` or `__post_init__` establishes it)
    /// is an instance of one class, and every class whose code may store into such an instance
    /// ([`Self::instance_family`]) stores the attribute only through `self` in its own methods,
    /// never a value that may be `None` ([`super::ClassDecl::unowned_attrs`]). A store from
    /// another module, a store anywhere through a receiver of no class heki knows, which may be
    /// such an instance ([`super::StoresElsewhere::untyped_attrs`]), a store under a name heki
    /// cannot read through such a receiver ([`super::StoresElsewhere::untyped_unnamed`]), a
    /// deletion through one where a class of the family binds the name at class level
    /// ([`super::StoresElsewhere::untyped_deleted`]), and a getter of the name leave it open. The answer is kept per class and attribute for the life of the indexes, so
    /// the calls of a getter walk the family once.
    pub(crate) fn held_attr(&self, class: &str, attr: &str) -> Option<Ty> {
        self.read(|k| k.note(KeyKind::PropertyName, attr));
        if self.property_names.contains(attr) || self.attr_stored_untyped(attr) {
            return None;
        }
        let class = self.canonical(class);
        let key = (class.clone(), attr.to_owned());
        self.kept(&self.held_attrs, key, || {
            let family = self.instance_family(&class);
            for c in &family {
                let decl = self.class(c)?;
                let unowned = (decl.unowned_attrs.binary_search_by(|a| (**a).cmp(attr))).is_ok();
                if unowned || self.attr_stored_elsewhere(c, attr) {
                    return None;
                }
            }
            // A deletion through a receiver of unknown class leaves a read to find what the
            // class binds at class level.
            if self.attr_deleted_untyped(attr)
                && (family.iter()).any(|c| self.class_binding(c, attr) != ClassBinding::None)
            {
                return None;
            }
            let t =
                self.declared_ty(&self.member_type(&class, attr, false, super::Asker::Tests)?)?;
            matches!(t, Ty::Inst(_)).then_some(t)
        })
    }

    /// The classes of the family of the project class `class` ([`Self::instance_family`]) that
    /// the module `module` defines, when no code but theirs binds `attr` on an instance of
    /// `class`, as far as the stores that type the attribute tell ([`Self::member_type`]): no
    /// class of the family defined elsewhere stores it, binds it in its body or stores names heki
    /// cannot read, no other module stores it through a receiver of a class of the family or,
    /// by name, of no class heki knows, and no property has the name. With `value`, no class of
    /// the family declares a type for it that an instance of the class `value` may have (a
    /// dataclass field a constructor fills). What the code of `module` itself stores is the
    /// caller's to read.
    pub(crate) fn attr_bound_in_module(
        &self,
        class: &str,
        attr: &str,
        module: &str,
        value: Option<&str>,
    ) -> Option<Vec<String>> {
        self.read(|k| k.note(KeyKind::PropertyName, attr));
        let open = self.property_names.contains(attr) || self.attr_stored_untyped_by_name(attr);
        let names = |list: &[Box<str>]| list.binary_search_by(|a| (**a).cmp(attr)).is_ok();
        let declares = |t: &Ty, value: &str| {
            let classes = t.val().map(|v| v.instance_classes().to_vec());
            self.may_be_instance(classes.filter(|c| !c.is_empty()).as_deref(), value)
        };
        let mut own = Vec::new();
        for c in self.instance_family(&self.canonical(class)) {
            let decl = self.class(&c)?;
            let declared = decl.attr_types.get(attr);
            let here = (self.split_module(&c)).is_some_and(|(m, _)| m.module_name == module);
            let stored_elsewhere = !here
                && (decl.stored(attr).is_some()
                    || names(&decl.unowned_attrs)
                    || names(&decl.annotated_stores));
            if open
                || stored_elsewhere
                || self.stores_any_attr(&c, decl)
                || self.attr_stored_elsewhere(&c, attr)
                || self.class_binding(&c, attr) != super::ClassBinding::None
                || value.is_some_and(|v| declared.is_some_and(|t| declares(t, v)))
            {
                return None;
            }
            if here {
                own.push(c);
            }
        }
        Some(own)
    }

    /// Whether a value of the classes `classes` (`None`: classes heki does not know) may be an
    /// instance a call dispatches on as `class` ([`TypeCtx::alternative_method_callees`]): one
    /// of that class, or of a protocol, whose implementations a call dispatches on.
    pub(crate) fn may_be_instance(&self, classes: Option<&[String]>, class: &str) -> bool {
        classes.is_none_or(|cs| cs.iter().any(|c| c == class || self.is_protocol(c)))
    }
}

/// The items a call of the project functions `keys` gives: those every one returns
/// (`returned`), when they agree.
fn project_items(
    keys: &[FuncKey],
    returned: &dyn Fn(&FuncKey) -> Option<ReturnedItems>,
) -> Result<CallItems, NoItems> {
    let mut each = keys.iter().map(returned);
    let first = each.next().flatten().ok_or(NoItems::NotFollowed)?;
    each.all(|items| items.as_ref() == Some(&first))
        .then(|| CallItems {
            items: first,
            through: (keys.len() == 1).then(|| keys[0].clone()),
        })
        .ok_or(NoItems::NotFollowed)
}

impl ReturnedItems {
    /// The items of a catalog call's result, `api` as reports name the call.
    fn of_call(kind: ResultItems, api: String) -> Self {
        Self {
            kind,
            pieces: false,
            dropped: false,
            counted: false,
            api,
        }
    }

    /// What a value made from these items gives: the pieces `str.splitlines` cuts their text
    /// into (`text`), some of them (`dropped`), and only their count (`counted`). Pieces of
    /// pieces, and a count of items some of which may be left out, are none heki names.
    pub fn read_through(self, text: bool, dropped: bool, counted: bool) -> Option<Self> {
        let dropped = self.dropped || dropped;
        let counted = self.counted || counted;
        (!(self.pieces && text) && !(dropped && counted)).then_some(Self {
            pieces: self.pieces || text,
            dropped,
            counted,
            ..self
        })
    }

    /// What a report calls the items: none for text iterated as it is (its characters) or
    /// pieces of something other than text.
    pub fn named(&self) -> Option<&'static str> {
        match (self.kind, self.pieces) {
            (ResultItems::Rows, false) => Some("the rows"),
            (ResultItems::Lines, false) => Some("the lines"),
            (ResultItems::Entries, false) => Some("the entries"),
            (ResultItems::Text, true) => Some("the lines of the text"),
            _ => None,
        }
    }
}

/// The items `key`'s return fact gives ([`ReturnFact::items`]).
fn returned_items(project: &ProjectDecls, key: &FuncKey) -> Option<ReturnedItems> {
    project.function_decl(key)?.returns.as_ref()?.items.clone()
}

/// The receiver and method name of the bound method `v` holds (`m = obj.method`, through
/// copies).
fn bound_method<'i>(def: &dyn Fn(VarId) -> Option<&'i Inst>, v: VarId) -> Option<(VarId, &'i str)> {
    let mut cur = v;
    loop {
        match &def(cur)?.kind {
            InstKind::Copy { src, .. } => cur = *src,
            InstKind::AttrLoad { obj, attr, .. } => return Some((*obj, attr.as_str())),
            _ => return None,
        }
    }
}

/// [`super::FunctionDecl::returns`] of the module's functions (pass 1): what every `return` of every
/// definition of a name gives, inferred against the module's own declarations completed against
/// themselves. Only the functions some of whose returned items come from calls are inferred.
pub(super) fn record_return_facts(
    input: &ModuleInput<'_>,
    decls: &mut ModuleDecls,
    kb: &EffectiveEcosystemKb,
) {
    let constants = crate::paths::own_lasting_constants(decls, input.ir);
    let origins = ItemOrigins::of_returns(input.ir, &constants);
    let mut candidates: FxHashMap<&str, Vec<Returns>> = FxHashMap::default();
    let mut ruled_out: Vec<&str> = Vec::new();
    let mut passed: FxHashMap<&str, Option<PassedItems>> = FxHashMap::default();
    let mut classes: FxHashMap<&str, Option<ConstClass>> = FxHashMap::default();
    let mut none_after_catch: FxHashMap<&str, bool> = FxHashMap::default();
    let mut batches: FxHashMap<&str, Option<Batches>> = FxHashMap::default();
    // What every batch is cut with: a `range` with a step, or a function of `itertools` or
    // `more_itertools`.
    let may_batch = ["range", "itertools"]
        .iter()
        .any(|cut| input.source.contains(cut));
    for f in input
        .ir
        .functions
        .iter()
        .filter(|f| is_summarized_function(f))
    {
        let this = FnIndex::new(f, &input.ir.constants).returns_none_only_after_a_catch();
        *none_after_catch.entry(&f.qualname).or_insert(this) &= this;
        match returned_origins(&origins, decls, f) {
            Some(returns) => candidates.entry(&f.qualname).or_default().push(returns),
            None => ruled_out.push(&f.qualname),
        }
        let this = returned_param_items(&origins, decls, f);
        passed
            .entry(&f.qualname)
            .and_modify(|agreed| {
                if *agreed != this {
                    *agreed = None;
                }
            })
            .or_insert(this);
        if may_batch && !is_overload(f) {
            let this = Batching {
                f,
                ir: input.ir,
                decls,
                origins: &origins,
            }
            .read();
            (batches.entry(&f.qualname))
                .and_modify(|agreed| *agreed = agreed.filter(|b| Some(*b) == this))
                .or_insert(this);
        }
        let class = definition_class(decls, f);
        classes
            .entry(&f.qualname)
            .and_modify(|agreed| {
                if *agreed != class {
                    *agreed = None;
                }
            })
            .or_insert(class);
    }
    for q in ruled_out {
        candidates.remove(q);
    }
    let mut decided: FxHashMap<&str, ReturnFact> = FxHashMap::default();
    for (qualname, items) in passed {
        if let Some(items) = items {
            decided.entry(qualname).or_default().passed = Some(items);
        }
    }
    for (qualname, class) in classes {
        if let Some(class) = class {
            decided.entry(qualname).or_default().class = Some(class);
        }
    }
    for (qualname, agreed) in batches {
        if agreed.is_some() {
            decided.entry(qualname).or_default().batches = agreed;
        }
    }
    for (qualname, agreed) in none_after_catch {
        if agreed {
            decided.entry(qualname).or_default().none_after_catch = true;
        }
    }
    // Written with the other facts once they are decided: what a call of a method gives depends
    // on the project's stores and subclasses, which the module's own declarations do not see.
    for (qualname, attr) in returned_self_attrs(input, decls) {
        decided.entry(qualname).or_default().self_attr = Some(attr);
    }
    for (qualname, global_attr) in returned_global_attrs(input, decls) {
        decided.entry(qualname).or_default().global_attr = Some(global_attr);
    }
    let typed = typed_candidates(input, decls, kb);
    let platform = platform_tests(input, decls);
    if candidates.is_empty() && typed.is_empty() && platform.is_empty() {
        write_return_facts(decls, decided);
        return;
    }
    let own = ProjectDecls::new([decls.clone()]);
    let completed = ProjectDecls::new([complete_decls(input, decls.clone(), &own, kb)]);
    let facts = ReturnFacts {
        cx: TypeCtx::new(input, &completed, kb),
        candidates: &candidates,
        inferred: RefCell::default(),
        types: RefCell::default(),
    };
    for (qualname, items) in facts.in_passes() {
        decided.entry(qualname).or_default().items = Some(items);
    }
    for (qualname, definitions) in &typed {
        let returned = (facts.returned_type(definitions).map(|ty| (ty, 0)))
            .or_else(|| facts.forwarding_type(definitions));
        if let Some((ty, forwarded)) = returned {
            let fact = decided.entry(qualname).or_default();
            fact.ty = Some(ty);
            fact.forwarded = forwarded;
            fact.ty_globals = facts.globals_read(decls, definitions);
        }
    }
    for (qualname, definitions) in &platform {
        let mut truths = definitions.iter().map(|f| facts.windows_truth(f));
        let first = truths.next().flatten();
        if let Some(truth) = first.filter(|t| truths.all(|other| other == Some(*t))) {
            decided.entry(qualname).or_default().windows = Some(truth);
        }
    }
    write_return_facts(decls, decided);
}

/// The module members whose value tells the platform: `sys.platform`, `os.name`, and
/// `platform.system`, called.
const PLATFORM_READS: &[(&str, &str)] =
    &[("sys", "platform"), ("os", "name"), ("platform", "system")];

/// The definitions of each function of the module one of whose definitions may return a test of
/// the platform ([`ReturnFact::windows`]): it reads `sys.platform`, `os.name` or
/// `platform.system()`, and calling it gives what its body returns.
fn platform_tests<'f>(
    input: &'f ModuleInput<'_>,
    decls: &ModuleDecls,
) -> FxHashMap<&'f str, Vec<&'f IrFunction>> {
    // By name, in one pass over the instructions: the module a global holds, and the reads
    // of the platform through such a global (`import sys as s`, `s.platform`).
    let reads_platform = |f: &IrFunction| {
        let insts = || f.blocks.iter().flat_map(|b| &b.insts);
        let modules: FxHashMap<VarId, &str> = insts()
            .filter_map(|i| match &i.kind {
                InstKind::LoadGlobal { dst, name, .. } => {
                    Some((*dst, decls.fixed_import(name)?.as_str()))
                }
                _ => None,
            })
            .collect();
        let read = |obj: &VarId, member: &str| {
            modules
                .get(obj)
                .is_some_and(|m| PLATFORM_READS.contains(&(*m, member)))
        };
        let imported = |fqn: &&str| {
            fqn.rsplit_once('.')
                .is_some_and(|m| PLATFORM_READS.contains(&m))
        };
        modules.values().any(imported)
            || insts().any(|i| match &i.kind {
                InstKind::AttrLoad { obj, attr, .. } => read(obj, attr),
                InstKind::MethodCall { recv, method, .. } => read(recv, method),
                _ => false,
            })
    };
    let returns_body = |f: &IrFunction| {
        matches!(f.kind, FunctionKind::Sync)
            && !is_generator_function(f, decls)
            && keeps_body_result(f, decls)
    };
    let summarized = || (input.ir.functions.iter()).filter(|f| is_summarized_function(f));
    let tested: FxHashSet<&str> = summarized()
        .filter(|f| returns_body(f) && reads_platform(f))
        .map(|f| f.qualname.as_str())
        .collect();
    let mut out: FxHashMap<&str, Vec<&IrFunction>> = FxHashMap::default();
    for f in summarized().filter(|f| tested.contains(f.qualname.as_str())) {
        out.entry(&f.qualname).or_default().push(f);
    }
    out
}

fn write_return_facts(decls: &mut ModuleDecls, decided: FxHashMap<&str, ReturnFact>) {
    for (qualname, fact) in decided {
        if let Some(d) = decls.functions.get_mut(qualname) {
            d.returns = Some(Box::new(fact));
        }
    }
}

/// The methods of the module whose every definition returns the same attribute of the instance
/// it is called on ([`ReturnFact::self_attr`]: `return self._db`, through copies, which
/// [`super::handed_back_param`] decides), by qualname.
fn returned_self_attrs<'f>(
    input: &'f ModuleInput<'_>,
    decls: &ModuleDecls,
) -> Vec<(&'f str, Box<str>)> {
    let mut each: FxHashMap<&str, Option<Box<str>>> = FxHashMap::default();
    let mut cells = super::forwarded::Cells::new(input.ir);
    for f in input
        .ir
        .functions
        .iter()
        .filter(|f| is_summarized_function(f))
    {
        let on_instance = (decls.functions.get(&f.qualname))
            .is_some_and(|d| d.is_method && !d.is_staticmethod && !d.is_classmethod);
        let attr = match on_instance.then(|| super::handed_back_param(f, &mut cells, decls)) {
            Some(Some((0, Some(attr)))) => Some(Box::from(attr)),
            _ => None,
        };
        each.entry(&f.qualname)
            .and_modify(|a| {
                if *a != attr {
                    *a = None;
                }
            })
            .or_insert(attr);
    }
    let mut out: Vec<(&str, Box<str>)> = (each.into_iter())
        .filter_map(|(qualname, attr)| Some((qualname, attr?)))
        .collect();
    out.sort_unstable();
    out
}

/// `(module_global_name, attribute_name)` for a function returning `GLOBAL.attr`.
type GlobalAttr = (Box<str>, Box<str>);

/// The functions of the module whose every definition returns the same attribute of a module
/// global (`return _DB.conn`, [`ReturnFact::global_attr`]), by qualname.
fn returned_global_attrs<'f>(
    input: &'f ModuleInput<'_>,
    decls: &ModuleDecls,
) -> Vec<(&'f str, GlobalAttr)> {
    let mut each: FxHashMap<&str, Option<GlobalAttr>> = FxHashMap::default();
    for f in input
        .ir
        .functions
        .iter()
        .filter(|f| is_summarized_function(f))
    {
        let declared = decls
            .functions
            .get(&f.qualname)
            .and_then(|d| d.return_type.as_ref());
        let untyped = declared.is_none_or(|t| t.obj().is_some_and(|o| names_no_class(&o.class)));
        let found = untyped
            .then(|| returned_values(decls, f))
            .flatten()
            .and_then(|values| {
                let shape = FnShape::new(f);
                let mut pairs = values.iter().map(|v| {
                    let InstKind::AttrLoad { obj, attr, .. } =
                        &shape.inst(shape.copy_root(*v))?.kind
                    else {
                        return None;
                    };
                    let (InstKind::LoadGlobal { name, .. } | InstKind::LoadName { name, .. }) =
                        &shape.inst(shape.copy_root(*obj))?.kind
                    else {
                        return None;
                    };
                    Some((Box::from(decls.global_read(name)), Box::from(attr.as_str())))
                });
                let first = pairs.next()??;
                pairs.all(|p| p.as_ref() == Some(&first)).then_some(first)
            });
        each.entry(&f.qualname)
            .and_modify(|a| {
                if *a != found {
                    *a = None;
                }
            })
            .or_insert(found);
    }
    let mut out: Vec<(&str, GlobalAttr)> = (each.into_iter())
        .filter_map(|(qualname, pair)| Some((qualname, pair?)))
        .collect();
    out.sort_unstable();
    out
}

/// One definition whose returned values may say more than its annotation: the values, and what
/// they may say.
struct TypedReturns<'f> {
    f: &'f IrFunction,
    values: Vec<VarId>,
    returned: Returned,
}

/// What the values a definition returns may say beyond its annotation ([`typed_candidates`]).
enum Returned {
    /// A class narrower than the annotated one ([`ProjectDecls::narrower`]).
    Narrower(Ty),
    /// The named objects they are (a `def` or `lambda` the function makes, a function or class a
    /// name binds), where the annotation names no class (none, `Any`, `object`, `Callable`).
    Named,
    /// The instance of one class that the calls they are give (a construction of the class, a
    /// call the declarations or the catalog give a class), where the annotation names no class.
    Called,
}

/// The functions of the module whose every definition returns a value on every `return` and
/// whose values may say more than the annotation: one annotated with a class a narrower one may
/// specialize ([`ProjectDecls::specializes`]: a library class some catalog class has the methods
/// of, `sqlite3.Connection` of a connection on a file, or a class of the module that another of
/// its classes names as a base), or one whose annotation names no class and every value of
/// which may be a named object ([`may_return_named`]) or is what a call gives
/// ([`returned_without_class`]).
fn typed_candidates<'f>(
    input: &'f ModuleInput<'_>,
    decls: &ModuleDecls,
    kb: &EffectiveEcosystemKb,
) -> FxHashMap<&'f str, Vec<TypedReturns<'f>>> {
    let specializable = |class: &str| {
        kb.api_classes.values().any(|library| library == class)
            || decls
                .classes
                .values()
                .any(|c| c.bases.iter().any(|b| b == class))
    };
    let mut out: FxHashMap<&str, Vec<TypedReturns<'_>>> = FxHashMap::default();
    let mut ruled_out: Vec<&str> = Vec::new();
    for f in input
        .ir
        .functions
        .iter()
        .filter(|f| is_summarized_function(f))
    {
        let declared = decls
            .functions
            .get(&f.qualname)
            .and_then(|d| d.return_type.as_ref());
        let values = returned_values(decls, f);
        let returned = match (declared, &values) {
            (Some(t), Some(_)) if t.obj().is_some_and(|o| specializable(&o.class)) => {
                Some(Returned::Narrower(t.clone()))
            }
            (None, Some(values)) => returned_without_class(decls, f, values),
            (Some(t), Some(values)) if t.obj().is_some_and(|o| names_no_class(&o.class)) => {
                returned_without_class(decls, f, values)
            }
            (Some(t), Some(values))
                if names_no_item_class(t) && may_return_named(decls, &FnShape::new(f), values) =>
            {
                Some(Returned::Named)
            }
            _ => None,
        };
        match returned.zip(values) {
            Some((returned, values)) => out.entry(&f.qualname).or_default().push(TypedReturns {
                f,
                values,
                returned,
            }),
            None => ruled_out.push(&f.qualname),
        }
    }
    for q in ruled_out {
        out.remove(q);
    }
    out
}

/// Whether an annotation of `class` says nothing of the object a function returns that a named
/// object would not: `Any`, `object`, or any `Callable`.
fn names_no_class(class: &str) -> bool {
    super::of_any_class(class) || super::is_any_callable(class)
}

/// Whether an annotation `t` says nothing of a tuple of named objects a function returns that
/// the tuple would not: `tuple`, or a tuple whose items each name no class ([`names_no_class`]:
/// `tuple[Callable[[Field], None], Callable[[Field], None]]`, `tuple[Callable[..., Any], ...]`).
fn names_no_item_class(t: &Ty) -> bool {
    t.obj().is_some_and(|o| {
        let item = o.args.item();
        o.class == "builtins.tuple"
            && (item == Elem::Unknown
                || matches!(&item, Elem::Of(t) if t.obj().is_some_and(|i| names_no_class(&i.class))))
    })
}

/// Whether `t` is a named object, one of several, or a tuple of known length of them: what a
/// [`Returned::Named`] fact keeps.
fn names_objects(t: &Ty) -> bool {
    if !Ty::named(t).is_empty() {
        return true;
    }
    t.obj().is_some_and(|o| {
        o.class == "builtins.tuple"
            && matches!(&o.args, Args::Tuple(es) if !es.is_empty()
                && es.iter().all(|e| matches!(e, Elem::Of(t) if !Ty::named(t).is_empty())))
    })
}

/// What the values `f` returns may say where its annotation names no class: the named objects
/// they may be ([`may_return_named`]), or the class of the instance the calls they are give
/// when each is a call or awaits one. A value made another way (a parameter, an attribute, a
/// display) is not inferred: an instance's attribute holds what the whole project stores
/// there, which the module's own declarations do not see.
fn returned_without_class(
    decls: &ModuleDecls,
    f: &IrFunction,
    values: &[VarId],
) -> Option<Returned> {
    let shape = FnShape::new(f);
    if may_return_named(decls, &shape, values) {
        return Some(Returned::Named);
    }
    let made_by = |v: VarId| shape.inst(shape.copy_root(v)).map(|i| &i.kind);
    let is_call = |kind: Option<&InstKind>| {
        matches!(
            kind,
            Some(InstKind::Call { .. } | InstKind::MethodCall { .. })
        )
    };
    values
        .iter()
        .all(|v| match made_by(*v) {
            Some(InstKind::Await { value, .. }) => is_call(made_by(*value)),
            kind => is_call(kind),
        })
        .then_some(Returned::Called)
}

/// Whether every value `f` returns may be a named object, or a tuple display of them (`return
/// first, second`), by what makes it: a `def` or `lambda` of `f`, a name its module binds to a
/// definition, an import, or an alias, or a name a scope enclosing it binds. Only such functions
/// are inferred for a [`Returned::Named`] fact.
fn may_return_named(decls: &ModuleDecls, shape: &FnShape<'_>, values: &[VarId]) -> bool {
    values
        .iter()
        .all(|v| match shape.inst(shape.copy_root(*v)).map(|i| &i.kind) {
            Some(InstKind::AllocBuiltin {
                kind: BuiltinKind::Tuple,
                elems,
                ..
            }) => elems.iter().all(|e| may_be_named(decls, shape, *e)),
            _ => may_be_named(decls, shape, *v),
        })
}

/// Whether `v` may be a named object ([`may_return_named`]).
fn may_be_named(decls: &ModuleDecls, shape: &FnShape<'_>, v: VarId) -> bool {
    let named = |name: &str| {
        decls.functions.contains_key(name)
            || decls.classes.contains_key(name)
            || decls.imports.contains_key(name)
            || decls.aliases.contains_key(name)
            || decls.alias_paths.contains_key(name)
    };
    match shape.inst(shape.copy_root(v)).map(|i| &i.kind) {
        Some(InstKind::LoadGlobal { name, .. } | InstKind::LoadName { name, .. }) => named(name),
        Some(
            InstKind::LoadDeref { .. }
            | InstKind::LoadCell { .. }
            | InstKind::MakeClosure {
                func_id: Some(_), ..
            },
        ) => true,
        _ => false,
    }
}

/// The positions of the parameters of `f` that default to `None` and whose annotation, if any,
/// names no class (`names_class` false: `Any`, `object`, a type variable), passed by position or
/// keyword (not `*args` or `**kwargs`), the first 64: those a call may leave out or pass anything
/// to, which a return may hand on ([`ReturnFacts::forwarding_type`]).
fn forwardable_params(f: &IrFunction, names_class: impl Fn(&str) -> bool) -> Vec<usize> {
    (f.params.iter().take(64).enumerate())
        .filter(|(_, p)| {
            !p.is_vararg
                && !p.is_kwarg
                && !p.annotation.as_deref().is_some_and(&names_class)
                && matches!(p.default, Some(heki_ir::ConstLiteral::None))
        })
        .map(|(i, _)| i)
        .collect()
}

/// An instance of a class of its own for the parameter at position `i`, which no code names
/// ([`ReturnFacts::forwarding_type`]).
fn own_instance(i: usize) -> Ty {
    Ty::inst(format!("<parameter {i}>"))
}

/// [`ReturnFact::class`] of one definition: calling a plain function gives what it returns (an
/// `async def` gives a coroutine).
fn definition_class(decls: &ModuleDecls, f: &IrFunction) -> Option<ConstClass> {
    if f.kind != FunctionKind::Sync {
        return None;
    }
    crate::guards::agreed_class(&FnShape::new(f), &returned_values(decls, f)?)
}

/// Whether a `return` of `f`, whose types are `inferred`, gives a value open there
/// ([`Inferred::open_in`]): a class an `isinstance` test lets through may give what a call
/// returns, whatever the declarations say.
fn returns_open(inferred: &Inferred, f: &IrFunction) -> bool {
    (f.blocks.iter())
        .any(|b| matches!(b.terminator, Terminator::Return(Some(v)) if inferred.open_in(b.id, v)))
}

/// The value of every `return` of `f`, when calling it runs its body and gives what it returns,
/// or reading it on an instance does (a property's getter: [`super::reads_body_result`]), and
/// each `return` gives a value.
pub(super) fn returned_values(decls: &ModuleDecls, f: &IrFunction) -> Option<Vec<VarId>> {
    if !matches!(f.kind, FunctionKind::Sync | FunctionKind::Async)
        || is_generator_function(f, decls)
        || !(keeps_body_result(f, decls) || reads_body_result(f, decls))
    {
        return None;
    }
    let values: Vec<VarId> = f
        .blocks
        .iter()
        .filter_map(|bb| match bb.terminator {
            Terminator::Return(value) => Some(value),
            _ => None,
        })
        .collect::<Option<_>>()?;
    (!values.is_empty()).then_some(values)
}

/// The items of one parameter every `return` of `f` gives ([`ReturnFact::passed`]), when calling
/// `f` runs its body and gives what it returns: each returned value's items all come from that
/// positional parameter ([`ItemOrigins::of_value`]), read the same way, or the value has none (an
/// empty display, which leaves the parameter's items out).
fn returned_param_items(
    origins: &ItemOrigins<'_>,
    decls: &ModuleDecls,
    f: &IrFunction,
) -> Option<PassedItems> {
    let budget = Budget::of_function("heki_effect::resolver::returns", f);
    let mut agreed: Option<PassedItems> = None;
    let mut none_returned = false;
    for value in returned_values(decls, f)? {
        let Answer::Known(found) = origins.of_value(&budget, f.id, value) else {
            return None;
        };
        none_returned |= found.is_empty();
        for o in found {
            let ItemSource::Param(param) = o.source else {
                return None;
            };
            let positional = (f.params.get(usize::from(param)))
                .is_some_and(|p| !p.is_vararg && !p.is_kwarg && !p.kw_only);
            (o.function == f.id && positional).then_some(())?;
            let var = f.params.get(usize::from(param))?.var;
            (!origins.param_may_change(f.id, var)).then_some(())?;
            let this = PassedItems {
                param,
                dropped: o.dropped,
                counted: o.carries == heki_ir::Carries::Count,
            };
            if *agreed.get_or_insert(this) != this {
                return None;
            }
        }
    }
    let mut items = agreed?;
    items.dropped |= none_returned;
    (!(items.dropped && items.counted)).then_some(items)
}

/// The calls the items of the values one definition returns come from.
struct Returns {
    calls: Vec<ReturnedCall>,
}

/// A call the items of a returned value come from ([`ItemSource::Call`]), and how the value
/// reads them ([`heki_ir::ItemOrigin::text`], [`heki_ir::ItemOrigin::carries`]).
struct ReturnedCall {
    function: heki_ir::FunctionId,
    block: heki_ir::BlockId,
    index: u32,
    text: bool,
    dropped: bool,
    counted: bool,
}

/// The values every `return` of `f` gives with their item origins, when each returns a value
/// whose items all come from calls and calling `f` runs its body and gives what it returns.
fn returned_origins(
    origins: &ItemOrigins<'_>,
    decls: &ModuleDecls,
    f: &IrFunction,
) -> Option<Returns> {
    let budget = Budget::of_function("heki_effect::resolver::returns", f);
    let mut calls = Vec::new();
    for value in returned_values(decls, f)? {
        let Answer::Known(found) = origins.of_value(&budget, f.id, value) else {
            return None;
        };
        (!found.is_empty()).then_some(())?;
        for o in found {
            let ItemSource::Call { block, index } = o.source else {
                return None;
            };
            calls.push(ReturnedCall {
                function: o.function,
                block,
                index,
                text: o.text,
                dropped: o.dropped,
                counted: o.carries == heki_ir::Carries::Count,
            });
        }
    }
    (!calls.is_empty()).then_some(Returns { calls })
}

/// The return facts of one module being decided.
struct ReturnFacts<'c, 'f> {
    cx: TypeCtx<'c>,
    candidates: &'c FxHashMap<&'f str, Vec<Returns>>,
    /// The types of each function a returned call is in, and of each typed candidate's
    /// definition, inferred once for both facts.
    inferred: RefCell<FxHashMap<heki_ir::FunctionId, Rc<Inferred>>>,
    /// The values of [`Self::inferred`] the item origins read.
    types: RefCell<FxHashMap<heki_ir::FunctionId, Rc<FxHashMap<VarId, Val>>>>,
}

impl<'f> ReturnFacts<'_, 'f> {
    /// What the definition `f` returns on Windows ([`ReturnFact::windows`]); `None` for a
    /// definition that is no sync function returning what its body returns.
    fn windows_truth(&self, f: &IrFunction) -> Option<bool> {
        let decls = self.cx.module;
        let defined = matches!(f.kind, FunctionKind::Sync)
            && !is_generator_function(f, decls)
            && keeps_body_result(f, decls);
        let shape = FnShape::new(f);
        let types = self.cx.infer(f);
        let key = FuncKey {
            module: decls.module_name.clone(),
            qualname: f.qualname.clone(),
        };
        let px = crate::fs_paths::PathCx::new(&self.cx, &shape, &key, &types);
        let budget = Budget::of_function("heki_effect::resolver::returns::windows", f);
        px.returned_on_windows(&budget).filter(|_| defined)
    }

    /// The facts of the candidates, by qualname: each pass decides every candidate from the
    /// facts of the pass before (a function returning what another of the module returns has
    /// its fact one pass after it), until no fact changes or [`MAX_RETURN_PASSES`] passes. A
    /// fact, once decided, stays: a pass only adds facts, so the facts do not depend on the
    /// order of the candidates. Past the bound, a function down a longer chain gets none.
    fn in_passes(&self) -> FxHashMap<&'f str, ReturnedItems> {
        let mut facts: FxHashMap<&'f str, ReturnedItems> = FxHashMap::default();
        for _ in 0..MAX_RETURN_PASSES {
            let next: FxHashMap<&'f str, ReturnedItems> = self
                .candidates
                .iter()
                .filter_map(|(q, definitions)| Some((*q, self.agreed(definitions, &facts)?)))
                .collect();
            if next == facts {
                break;
            }
            facts = next;
        }
        facts
    }

    /// The items all of `definitions` return, when they agree, by the facts `facts` of the
    /// module's functions.
    fn agreed(
        &self,
        definitions: &[Returns],
        facts: &FxHashMap<&str, ReturnedItems>,
    ) -> Option<ReturnedItems> {
        let module = &self.cx.module.module_name;
        let returned = |key: &FuncKey| {
            (key.module == *module)
                .then(|| facts.get(key.qualname.as_str()).cloned())
                .flatten()
        };
        let mut each = definitions
            .iter()
            .flat_map(|d| &d.calls)
            .map(|o| self.origin_items(o, &returned));
        let first = each.next().flatten()?;
        each.all(|items| items.as_ref() == Some(&first))
            .then_some(first)
    }

    /// The type every value of `definitions` returns, past what the annotations say: one class
    /// narrower than the annotation, or the instance of one class where the annotation names
    /// none, that they agree on, or the named objects they are, when each is one
    /// ([`Returned::Named`]: a function returning one of two functions returns one of them).
    /// Open where a definition returns an open value ([`returns_open`]).
    fn returned_type(&self, definitions: &[TypedReturns<'_>]) -> Option<Ty> {
        let open = (definitions.iter()).any(|d| returns_open(&self.inferred(d.f), d.f));
        let ty = self.agreed_type(definitions)?;
        Some(if open { ty.opened() } else { ty })
    }

    /// [`Self::returned_type`] before it is opened.
    fn agreed_type(&self, definitions: &[TypedReturns<'_>]) -> Option<Ty> {
        let project = self.cx.project;
        let mut each = definitions.iter().flat_map(|d| {
            let inferred = self.inferred(d.f);
            let declared = match &d.returned {
                Returned::Narrower(t) => project.declared_ty(t),
                Returned::Named | Returned::Called => None,
            };
            d.values
                .iter()
                .map(|v| {
                    let t = inferred.ty(*v)?;
                    match &d.returned {
                        Returned::Narrower(_) => declared
                            .as_ref()
                            .is_some_and(|declared| project.narrower(t, declared, self.cx.kb))
                            .then(|| t.clone()),
                        Returned::Named => names_objects(t).then(|| t.clone()),
                        Returned::Called => matches!(t, Ty::Inst(_)).then(|| t.clone()),
                    }
                })
                .collect::<Vec<_>>()
        });
        let first = each.next().flatten()?;
        if !first.named().is_empty() {
            let mut named: Vec<String> = first.named().to_vec();
            for t in each {
                let t = t?;
                // A definition giving an instance where another gives a named object.
                (!t.named().is_empty()).then_some(())?;
                named.extend(t.named().iter().cloned());
            }
            return Ty::one_of(named);
        }
        each.all(|t| t.as_ref() == Some(&first)).then_some(first)
    }

    /// [`Self::returned_type`] of the one definition of a function (a function defined twice may
    /// take its parameters otherwise in each, while a call binds them by the declaration kept),
    /// each of whose values is what a call gives ([`Returned::Called`]), where a value is of no
    /// one class only by what it hands on of the parameters that default to `None` and no
    /// annotation types ([`forwardable_params`]): inferred with those holding `None` (no
    /// value), every value is an instance of the one class they agree on, and inferred with each
    /// holding an instance of a class of its own that no code names, every value is that
    /// instance joined with the instances of the parameters it holds as they are, and of no
    /// other class. Those parameters are the [`ReturnFact::forwarded`] ones: a call of the
    /// function gives the instance joined with what it passes them. A parameter the value holds
    /// otherwise (an item of a list it makes, the result of calling one of its methods) leaves
    /// the value open, and so does a value an open test leaves open ([`returns_open`]).
    fn forwarding_type(&self, definitions: &[TypedReturns<'_>]) -> Option<(Ty, u64)> {
        let [d] = definitions else {
            return None;
        };
        let Returned::Called = d.returned else {
            return None;
        };
        let params = forwardable_params(d.f, |a| self.cx.annotation_names_class(d.f, a));
        if params.is_empty() {
            return None;
        }
        let seeded = |seed: &dyn Fn(usize) -> Option<Ty>| {
            let seeds = params.iter().map(|&i| (i, seed(i))).collect();
            self.cx.infer_with_params(d.f, seeds)
        };
        let none = seeded(&|_| None);
        let own = seeded(&|i| Some(own_instance(i)));
        let mut agreed: Option<Ty> = None;
        let mut forwarded = 0u64;
        for v in &d.values {
            let ty = none.ty(*v).filter(|t| matches!(t, Ty::Inst(_)))?;
            let held = own.ty(*v)?;
            let mut joined = ty.clone();
            for &i in &params {
                let instance = own_instance(i);
                let class = instance.obj().map(|o| &o.class);
                if held.members().iter().any(|o| Some(&o.class) == class) {
                    joined = self.cx.join(&joined, &instance)?;
                    forwarded |= 1 << i;
                }
            }
            (joined == *held && agreed.as_ref().is_none_or(|a| a == ty)).then_some(())?;
            agreed = Some(ty.clone());
        }
        (forwarded != 0).then_some(())?;
        let agreed = agreed?;
        let open = returns_open(&none, d.f) || returns_open(&own, d.f);
        Some((if open { agreed.opened() } else { agreed }, forwarded))
    }

    /// The module globals `definitions` read, by the fqn each name reads ([`ReturnFact::ty_globals`]):
    /// what an import binds, or the module's own global; and the member of a module they load
    /// (`pkg.models.Other` of `models.Other()`), which another module may rebind.
    fn globals_read(&self, decls: &ModuleDecls, definitions: &[TypedReturns<'_>]) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for d in definitions {
            let inferred = self.inferred(d.f);
            for i in d.f.blocks.iter().flat_map(|b| &b.insts) {
                match &i.kind {
                    InstKind::LoadGlobal { name, .. } => out.push(decls.global_read(name)),
                    InstKind::MethodCall {
                        recv: owner,
                        method: member,
                        ..
                    }
                    | InstKind::AttrLoad {
                        obj: owner,
                        attr: member,
                        ..
                    } => {
                        if let Some(Ty::Ref(module)) = inferred.ty(*owner) {
                            out.push(format!("{module}.{member}"));
                        }
                    }
                    _ => {}
                }
            }
        }
        out.sort();
        out.dedup();
        out
    }

    /// The types of `f`, inferred once.
    fn inferred(&self, f: &IrFunction) -> Rc<Inferred> {
        if let Some(done) = self.inferred.borrow().get(&f.id) {
            return Rc::clone(done);
        }
        let inferred = self.cx.infer_types(f);
        self.inferred
            .borrow_mut()
            .insert(f.id, Rc::clone(&inferred));
        inferred
    }

    /// The items of the returned value whose items come from the call `call`.
    fn origin_items(
        &self,
        call: &ReturnedCall,
        returned: &dyn Fn(&FuncKey) -> Option<ReturnedItems>,
    ) -> Option<ReturnedItems> {
        let f = self.cx.ir().function(call.function);
        let inst = f
            .block(call.block)
            .insts
            .get(usize::try_from(call.index).ok()?)?;
        let types = Rc::clone(
            self.types
                .borrow_mut()
                .entry(f.id)
                .or_insert_with(|| Rc::new(self.inferred(f).vals())),
        );
        let shape = FnShape::new(f);
        let def = |v: VarId| shape.inst(v);
        // A count the code fixes is no data's.
        self.cx
            .fixed_call_items(&types, &def, inst)
            .is_none()
            .then_some(())?;
        // Pass 1 follows no project call to the argument it is passed.
        let called = self
            .cx
            .call_items(
                &|v| types.get(&v).map(Cow::Borrowed),
                &def,
                inst,
                returned,
                &|_| None,
            )
            .ok()?;
        called
            .items
            .read_through(call.text, call.dropped, call.counted)
    }
}
