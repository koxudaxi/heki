//! Functions that call a value they are handed: `each(xs, visit)` calling `visit(x)`, or
//! `apply(c, fields)` calling `c.name(f)` of the module `c` holds, directly, in a function nested
//! in it, or by handing it on (`run_all(xs, visit)` calling `each(xs, visit)`, also through an
//! import's attribute or a method of the caller's own receiver: `self.each(xs, visit)`). Pass 1
//! records each function's own calls of its parameters and the calls that hand them on
//! ([`record`]); completing a module decides [`FunctionDecl::calls_params`],
//! [`FunctionDecl::awaits_params`], and [`FunctionDecl::calls_members`] through those calls,
//! across any number of modules ([`complete`]). A call binding such a parameter to a known
//! function, or to a module defining the member, runs that function there (the summaries' sites
//! of handed callables).

use super::binding;
use super::forwarded::{self, ForwardingCall};
use super::{Asker, Callee};
use super::{CapturedParams, FunctionDecl, FunctionItems, ModuleDecls, ProjectDecls};
use super::{func_qualname, is_any_module, is_summarized_function};
use crate::types::Excluded;
use crate::{FuncKey, ModuleInput};
use heki_ir::small::{SmallMap, SmallSet};
use heki_ir::walk::{Answer, Budget, Facts, FnShape, KeySet, Or, Sparse, Visit, fixpoint, reach};
use heki_ir::{InstKind, IrFunction, ModuleIr, VarId};
use heki_kb::EffectiveEcosystemKb;
use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};

/// The owner of the budget of a module's [`complete`].
const OWNER: &str = "heki_effect::resolver::handed";

/// A call that may hand a parameter of the calling function on ([`FunctionDecl::handing`]): of a
/// project function by name, with the parameters its arguments are, or of a function nested in
/// the caller, which reads the caller's parameters through its closure cells too.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HandingCall {
    /// The callee named as a global of the module, or by its qualname when `nested`.
    pub call: ForwardingCall,
    /// The callee is a function nested in the caller, called there or handed to a builtin that
    /// calls it once per item (`map(each, xs)`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub nested: bool,
    /// The call is awaited: an `async def` callee runs its body there.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub awaited: bool,
    /// The callee is a method called on the caller's own receiver (`self.each(xs, fn)` in an
    /// instance method): `call.callee` is the class's fqn and the method's name, the receiver
    /// its first position, and each implementation of the class or a project subclass may run.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub on_receiver: bool,
}

impl HandingCall {
    /// The parameter of the caller the call binds to parameter `k` of `callee`: a static method
    /// called on the receiver binds no receiver, so its positions start past it.
    fn binds(&self, callee: &FunctionDecl, k: u8) -> Option<u8> {
        let skipped = usize::from(self.on_receiver && callee.is_staticmethod);
        self.call.binds_past(callee, k, skipped)
    }
}

/// A call of a member of a parameter (`c.name(f)`), which runs the function `name` of a module
/// the parameter is bound to ([`FunctionDecl::calls_members`]).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct CalledMember {
    /// The parameter (a nested scope's captured one at its position).
    pub param: u8,
    pub name: Box<str>,
    /// The call is awaited: an `async def` the module defines runs its body there.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub awaited: bool,
}

/// A call of an item of a parameter at a constant position (`checks[0](node)`, or `first(node)`
/// after `first, second = checks`), which runs the element a tuple display bound to the parameter
/// holds there ([`SparseDecls::called_items`]).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct CalledItem {
    pub param: u8,
    pub item: u8,
    /// The call is awaited: an `async def` element runs its body there.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub awaited: bool,
}

