//! Functions returning what a call returns of their parameter (`return same(x)`). Pass 1 records
//! the calls each such function returns the result of ([`ForwardedReturn`]); completing a module
//! decides [`FunctionDecl::returns_param`] of its such functions against what the callees
//! return in pass 1, through any number of calls ([`complete`]).

use super::binding::{Arguments, Bound};
use super::{FunctionDecl, ModuleDecls, ProjectDecls, Symbol};
use crate::types::Ty;
use crate::{FuncKey, ModuleInput};
use heki_ir::walk::{Budget, Facts, Join, Sparse, Visit, fixpoint, reach};
use heki_ir::{FunctionId, InstKind, IrFunction, ModuleIr, VarId};
use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};

/// The owner of the budget of a module's [`complete`].
const OWNER: &str = "heki_effect::resolver::forwarded";

/// What every `return` of every definition of a function hands back when some return gives the
/// result of a call ([`ForwardingCall`]) and each other one gives a parameter, or an attribute of
/// one, as [`FunctionDecl::returns_param`] says it: the function returns that parameter when each
/// call returns its argument that the parameter binds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForwardedReturn {
    /// What the returns giving no call's result give (`None`: every return gives one).
    pub direct: Option<(u8, Option<String>)>,
    /// The calls whose result a return gives, each once.
    pub calls: Box<[ForwardingCall]>,
    /// The function stores or deletes an attribute, or may run code between a call and the
    /// return giving its result: what the call returned of an attribute of its argument
    /// (`items = items_of(node); node.items = []; return items`, `items = items_of(node);
    /// reset(node); return items`) may no longer be the attribute.
    pub rebinds_attrs: bool,
}

/// A call whose result a function returns ([`ForwardedReturn`]): a module global called by name
/// (`same(x)`), an attribute of an import (`ops.same(x)`), or a nested function
/// ([`Self::through_closure`]), with the parameters of the function its arguments are.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ForwardingCall {
    /// The name called, as a global of the function's module (`app.use.same`,
    /// `app.use.ops.same`, `app.use.run.<locals>.same`), which [`ProjectDecls::named_ty`] reads
    /// through the module's imports.
    pub callee: Box<str>,
    /// The parameter each positional argument before any `*` unpacking is (`None`: another
    /// value).
    pub positional: Box<[Option<u8>]>,
    /// The keyword arguments that are parameters, and which: none in a call unpacking positional
    /// arguments, as a call binds the argument it hands back in the summaries.
    pub keywords: Box<[(Box<str>, u8)]>,
}

impl ForwardingCall {
    /// The call `kind` of a function of the module `decls` (whose instructions `defs` defines
    /// its values), each argument the parameter `param` says it is: `None` for any other
    /// instruction, a call of a builtin or a class of the module (it makes another object), and
    /// a call passing no parameter.
    pub(super) fn of(
        kind: &InstKind,
        defs: &FxHashMap<VarId, &InstKind>,
        decls: &ModuleDecls,
        param: &mut dyn FnMut(VarId) -> Option<u8>,
    ) -> Option<Self> {
        let module = &decls.module_name;
        let (callee, args, kwargs, star_from) = match kind {
            InstKind::Call {
                callee_var: Some(c),
                args,
                kwargs,
                star_from,
                ..
            } => {
                let name = called_global(*c, defs, decls)?;
                (format!("{module}.{name}"), args, kwargs, *star_from)
            }
            InstKind::MethodCall {
                recv,
                method,
                args,
                kwargs,
                star_from,
                ..
            } => {
                let name = global(*recv, defs).filter(|n| decls.fixed_import(n).is_some())?;
                (
                    format!("{module}.{name}.{method}"),
                    args,
                    kwargs,
                    *star_from,
                )
            }
            _ => return None,
        };
        Self::binding(callee, Vec::new(), args, kwargs, star_from, param)
    }

    /// The call `kind` of a function an undecorated `def` or a `lambda` of the module makes, when
    /// no other function of the module has its qualname ([`Cells::defined_once`]): `settle(value)`
    /// calling the `def settle` of the function around a nested `finish`, named by its qualname
    /// as a global of the module. Or the call of a `functools.partial` object holding a module
    /// global and no `*` unpacking (`finish = partial(settle, lock)`, then `finish(value)`), as
    /// the call of the global it makes (`settle(lock, value)`). Each argument is the parameter
    /// `param` says it is ([`Self::of`]); a keyword the object holds passes none of the
    /// function's parameters. The function or object is made in the function `f`, or held by a
    /// closure cell the function around `f` binds once ([`Cells::binding`]). An argument that
    /// function holds in it is none of `f`'s parameters.
    pub(super) fn through_closure<'i>(
        kind: &InstKind,
        f: &'i IrFunction,
        cells: &mut Cells<'i>,
        defs: &FxHashMap<VarId, &'i InstKind>,
        decls: &ModuleDecls,
        param: &mut dyn FnMut(VarId) -> Option<u8>,
    ) -> Option<Self> {
        let InstKind::Call {
            callee_var: Some(c),
            args,
            kwargs,
            star_from,
            ..
        } = kind
        else {
            return None;
        };
        let ir = cells.ir;
        let (object, defs, own) = match defs.get(c) {
            Some(InstKind::LoadDeref { name, .. }) => {
                let (object, outer) = cells.binding(f, name)?;
                (object, outer, false)
            }
            _ => (*c, defs, true),
        };
        let mut object = object;
        while let Some(InstKind::Copy { src, .. }) = defs.get(&object) {
            object = *src;
        }
        if let Some(InstKind::MakeClosure {
            func_id: Some(id), ..
        }) = defs.get(&object)
        {
            // Calling a class statement's object makes another object. A decorator of a nested
            // `def` is a name of the function around it, which
            // `decorators::keeps_returned_value` does not read.
            let made = Some(ir.function(*id))
                .filter(|g| !g.is_class_body && g.decorators.is_empty())
                .filter(|g| cells.defined_once(g))?;
            let callee = format!("{}.{}", decls.module_name, made.qualname);
            return Self::binding(callee, Vec::new(), args, kwargs, *star_from, param);
        }
        let functools = |var: &VarId, fqn: &str| {
            global(*var, defs)
                .and_then(|n| decls.fixed_import(n))
                .map(String::as_str)
                == Some(fqn)
        };
        let held = match defs.get(&object)? {
            InstKind::Call {
                callee_var: Some(p),
                args,
                star_from: None,
                ..
            } if functools(p, "functools.partial") => args,
            InstKind::MethodCall {
                recv,
                method,
                args,
                star_from: None,
                ..
            } if method == "partial" && functools(recv, "functools") => args,
            _ => return None,
        };
        let (callable, held) = held.split_first()?;
        let name = called_global(*callable, defs, decls)?;
        let held = (held.iter())
            .map(|a| if own { param(*a) } else { None })
            .collect();
        let callee = format!("{}.{name}", decls.module_name);
        Self::binding(callee, held, args, kwargs, *star_from, param)
    }

    /// The call of `callee` passing the arguments `held` says first, then `args` and `kwargs`,
    /// as [`Self::of`] records it: `None` when it passes no parameter.
    fn binding(
        callee: String,
        held: Vec<Option<u8>>,
        args: &[VarId],
        kwargs: &[(Option<String>, VarId)],
        star_from: Option<u8>,
        param: &mut dyn FnMut(VarId) -> Option<u8>,
    ) -> Option<Self> {
        let before_star = star_from.map_or(args.len(), |s| args.len().min(usize::from(s)));
        let mut positional = held;
        positional.extend(args[..before_star].iter().map(|a| param(*a)));
        let keywords: Box<[(Box<str>, u8)]> = if star_from.is_some() {
            Box::default()
        } else {
            (kwargs.iter())
                .filter_map(|(name, v)| Some((Box::from(name.as_deref()?), param(*v)?)))
                .collect()
        };
        (positional.iter().any(Option::is_some) || !keywords.is_empty()).then(|| Self {
            callee: callee.into(),
            positional: positional.into(),
            keywords,
        })
    }

    /// The parameter of the calling function the call binds to the parameter `k` of `callee`.
    fn binds(&self, callee: &FunctionDecl, k: u8) -> Option<u8> {
        self.binds_past(callee, k, 0)
    }

    /// [`Self::binds`] of a call whose first `skipped` positions bind no parameter of `callee`
    /// (the receiver of a static method called on an instance), as [`Arguments::bound`] binds
    /// them.
    pub(super) fn binds_past(&self, callee: &FunctionDecl, k: u8, skipped: usize) -> Option<u8> {
        let positional = self.positional.get(skipped..).unwrap_or_default();
        let call = Arguments {
            positional: positional.len(),
            first: 0,
            keywords: &self.keywords,
            unpacked: false,
        };
        match call.bound(callee, k) {
            Bound::Position(p) => positional[p],
            Bound::Keyword(i) => Some(self.keywords[i].1),
            Bound::Twice | Bound::Unpacked | Bound::Unbound => None,
        }
    }
}