/// Record, for each function of the module, the parameters it calls and awaits itself, the
/// calls that may hand them on, and the parameters it stores or passes as themselves
/// ([`FunctionDecl::passes_params`]).
pub(super) fn record(
    ir: &ModuleIr,
    decls: &mut ModuleDecls,
    captured: &FxHashMap<&str, CapturedParams>,
) {
    let cells = crate::infer::ParamCells::of(ir);
    let mut found: Vec<(&str, Own)> = Vec::new();
    for f in ir.functions.iter().filter(|f| is_summarized_function(f)) {
        let own = Own::of(ir, f, decls, &cells, captured.get(f.qualname.as_str()));
        if own.calls != 0
            || own.awaits != 0
            || own.passes != 0
            || !own.handing.is_empty()
            || !own.members.is_empty()
            || !own.items.is_empty()
        {
            found.push((&f.qualname, own));
        }
    }
    // The definitions of one qualname share a declaration: it calls what any of them calls.
    let mut called_items: SmallMap<&str, SmallSet<CalledItem>> = SmallMap::new();
    for (qualname, own) in found {
        let decl =
            (decls.functions.get_mut(qualname)).expect("pass 1 declares every summarized function");
        decl.calls_params |= own.calls;
        decl.awaits_params |= own.awaits;
        decl.passes_params |= own.passes;
        let mut handing = decl.handing.take().map(Vec::from).unwrap_or_default();
        handing.extend(own.handing);
        decl.handing = (!handing.is_empty()).then(|| handing.into_boxed_slice());
        let kept = decl.calls_members.take().map(Vec::from).unwrap_or_default();
        let members: KeySet<CalledMember> = kept.into_iter().chain(own.members).collect();
        decl.calls_members = boxed_members(&members);
        called_items.entry(qualname).or_default().extend(own.items);
    }
    decls.set_called_items(
        called_items
            .into_iter()
            .filter(|(_, items)| !items.is_empty())
            .map(|(qualname, items)| FunctionItems {
                qualname: qualname.into(),
                items: items.iter().cloned().collect(),
            }),
    );
}

/// [`FunctionDecl::calls_members`] of a set of members: `None` for none.
fn boxed_members(members: &KeySet<CalledMember>) -> Option<Box<[CalledMember]>> {
    (!members.is_empty()).then(|| members.iter().cloned().collect())
}

/// The parameters of `f` (bit `i`) that may hold a module whose members it calls: those with no
/// annotation or one naming `types.ModuleType`, past a method's receiver (its class decides what
/// its members are) and never `*args` / `**kwargs`; and every captured position of a nested scope
/// (its enclosing function's parameter decides).
fn module_params(f: &IrFunction, decls: &ModuleDecls, captured: Option<&CapturedParams>) -> u64 {
    let receiver = f.owner_class_qualname.is_some()
        && !f.has_decorator(&["staticmethod"], heki_ast::Branches::Any);
    let may_be_module = |annotation: Option<&str>| {
        annotation.is_none_or(|a| {
            (decls.resolve_annotation_ty(a))
                .is_some_and(|t| t.obj().is_some_and(|o| is_any_module(&o.class)))
        })
    };
    let own = (f.params.iter().enumerate().take(64))
        .skip(usize::from(receiver))
        .filter(|(_, p)| !p.is_vararg && !p.is_kwarg && may_be_module(p.annotation.as_deref()))
        .fold(0u64, |m, (i, _)| m | 1u64 << i);
    let cells = captured.map_or(0, |c| u64::MAX.checked_shl(u32::from(c.first)).unwrap_or(0));
    own | cells
}

/// What one definition does itself with its parameters ([`record`]).
struct Own {
    calls: u64,
    awaits: u64,
    passes: u64,
    handing: Vec<HandingCall>,
    members: Vec<CalledMember>,
    items: Vec<CalledItem>,
}

impl Own {
    fn of(
        ir: &ModuleIr,
        f: &IrFunction,
        decls: &ModuleDecls,
        cells: &crate::infer::ParamCells,
        captured: Option<&CapturedParams>,
    ) -> Self {
        let defs: FxHashMap<VarId, &InstKind> = (f.blocks.iter().flat_map(|b| &b.insts))
            .filter_map(|i| Some((i.kind.dst()?, &i.kind)))
            .collect();
        let values = Values {
            ir,
            f,
            shape: FnShape::new(f),
            defs: &defs,
            cells,
            captured,
        };
        let mut own = Self {
            calls: 0,
            awaits: 0,
            passes: 0,
            handing: Vec::new(),
            members: Vec::new(),
            items: Vec::new(),
        };
        // A cell of an enclosing function's parameter is no parameter of this function.
        let own_params = match f.params.len() {
            n @ 0..64 => (1u64 << n) - 1,
            _ => u64::MAX,
        };
        let module_params = module_params(f, decls, captured);
        // An instance method's receiver is its first parameter: a method it calls on it may run
        // what it is handed.
        let receiver_class = (f.owner_class_qualname.as_deref())
            .filter(|_| !f.has_decorator(&["staticmethod", "classmethod"], heki_ast::Branches::Any))
            .filter(|_| f.params.first().is_some_and(|p| !p.is_vararg && !p.kw_only))
            .map(|class| format!("{}.{class}", decls.module_name));
        for kind in f.blocks.iter().flat_map(|b| &b.insts).map(|i| &i.kind) {
            let passed = match kind {
                InstKind::AttrStore { value, .. } => std::slice::from_ref(value),
                InstKind::Call { args, .. } | InstKind::MethodCall { args, .. } => args.as_slice(),
                _ => &[],
            };
            let keywords = match kind {
                InstKind::Call { kwargs, .. } | InstKind::MethodCall { kwargs, .. } => {
                    kwargs.as_slice()
                }
                _ => &[],
            };
            for v in passed.iter().chain(keywords.iter().map(|(_, v)| v)) {
                own.passes |= values.params(*v) & own_params;
            }
            let mut param = |v: VarId| one_param(values.params(v));
            if let InstKind::MethodCall {
                recv,
                method,
                args,
                kwargs,
                is_awaited,
                star_from,
                ..
            } = kind
            {
                let receiver = values.params(*recv);
                own.members
                    .extend(bits(receiver & module_params).map(|param| CalledMember {
                        param,
                        name: method.as_str().into(),
                        awaited: *is_awaited,
                    }));
                let handing = match ForwardingCall::of(kind, &defs, decls, &mut param) {
                    Some(call) => Some((call, false)),
                    None => (receiver_class.as_deref())
                        .filter(|_| receiver == 1)
                        .and_then(|class| {
                            let callee = format!("{class}.{method}");
                            receiver_call(&callee, args, kwargs, *star_from, &mut param)
                        })
                        .map(|call| (call, true)),
                };
                own.handing
                    .extend(handing.map(|(call, on_receiver)| HandingCall {
                        call,
                        nested: false,
                        awaited: *is_awaited,
                        on_receiver,
                    }));
                continue;
            }
            let InstKind::Call {
                callee_var: Some(called),
                args,
                kwargs,
                is_awaited,
                star_from,
                ..
            } = kind
            else {
                continue;
            };
            let params = values.params(*called);
            own.calls |= params;
            if params == 0
                && let Some((param, item)) = values.param_item(*called)
            {
                own.items.push(CalledItem {
                    param,
                    item,
                    awaited: *is_awaited,
                });
            }
            if *is_awaited {
                own.awaits |= params;
            }
            let handing = match values.nested(*called) {
                Some(qualname) => Some((
                    nested_call(qualname, args, kwargs, *star_from, &mut param),
                    true,
                )),
                None => ForwardingCall::of(kind, &defs, decls, &mut param).map(|c| (c, false)),
            };
            own.handing
                .extend(handing.map(|(call, nested)| HandingCall {
                    call,
                    nested,
                    awaited: *is_awaited,
                    on_receiver: false,
                }));
            // A builtin calling a nested function once per item calls it here.
            let builtin = match defs.get(called) {
                Some(InstKind::LoadGlobal { name, .. })
                    if !decls.imports.contains_key(name) && !decls.binds(name) =>
                {
                    Some(format!("builtins.{name}"))
                }
                _ => None,
            };
            let per_item = builtin.and_then(|symbol| {
                crate::consumption::per_item_callable(&symbol, args, kwargs, *star_from)
            });
            if let Some(qualname) = per_item.and_then(|p| values.nested(p.callable)) {
                own.handing.push(HandingCall {
                    call: nested_call(qualname, &[], &[], None, &mut param),
                    nested: true,
                    awaited: false,
                    on_receiver: false,
                });
            }
        }
        own
    }
}