/// The module global `var` loads (`defs` defines the function's values).
fn global<'d>(var: VarId, defs: &FxHashMap<VarId, &'d InstKind>) -> Option<&'d str> {
    match defs.get(&var) {
        Some(InstKind::LoadGlobal { name, .. }) => Some(name.as_str()),
        _ => None,
    }
}

/// The module global a call of `var` calls, when it may return what a call of it returns: an
/// import the module never binds again, or a definition of the module, but no class (calling
/// one makes another object).
fn called_global<'d>(
    var: VarId,
    defs: &FxHashMap<VarId, &'d InstKind>,
    decls: &ModuleDecls,
) -> Option<&'d str> {
    // An import the module binds again may hold another object when the call runs.
    let imported = |name: &&str| decls.fixed_import(name).is_some();
    let own = |name: &&str| !decls.imports.contains_key(*name) && decls.binds(name);
    global(var, defs).filter(|n| (imported(n) || own(n)) && !decls.classes.contains_key(*n))
}

/// What the functions of a module bind to the closure cells their nested scopes read, found once
/// per enclosing function for every closure of the module ([`ForwardingCall::through_closure`]).
pub(super) struct Cells<'i> {
    ir: &'i ModuleIr,
    /// The cells a scope nested in the function binding them binds again (`nonlocal`, or an
    /// assignment expression in a comprehension), by that function and name: such a cell may
    /// hold what the nested scope stored.
    rebound: Option<FxHashSet<(FunctionId, &'i str)>>,
    /// Per enclosing function, the variables binding each of its cells
    /// ([`crate::infer::cell_bindings`]) and the instruction defining each of its values.
    outer: FxHashMap<FunctionId, OuterCells<'i>>,
    /// The qualnames more than one function of the module has ([`Self::defined_once`]).
    shared: Option<FxHashSet<&'i str>>,
}

/// [`Cells::outer`] of one function.
type OuterCells<'i> = (
    FxHashMap<&'i str, Vec<VarId>>,
    FxHashMap<VarId, &'i InstKind>,
);

impl<'i> Cells<'i> {
    pub(super) fn new(ir: &'i ModuleIr) -> Self {
        Self {
            ir,
            rebound: None,
            outer: FxHashMap::default(),
            shared: None,
        }
    }

    /// Whether `g` is the one function of the module with its qualname. Functions sharing one
    /// (the lambdas of a function, a `def` on both branches of an `if`) share a declaration,
    /// which joins their facts and holds one definition's parameter names.
    fn defined_once(&mut self, g: &IrFunction) -> bool {
        let ir = self.ir;
        let shared = self.shared.get_or_insert_with(|| {
            let mut seen = FxHashSet::default();
            (ir.functions.iter())
                .map(|f| f.qualname.as_str())
                .filter(|q| !seen.insert(*q))
                .collect()
        });
        !shared.contains(g.qualname.as_str())
    }

    /// The one variable the nearest function around `f` capturing the cell `name` binds it to,
    /// with the instructions defining that function's values. `None` when it binds the cell more
    /// than once, or another scope may rebind it.
    pub(super) fn binding(
        &mut self,
        f: &'i IrFunction,
        name: &str,
    ) -> Option<(VarId, &FxHashMap<VarId, &'i InstKind>)> {
        let ir = self.ir;
        let binder = |g: &'i IrFunction, name: &str| {
            (ir.enclosing_functions(g)).find(|o| o.captured_vars.iter().any(|n| n == name))
        };
        let rebound = self.rebound.get_or_insert_with(|| {
            let stores = ir.functions.iter().flat_map(|g| {
                (g.blocks.iter().flat_map(|b| &b.insts)).filter_map(move |i| match &i.kind {
                    InstKind::StoreDeref { name, .. } => Some((g, name.as_str())),
                    _ => None,
                })
            });
            (stores.filter_map(|(g, name)| Some((binder(g, name)?.id, name)))).collect()
        });
        let outer = binder(f, name)?;
        if rebound.contains(&(outer.id, name)) {
            return None;
        }
        let (bindings, defs) = self.outer.entry(outer.id).or_insert_with(|| {
            let defs = (outer.blocks.iter().flat_map(|b| &b.insts))
                .filter_map(|i| Some((i.kind.dst()?, &i.kind)))
                .collect();
            (crate::infer::cell_bindings(outer), defs)
        });
        let [object] = bindings.get(name)?[..] else {
            return None;
        };
        Some((object, defs))
    }
}

/// What a function of the fixpoint of [`complete`] returns: the same parameter (or attribute of
/// it) on every path, or anything else, once a path shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Returned {
    Param(u8, Option<String>),
    Other,
}