/// A call of the nested function `qualname`, with the parameters its arguments are.
fn nested_call(
    qualname: &str,
    args: &[VarId],
    kwargs: &[(Option<String>, VarId)],
    star_from: Option<u8>,
    param: &mut dyn FnMut(VarId) -> Option<u8>,
) -> ForwardingCall {
    // A keyword binds its parameter by name whatever `*` unpacks.
    let before_star = star_from.map_or(args.len(), |s| args.len().min(usize::from(s)));
    ForwardingCall {
        callee: qualname.into(),
        positional: args[..before_star].iter().map(|a| param(*a)).collect(),
        keywords: (kwargs.iter())
            .filter_map(|(name, v)| Some((Box::from(name.as_deref()?), param(*v)?)))
            .collect(),
    }
}

/// A call of the method `callee` (the class's fqn and the method's name) on the caller's
/// receiver, the receiver its first position: one when an argument past it is a parameter.
fn receiver_call(
    callee: &str,
    args: &[VarId],
    kwargs: &[(Option<String>, VarId)],
    star_from: Option<u8>,
    param: &mut dyn FnMut(VarId) -> Option<u8>,
) -> Option<ForwardingCall> {
    let mut call = nested_call(callee, args, kwargs, star_from, param);
    if call.positional.iter().all(Option::is_none) && call.keywords.is_empty() {
        return None;
    }
    call.positional = std::iter::once(Some(0)).chain(call.positional).collect();
    Some(call)
}

/// The function's own parameters (bit `i`) `var` may be as itself, as [`Values::params`] finds
/// them: a call of `var` is a call of each in [`FunctionDecl::calls_params`].
pub(crate) fn own_params(shape: &FnShape<'_>, f: &IrFunction, var: VarId) -> u64 {
    (binding::choices(shape, f, var)).fold(0, |m, v| {
        m | binding::own_param(f, v).map_or(0, |i| 1u64 << i)
    })
}

/// The parameter of the function that `var` is whichever value it holds, through copies and one
/// choice: only then is a call of `var` a call of that parameter and of nothing else.
pub(crate) fn sole_param(shape: &FnShape<'_>, f: &IrFunction, var: VarId) -> Option<u8> {
    let mut sole = None;
    for v in binding::choices(shape, f, var) {
        let i = binding::own_param(f, v)?;
        if sole.is_some_and(|k| k != i) {
            return None;
        }
        sole = Some(i);
    }
    sole
}

impl FunctionDecl {
    /// The parameters a call handing values on ([`Self::handing`]) may bind: every one when it
    /// calls a nested function, which reads them through its closure cells.
    pub(crate) fn hands_on_params(&self) -> u64 {
        (self.handing.iter().flatten()).fold(0, |m, h| {
            if h.nested {
                return u64::MAX;
            }
            let positional = h.call.positional.iter().flatten();
            let keywords = h.call.keywords.iter().map(|(_, p)| p);
            m | positional.chain(keywords).fold(0, |m, p| m | bit(*p))
        })
    }
}

/// What a function calls of a parameter that holds a module or a tuple.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CalledPart<'d> {
    /// [`CalledMember::name`]
    Member(&'d str),
    /// [`CalledItem::item`]
    Item(u8),
}

impl ProjectDecls {
    /// What the function `key` calls of its parameter `param`, itself or by handing it on
    /// ([`FunctionDecl::calls_members`], [`SparseDecls::called_items`]): the sites of a call
    /// that binds the parameter run these, and nothing more.
    pub fn called_parts(&self, key: &FuncKey, param: u8) -> FxHashSet<CalledPart<'_>> {
        let decl = self.function_decl(key);
        let members = decl.and_then(|d| d.calls_members.as_deref());
        let members = (members.unwrap_or_default().iter())
            .filter(|m| m.param == param)
            .map(|m| CalledPart::Member(&m.name));
        let items = (self.function_calls_items(key).iter())
            .filter(|i| i.param == param)
            .map(|i| CalledPart::Item(i.item));
        members.chain(items).collect()
    }
}

/// The parameter a mask of [`Values::params`] names, when it names one.
fn one_param(mask: u64) -> Option<u8> {
    (mask.count_ones() == 1).then(|| u8::try_from(mask.trailing_zeros()).ok())?
}

/// The bits of `mask`, lowest first.
fn bits(mask: u64) -> impl Iterator<Item = u8> {
    (0..64u8).filter(move |k| mask & (1u64 << k) != 0)
}

/// The values of one function, as [`Own::of`] reads them.
struct Values<'a> {
    ir: &'a ModuleIr,
    f: &'a IrFunction,
    shape: FnShape<'a>,
    defs: &'a FxHashMap<VarId, &'a InstKind>,
    cells: &'a crate::infer::ParamCells,
    captured: Option<&'a CapturedParams>,
}

impl Values<'_> {
    /// The parameters (bit `i`; a cell of an enclosing function's parameter at its captured
    /// position) `var` may hold as itself, through copies and one choice: a parameter rebound
    /// before is another value, and `*args` / `**kwargs` hold no one callable.
    fn params(&self, var: VarId) -> u64 {
        (binding::choices(&self.shape, self.f, var)).fold(0, |m, v| m | self.param_bit(v))
    }

    /// The parameter `var` is, as a mask: one of the function's own, or a cell of one.
    fn param_bit(&self, var: VarId) -> u64 {
        match (binding::own_param(self.f, var), self.defs.get(&var)) {
            (Some(i), _) => 1u64 << i,
            (None, Some(InstKind::LoadDeref { name, .. })) => self.captured_bit(name),
            _ => 0,
        }
    }

    /// The value `var` copies, through any number of copies (each value's root is found once per
    /// function).
    fn copied(&self, var: VarId) -> VarId {
        self.shape.copy_root(var)
    }

    /// The parameter and the position from its start of the item `var` is through copies: a
    /// subscript of the parameter itself by an integer constant below 64, as an unpacking's
    /// target reads it.
    fn param_item(&self, var: VarId) -> Option<(u8, u8)> {
        let InstKind::SubscriptLoad {
            obj,
            index,
            is_slice: false,
            ..
        } = self.defs.get(&self.copied(var))?
        else {
            return None;
        };
        let param = binding::own_param(self.f, self.copied(*obj))?;
        let Some(InstKind::Const {
            literal: heki_ir::ConstLiteral::Int(i),
            ..
        }) = self.defs.get(&self.copied(*index))
        else {
            return None;
        };
        Some((param, u8::try_from(*i).ok().filter(|i| *i < 64)?))
    }

    /// The captured position of the enclosing function's parameter the cell `name` holds.
    fn captured_bit(&self, name: &str) -> u64 {
        let cell = self.captured.zip(self.cells.param(self.ir, self.f, name));
        cell.map_or(0, |(captured, (owner, i))| {
            captured.bit(func_qualname(owner), i)
        })
    }

    /// The qualname of the function nested in this one that `var` holds, through copies.
    fn nested(&self, var: VarId) -> Option<&str> {
        match self.defs.get(&self.copied(var))? {
            InstKind::MakeClosure {
                func_id: Some(id), ..
            } => {
                let child = self.ir.function(*id);
                is_summarized_function(child).then(|| func_qualname(child))
            }
            _ => None,
        }
    }
}