impl Join for Returned {
    fn join(&mut self, other: &Self) -> bool {
        let joined = (self == other).then(|| other.clone());
        std::mem::replace(self, joined.unwrap_or(Self::Other)) != *self
    }
}

/// What one call of a function of the fixpoint returns of the caller's parameters.
enum CallReturns {
    /// A callee returning its parameter (or an attribute of it), which the call binds to this
    /// parameter of the caller.
    Param(u8, Option<String>),
    /// A callee returning what calls of its own return (a node of the fixpoint), with the
    /// caller's parameter the call binds to each of its positional parameters.
    Node(usize, Box<[Option<u8>]>),
    /// Anything else: a class, a method, a function of no such fact, or a parameter the call
    /// binds to no parameter of the caller.
    Other,
}

/// A function of the fixpoint: its [`ForwardedReturn`], each call resolved.
struct Node {
    direct: Option<(u8, Option<String>)>,
    rebinds_attrs: bool,
    calls: Vec<CallReturns>,
}

/// [`FunctionDecl::returns_param`] of the module's functions returning what calls return
/// ([`FunctionDecl::forwards`]), against pass 1 `project`: parameter `i` (or an attribute of it)
/// when each call calls a project function returning its parameter `k`, itself or through calls
/// of its own, and binds `k` to `i`. The functions along the calls read each other's facts: a
/// fixpoint from no fact, so a cycle of calls (`a(x)` returning `b(x)`, which returns `a(x)`)
/// decides nothing, and past the visit limit or the module's budget (each visit of a function is
/// charged its calls) nothing is decided.
pub(super) fn complete(input: &ModuleInput<'_>, decls: &mut ModuleDecls, project: &ProjectDecls) {
    for (qualname, returned) in decided(input, decls, project) {
        if let Some(decl) = decls.functions.get_mut(&qualname) {
            decl.returns_param = Some(returned);
        }
    }
}

/// What [`complete`] decides of the module's functions, by qualname.
fn decided(
    input: &ModuleInput<'_>,
    decls: &ModuleDecls,
    project: &ProjectDecls,
) -> Vec<(String, (u8, Option<String>))> {
    let roots: Vec<(&String, &ForwardedReturn)> = (decls.functions.iter())
        .filter_map(|(qualname, d)| Some((qualname, d.forwards.as_deref()?)))
        .collect();
    if roots.is_empty() {
        return Vec::new();
    }
    let budget = Budget::of_functions(OWNER, &input.ir.functions);
    let keys = roots.iter().map(|(qualname, forwards)| {
        let key = FuncKey {
            module: decls.module_name.clone(),
            qualname: (*qualname).clone(),
        };
        (key, *forwards)
    });
    let facts = decide(&budget, decls, project, keys.collect());
    let returned = |i: usize| match facts.as_ref()?.get(i)? {
        Returned::Param(param, attr) => Some((*param, attr.clone())),
        Returned::Other => None,
    };
    (roots.iter().enumerate())
        .filter_map(|(i, (qualname, _))| Some(((*qualname).clone(), returned(i)?)))
        .collect()
}