/// [`FunctionDecl::calls_params`], [`FunctionDecl::awaits_params`],
/// [`FunctionDecl::calls_members`], and [`SparseDecls::called_items`] of the module's functions
/// that hand parameters on ([`FunctionDecl::handing`]), against pass 1 `project`: a callee whose
/// body runs at the call on its thread ([`FunctionDecl::runs_body_at_call`]) calls the caller's
/// parameter the call binds to one it calls, and its members and items it calls. A caller
/// handing a tuple display to the function so creates a site for every element a helper further
/// down calls, before it takes the parameter as known along those calls. A union fixpoint from
/// the own facts, along the calls through any number of functions and modules; each evaluation
/// of a function is charged its calls and the members and items of its callees it reads, and
/// past the module's budget the facts stay what they are.
pub(super) fn complete(
    input: &ModuleInput<'_>,
    decls: &mut ModuleDecls,
    project: &ProjectDecls,
    kb: &EffectiveEcosystemKb,
) {
    let decided = decided(input, decls, project, kb);
    let mut items: SmallMap<Box<str>, SmallSet<CalledItem>> = (decls.sparse.as_deref())
        .map_or(&[][..], |s| &s.called_items)
        .iter()
        .map(|f| (f.qualname.clone(), f.items.iter().cloned().collect()))
        .collect();
    for (qualname, (_, (_, found))) in &decided {
        if !found.is_empty() {
            (items.entry(qualname.as_str().into()).or_default()).extend(found.iter().cloned());
        }
    }
    decls.set_called_items((items.into_iter()).map(|(qualname, items)| FunctionItems {
        qualname,
        items: items.into_iter().collect(),
    }));
    // A member is kept of a parameter that may hold a module ([`module_params`]); the facts of
    // the other functions of the fixpoint are about what they run, whatever their annotations.
    let mut may_be_module: FxHashMap<&str, u64> = FxHashMap::default();
    for f in input
        .ir
        .functions
        .iter()
        .filter(|f| is_summarized_function(f))
    {
        let captured = decls
            .functions
            .get(&f.qualname)
            .and_then(|d| d.captured_params.as_deref());
        *may_be_module.entry(&f.qualname).or_default() |= module_params(f, decls, captured);
    }
    for (qualname, ((Or(calls), Or(awaits)), (members, _))) in decided {
        let mask = may_be_module.get(qualname.as_str()).copied().unwrap_or(0);
        let members: KeySet<CalledMember> = (members.iter())
            .filter(|m| mask & bit(m.param) != 0)
            .cloned()
            .collect();
        if let Some(decl) = decls.functions.get_mut(&qualname) {
            decl.calls_params = calls;
            decl.awaits_params = awaits;
            decl.calls_members = boxed_members(&members);
        }
    }
}

/// The parameters a function of [`complete`]'s fixpoint calls, those it awaits, and the members
/// and items of parameters it calls.
type Called = ((Or, Or), (KeySet<CalledMember>, KeySet<CalledItem>));