/// The facts of the functions `roots` (the first nodes) and those they reach along their calls:
/// `None` past the budget or the visit limit.
fn decide<'d>(
    budget: &Budget,
    decls: &'d ModuleDecls,
    project: &'d ProjectDecls,
    roots: Vec<(FuncKey, &'d ForwardedReturn)>,
) -> Option<Facts<Returned>> {
    let starts = 0..roots.len();
    let mut nodes: Vec<Option<Node>> = (0..roots.len()).map(|_| None).collect();
    let mut index: FxHashMap<FuncKey, usize> = FxHashMap::default();
    let mut keys: Vec<&ForwardedReturn> = Vec::with_capacity(roots.len());
    for (key, forwards) in roots {
        index.insert(key, keys.len());
        keys.push(forwards);
    }
    let expand = |i: usize, out: &mut Vec<usize>| {
        let forwards = keys[i];
        // Past the budget the node is not read, and nothing is decided without it.
        if !budget.take(forwards.calls.len()) {
            return;
        }
        let calls = (forwards.calls.iter())
            .map(|call| {
                let Some((key, callee)) = callee(project, call) else {
                    return CallReturns::Other;
                };
                let callee = decl_of(decls, project, &key).unwrap_or(callee);
                if let Some(callee_forwards) = callee.forwards.as_deref() {
                    let bound = (0..callee.positional_params)
                        .map(|k| call.binds(callee, k))
                        .collect();
                    let next = *index.entry(key).or_insert_with(|| {
                        keys.push(callee_forwards);
                        nodes.push(None);
                        keys.len() - 1
                    });
                    out.push(next);
                    return CallReturns::Node(next, bound);
                }
                let returned = callee.returns_param.as_ref();
                match returned.and_then(|(k, attr)| Some((call.binds(callee, *k)?, attr))) {
                    Some((param, attr)) => CallReturns::Param(param, attr.clone()),
                    None => CallReturns::Other,
                }
            })
            .collect();
        nodes[i] = Some(Node {
            direct: forwards.direct.clone(),
            rebinds_attrs: forwards.rebinds_attrs,
            calls,
        });
    };
    let walked = reach(budget, starts, expand, |_| Visit::<()>::Expand);
    // Past the budget, the fixpoint answers open too.
    let nodes: Vec<Node> =
        (nodes.into_iter().collect::<Option<_>>()).filter(|_| !walked.is_open())?;
    let mut readers: Vec<Vec<usize>> = vec![Vec::new(); nodes.len()];
    for (i, node) in nodes.iter().enumerate() {
        for call in &node.calls {
            if let CallReturns::Node(j, _) = call {
                readers[*j].push(i);
            }
        }
    }
    // A node is visited again only when the fact of a node it calls grows, at most twice each.
    let most_calls = (nodes.iter())
        .map(|n| {
            (n.calls.iter())
                .filter(|c| matches!(c, CallReturns::Node(..)))
                .count()
        })
        .max()
        .unwrap_or(0);
    let spec = Sparse {
        nodes: nodes.len(),
        readers: &|i, out| out.extend_from_slice(&readers[i]),
        max_visits: u32::try_from(1 + 2 * most_calls).unwrap_or(u32::MAX),
    };
    // Each visit inspects every call of the node, so a node with many calls that is visited
    // again for each callee resolving pays for them all: the calls are charged on each visit.
    let walked = fixpoint(budget, spec, |i, facts| {
        budget
            .take(nodes[i].calls.len())
            .then(|| returned(&nodes[i], facts))
            .flatten()
    });
    walked
        .map(Some)
        .open_means(None)
        .filter(|_| !budget.spent())
}

/// The declaration of `key`: the module's own functions are those of its file, since pass 1
/// `project` may hold those of another file of the same module name (a `.py` implementation next
/// to its `.pyi` stub).
pub(super) fn decl_of<'d>(
    decls: &'d ModuleDecls,
    project: &'d ProjectDecls,
    key: &FuncKey,
) -> Option<&'d FunctionDecl> {
    if key.module == decls.module_name {
        decls.functions.get(&key.qualname).map(Box::as_ref)
    } else {
        project.function_decl(key)
    }
}

/// What `node` returns, as far as the facts of the nodes it calls tell (`None`: a node it calls
/// has none yet).
fn returned(node: &Node, facts: &Facts<Returned>) -> Option<Returned> {
    let mut returned = node.direct.clone();
    let mut waiting = false;
    for call in &node.calls {
        let this = match call {
            CallReturns::Param(param, attr) => (*param, attr.clone()),
            CallReturns::Other => return Some(Returned::Other),
            CallReturns::Node(j, bound) => match facts.get(*j) {
                None => {
                    waiting = true;
                    continue;
                }
                Some(Returned::Other) => return Some(Returned::Other),
                Some(Returned::Param(k, attr)) => match bound.get(usize::from(*k)) {
                    Some(Some(param)) => (*param, attr.clone()),
                    _ => return Some(Returned::Other),
                },
            },
        };
        if this.1.is_some() && node.rebinds_attrs {
            return Some(Returned::Other);
        }
        if *returned.get_or_insert_with(|| this.clone()) != this {
            return Some(Returned::Other);
        }
    }
    if waiting {
        return None;
    }
    returned.map(|(param, attr)| Returned::Param(param, attr))
}

/// The project function `call` calls, as `project` names it, and its key: not a method, whose
/// receiver or class a call by this name would not bind as a parameter, nor a function the
/// project may bind again, whose call may run another object ([`ProjectDecls::call_rebound`]).
pub(super) fn callee<'p>(
    project: &'p ProjectDecls,
    call: &ForwardingCall,
) -> Option<(FuncKey, &'p FunctionDecl)> {
    let Ty::Ref(fqn) = project.named_ty(&call.callee, super::Asker::Production) else {
        return None;
    };
    // Built once for every reader of the declarations: asks as production code.
    if project.call_rebound(&fqn, super::Asker::Production) {
        return None;
    }
    match project.symbol(&fqn) {
        Symbol::Function(key, decl) if !decl.is_method => Some((key, decl)),
        _ => None,
    }
}