/// What [`complete`] decides of the module's functions, by qualname: nothing past the budget.
fn decided(
    input: &ModuleInput<'_>,
    decls: &ModuleDecls,
    project: &ProjectDecls,
    kb: &EffectiveEcosystemKb,
) -> Vec<(String, Called)> {
    let mut keys: Vec<(FuncKey, &FunctionDecl)> = (decls.functions.iter())
        .filter(|(_, d)| d.handing.is_some())
        .map(|(qualname, d)| {
            let key = FuncKey {
                module: decls.module_name.clone(),
                qualname: qualname.clone(),
            };
            (key, d.as_ref())
        })
        .collect();
    if keys.is_empty() {
        return Vec::new();
    }
    let roots = keys.len();
    let items_of = |key: &FuncKey| {
        if key.module == decls.module_name {
            decls.calls_items(&key.qualname)
        } else {
            project.function_calls_items(key)
        }
    };
    let budget = Budget::of_functions(OWNER, &input.ir.functions);
    let mut index: FxHashMap<FuncKey, usize> = (keys.iter().enumerate())
        .map(|(i, (key, _))| (key.clone(), i))
        .collect();
    // By node: its calls that run a function of the fixpoint, with that node.
    let mut calls: Vec<Vec<(usize, &HandingCall)>> = vec![Vec::new(); roots];
    let expand = |i: usize, out: &mut Vec<usize>| {
        let (caller, decl) = (keys[i].0.clone(), keys[i].1);
        let handing = decl.handing.as_deref().unwrap_or_default();
        // Past the budget the node is not read, and nothing is decided without it.
        if !budget.take(handing.len()) {
            return;
        }
        for h in handing {
            let run = run_callees(decls, project, kb, &caller, h).into_iter();
            for (key, callee) in run.filter(|(key, d)| hands_on(d) || !items_of(key).is_empty()) {
                let j = *index.entry(key.clone()).or_insert_with(|| {
                    keys.push((key, callee));
                    calls.push(Vec::new());
                    keys.len() - 1
                });
                calls[i].push((j, h));
                out.push(j);
            }
        }
    };
    if reach(&budget, 0..roots, expand, |_| Visit::<()>::Expand).is_open() {
        return Vec::new();
    }
    let mut readers: Vec<Vec<usize>> = vec![Vec::new(); keys.len()];
    for (i, node) in calls.iter().enumerate() {
        for &(j, _) in node {
            // A leaf's own facts are already visible to its callers on their first
            // visit. No call can grow them and require those callers to run again.
            if !calls[j].is_empty() {
                readers[j].push(i);
            }
        }
    }
    let owns: Vec<Called> = (keys.iter())
        .map(|(key, d)| {
            let members = d.calls_members.iter().flatten().cloned().collect();
            let items = items_of(key).iter().cloned().collect();
            ((Or(d.calls_params), Or(d.awaits_params)), (members, items))
        })
        .collect();
    // A fact holds one bit per parameter and one member or item per parameter, name or
    // position, and await: a node is read again at most once per bit, member, or item a callee
    // gains.
    let names: KeySet<&str> = (owns.iter())
        .flat_map(|(_, (m, _))| m.iter())
        .map(|m| &*m.name)
        .collect();
    let positions: KeySet<u8> = (owns.iter())
        .flat_map(|(_, (_, items))| items.iter())
        .map(|i| i.item)
        .collect();
    let most_calls = calls.iter().map(Vec::len).max().unwrap_or(0);
    let gains = 128 * (1 + names.len() + positions.len());
    let spec = Sparse {
        nodes: keys.len(),
        readers: &|i, out| out.extend_from_slice(&readers[i]),
        max_visits: u32::try_from(1 + gains.saturating_mul(most_calls)).unwrap_or(u32::MAX),
    };
    let walked = fixpoint(&budget, spec, |i, facts: &Facts<Called>| {
        let fact_of = |j: usize| facts.get(j).unwrap_or(&owns[j]);
        // Each visit inspects every call of the node and the members and items each callee
        // calls, so it is charged them all.
        let read: usize = (calls[i].iter())
            .map(|&(j, _)| 1 + fact_of(j).1.0.len() + fact_of(j).1.1.len())
            .sum();
        budget.take(read).then(|| {
            let ((mut called, mut awaited), (mut members, mut items)) = owns[i].clone();
            let caller = (keys[i].0.qualname.as_str(), keys[i].1);
            for &(j, h) in &calls[i] {
                let ((c, a), (m, its)) = fact_of(j);
                let callee = keys[j].1;
                called.0 |= handed_up(h, caller, callee, c.0);
                awaited.0 |= handed_up(h, caller, callee, a.0);
                for member in m.iter() {
                    if let Some(param) = handed_param(h, caller, callee, member.param) {
                        members.insert(CalledMember {
                            param,
                            ..member.clone()
                        });
                    }
                }
                for item in its.iter() {
                    if let Some(param) = handed_param(h, caller, callee, item.param) {
                        items.insert(CalledItem {
                            param,
                            ..item.clone()
                        });
                    }
                }
            }
            ((called, awaited), (members, items))
        })
    });
    let Answer::Known(facts) = walked else {
        return Vec::new();
    };
    (keys.iter().enumerate().take(roots))
        .filter_map(|(i, (key, _))| Some((key.qualname.clone(), facts.get(i)?.clone())))
        .collect()
}

/// The callee calls or hands on something of what it is handed.
fn hands_on(d: &FunctionDecl) -> bool {
    d.calls_params != 0 || d.awaits_params != 0 || d.handing.is_some() || d.calls_members.is_some()
}

/// The functions `h`, a call in `caller`, runs the body of: a nested function of the caller, a
/// project function by name, or each project implementation of a method called on the caller's
/// receiver that binds it (no class method, no property), each one whose body runs at the call
/// on its thread ([`FunctionDecl::runs_body_at_call`]).
fn run_callees<'d>(
    decls: &'d ModuleDecls,
    project: &'d ProjectDecls,
    kb: &EffectiveEcosystemKb,
    caller: &FuncKey,
    h: &HandingCall,
) -> Vec<(FuncKey, &'d FunctionDecl)> {
    let found: Vec<(FuncKey, &FunctionDecl)> = if h.nested {
        let key = FuncKey {
            module: caller.module.clone(),
            qualname: h.call.callee.to_string(),
        };
        let decl = forwarded::decl_of(decls, project, &key);
        decl.map(|decl| (key, decl)).into_iter().collect()
    } else if h.on_receiver {
        let (class, method) = h.call.callee.rsplit_once('.').unwrap_or_default();
        let keys =
            match project.method_targets(class, method, false, Excluded::NONE, kb, Asker::Tests) {
                Callee::Project(keys, _) => keys,
                // A method of a library base, or past the candidate limit: no project body runs.
                _ => Vec::new(),
            };
        (keys.into_iter())
            .filter_map(|key| {
                let decl = forwarded::decl_of(decls, project, &key)?;
                let binds = decl.is_method && !decl.is_classmethod && !decl.reads_as_property();
                binds.then_some((key, decl))
            })
            .collect()
    } else {
        forwarded::callee(project, &h.call)
            .map(|(key, decl)| {
                let decl = forwarded::decl_of(decls, project, &key).unwrap_or(decl);
                (key, decl)
            })
            .into_iter()
            .collect()
    };
    // Another module's pass 1 declaration leaves `offloaded_by` to its completion: an offloading
    // decorator is read off its decorators here.
    (found.into_iter())
        .filter(|(_, decl)| {
            decl.runs_body_at_call(h.awaited) && decl.offloading(project, kb).is_none()
        })
        .collect()
}

/// The parameters of `caller` (its qualname and declaration) that the call `h` binds to the
/// parameters of `callee` in `mask` ([`handed_param`]).
fn handed_up(
    h: &HandingCall,
    caller: (&str, &FunctionDecl),
    callee: &FunctionDecl,
    mask: u64,
) -> u64 {
    (bits(mask).filter_map(|k| handed_param(h, caller, callee, k))).fold(0, |out, p| out | bit(p))
}

/// The mask of parameter `p`: none past the 64th.
fn bit(p: u8) -> u64 {
    1u64.checked_shl(u32::from(p)).unwrap_or(0)
}

/// The parameter of `caller` (its qualname and declaration) that the call `h` binds to parameter
/// `k` of `callee`: an argument that is a parameter of the caller, or a cell the nested callee
/// reads of a parameter of the caller (or of a function enclosing both, at the caller's captured
/// position).
fn handed_param(
    h: &HandingCall,
    (caller, decl): (&str, &FunctionDecl),
    callee: &FunctionDecl,
    k: u8,
) -> Option<u8> {
    if let Some(p) = h.binds(callee, k) {
        return Some(p);
    }
    let captured = callee.captured_params.as_deref().filter(|_| h.nested)?;
    let (owner, i) = captured
        .params
        .get(usize::from(k.checked_sub(captured.first)?))?;
    if owner == caller {
        return Some(*i);
    }
    let bit = decl.captured_params.as_deref()?.bit(owner, *i);
    (bit != 0).then(|| u8::try_from(bit.trailing_zeros()).ok())?
}
