//! The reads of relations between classes (`order.customer`, the rows of `[[relations]]`) that run
//! a query of their own: the query that gave the object did not load the relation.
//!
//! The local facts of a function ([`LocalReads`]) say where each object comes from whose relation
//! it reads, that it passes to a project function, or that it returns: a parameter, a query, or
//! a project call. Propagation joins them with the final facts of its callees
//! ([`LocalReads::resolve`]) into what it reads of its parameters and what it returns
//! ([`FinalReads`]), and a rule into the loops that read the relations of a query's rows
//! ([`Resolved::loops`]).
//!
//! What one path loads may be loaded after the paths join, so a join keeps the loads of each. An
//! option heki does not know may load any relation, and no read of the object is told.

use crate::attempts::call_args;
use crate::consumption::iterated_args;
use crate::guards::{NeedAtCall, need_at_call};
use crate::infer::Inferred;
use crate::readonly::ContainerFamily;
use crate::resolver::{Callee, TypeCtx};
use crate::types::{Args, Ty};
use crate::{BoundCallee, CallSite, FuncKey, InputGuard};
use heki_ast::Span;
use heki_ir::walk::{
    Answer, Budget, Def, Facts, FnShape, Join, JoinMap, KeySet, Sparse, Use, fixpoint,
};
use heki_ir::{
    BlockId, BuiltinKind, FunctionId, Inst, InstKind, LoopBound, SMALL_MAX, Terminator, VarId,
};
use heki_kb::RelationLoads;
use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// The relations read one after the other from an object are followed this far.
const MAX_PATH: usize = 3;

/// The final facts of a function keep this many reads: more say no more of what to change.
const MAX_READS: usize = 64;

/// An attribute that leads from an object of one class to those of another
/// ([`TypeCtx::relation`]).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Relation {
    /// The class of the object the attribute is read on.
    pub class: String,
    pub attr: String,
    /// The class of what the read gives.
    pub to: String,
    pub many: bool,
    /// The read gives a manager: `all()` gives what was loaded, any other method queries again.
    pub manager: bool,
}

/// Where an object comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Source {
    Param(u8),
    /// The query whose rows, or whose statement, this value of the function is.
    Query(u32),
    /// A call into the project ([`LocalReads::calls`]).
    Call(u32),
    /// The value is no object of a relation but an option of a query, which loads some.
    Options,
}

/// What goes round once per object.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Each {
    /// A loop of the function, by its index in the IR.
    Loop(u32),
    /// A loop in what a call into the project runs ([`LocalReads::calls`]).
    Call(u32),
}

/// An object a function holds, or a collection of them.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Held {
    source: Source,
    /// The class of the rows of a query.
    pub class: Option<String>,
    /// The attributes read on the way from the source, each the name of a relation of a class.
    /// Whether the object has it is told once the class of the source is known.
    pub path: Vec<String>,
    /// The outermost loop each round of which has another object.
    pub each: Option<Each>,
    /// How many of `path` lead to what that loop goes over.
    depth: usize,
}

impl Held {
    fn new(source: Source, class: Option<String>) -> Self {
        Self {
            source,
            class,
            path: Vec::new(),
            each: None,
            depth: 0,
        }
    }

    /// What reading `attr` on the object gives.
    fn read(mut self, attr: &str) -> Option<Self> {
        self.path.push(attr.to_owned());
        (self.source != Source::Options && self.path.len() <= MAX_PATH).then_some(self)
    }
}

/// The attributes of the relations that may be loaded when a read comes to them, [`ANY`] for
/// all of them, and the marks of [`few`].
type Loads = KeySet<String>;
const ANY: &str = "*";

/// The mark among its loads that the code fixes how many objects a collection holds, which
/// `depth` attributes lead to.
fn few(depth: usize) -> String {
    format!("#{depth}")
}

/// The objects a value may be.
type Holds = JoinMap<Held, Loads>;

/// [`Holds`] as the facts keep them.
type Kept = Vec<(Held, Vec<String>)>;

fn one(held: Held, loads: Loads) -> Holds {
    let mut out = Holds::new();
    out.insert(held, loads);
    out
}

/// `holds` with `f` of each object, and `more` loaded.
fn map(holds: &Holds, more: &Loads, f: impl Fn(Held) -> Option<Held>) -> Holds {
    let mut out = Holds::new();
    for (held, loads) in holds.iter() {
        if let Some(held) = f(held.clone()) {
            let mut loads = loads.clone();
            loads.join(more);
            out.insert(held, loads);
        }
    }
    out
}

fn kept(holds: &Holds) -> Kept {
    let loads = |loads: &Loads| loads.iter().cloned().collect();
    (holds.iter().map(|(held, l)| (held.clone(), loads(l)))).collect()
}

/// The tests of the function's parameters without which a read does not run.
type Needs = Vec<InputGuard>;

/// `needs` of a function in the terms of its caller at the call `site`; `None` where the
/// arguments decide one against the read, or nothing runs the generator or the coroutine made.
fn needs_at_call(needs: &Needs, (site, bc): (&CallSite, &BoundCallee)) -> Option<Needs> {
    if site.never_runs {
        return None;
    }
    let own = site.guards.iter().filter(|g| g.subject.attr.is_none());
    let mut out: Needs = own.cloned().collect();
    for need in needs {
        match need_at_call(need, site, bc) {
            NeedAtCall::Fails => return None,
            NeedAtCall::Caller(own) => out.push(own),
            NeedAtCall::Open => {}
        }
    }
    out.sort();
    out.dedup();
    Some(out)
}

/// The read of an attribute that is the name of a relation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Read {
    /// What it gives.
    held: Kept,
    /// The value may be a manager, and the function takes all that it has.
    all: bool,
    needs: Needs,
}

/// A call into the project, a generator expression's of its body included.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Called {
    pub span: Span,
    /// Each function it may run, with the objects its parameters get.
    callees: Vec<(FuncKey, BTreeMap<u8, Kept>)>,
}

impl Called {
    pub fn callees(&self) -> impl Iterator<Item = &FuncKey> {
        self.callees.iter().map(|(key, _)| key)
    }
}

/// The local facts of a function.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalReads {
    /// The function in its module, whose loops the facts name.
    pub function: FunctionId,
    pub calls: Vec<Called>,
    reads: Vec<Read>,
    returns: Kept,
    /// What the function stores, or loads into objects it has, is read without a query. Which
    /// object has it is not followed.
    loaded: BTreeSet<String>,
    /// A migration ([`crate::code_kind::is_migration`]): what it reads in a loop of its own counts
    /// neither for it nor for its callers.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) migration: bool,
}

/// What a function's callers read of it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FinalReads {
    reads: BTreeSet<ParamRead>,
    returns: Kept,
}

/// A [`Read`] of the function, or of a function it calls, on what a parameter holds.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
struct ParamRead {
    param: u8,
    /// The attribute last.
    path: Vec<String>,
    all: bool,
    /// A loop reads the relation on each of many objects, which this many of `path` lead to.
    each: Option<usize>,
    needs: Needs,
    /// The function that reads it.
    by: FuncKey,
}

/// The facts of a file's functions ([`crate::OptInTables::relation_reads`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelationReads {
    #[serde(default, skip_serializing_if = "FxHashMap::is_empty")]
    pub local: FxHashMap<FuncKey, LocalReads>,
    /// The final facts of the functions that have local ones.
    #[serde(default, skip_serializing_if = "FxHashMap::is_empty")]
    pub resolved: FxHashMap<FuncKey, FinalReads>,
}

/// [`LocalReads::resolve`].
#[derive(Debug, Default)]
pub struct Resolved {
    pub facts: FinalReads,
    /// What is read on each row, by the query.
    pub loops: BTreeMap<Source, BTreeSet<RowRead>>,
}

/// A [`Read`] on each row of a query.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct RowRead {
    pub held: Held,
    pub all: bool,
    /// The function that reads it.
    pub by: FuncKey,
}

impl LocalReads {
    /// The facts with what `callee` gives of the functions the calls run, and `site` of each
    /// call and function. A function of the same call cycle has none.
    pub(crate) fn resolve<'k>(
        &self,
        func: &FuncKey,
        callee: impl Fn(&FuncKey) -> Option<&'k FinalReads>,
        site: impl Fn(Span, &FuncKey) -> Option<(&'k CallSite, &'k BoundCallee)>,
    ) -> Resolved {
        // The result of a call may be an argument of another.
        let mut readers: Vec<Vec<usize>> = vec![Vec::new(); self.calls.len()];
        for (i, call) in self.calls.iter().enumerate() {
            for (held, _) in call.callees.iter().flat_map(|(_, p)| p.values().flatten()) {
                if let Source::Call(k) = held.source {
                    readers[k as usize].push(i);
                }
            }
        }
        let readers = |k: usize, out: &mut Vec<usize>| out.extend(&readers[k]);
        let spec = Sparse {
            nodes: self.calls.len(),
            readers: &readers,
            max_visits: 16,
        };
        let budget = Budget::of_graph("relation reads of calls", self.calls.len());
        let results = fixpoint(&budget, spec, |k, results: &Facts<Holds>| {
            let mut out = Holds::new();
            for (key, passed) in &self.calls[k].callees {
                for (held, loads) in callee(key).iter().flat_map(|facts| &facts.returns) {
                    let loads = loads.iter().cloned().collect();
                    match held.source {
                        Source::Param(p) => {
                            let given = passed.get(&p).map(|objects| expand(objects, results));
                            out.join(&placed(given.as_ref(), held, &loads));
                        }
                        _ => {
                            let source = Source::Call(k as u32);
                            let held = held.clone();
                            out.insert(Held { source, ..held }, loads);
                        }
                    };
                }
            }
            Some(out)
        });
        // Past the budget no call gives an object, so nothing is said of what it may be.
        let results = results.open_means(Facts::default());

        let mut out = Resolved::default();
        let mut found = |mut held: Held, loads: &Loads, all: bool, needs: &Needs, by: &FuncKey| {
            let (attr, by) = (held.path.last(), by.clone());
            let has = |name: &String| self.loaded.contains(name) || loads.contains(name);
            if attr.is_some_and(has) || has(&ANY.to_owned()) {
                return;
            }
            // Else a caller's loop over batches of rows would seem to read it of each batch.
            if self.migration && held.each.is_some() {
                return;
            }
            held.each = held.each.filter(|_| !has(&few(held.depth)));
            if let Source::Param(param) = held.source {
                if out.facts.reads.len() < MAX_READS {
                    out.facts.reads.insert(ParamRead {
                        param,
                        path: held.path,
                        all,
                        each: held.each.map(|_| held.depth),
                        needs: needs.clone(),
                        by,
                    });
                }
            } else if held.each.is_some() {
                let rows = out.loops.entry(held.source).or_default();
                rows.insert(RowRead { held, all, by });
            }
        };
        for read in &self.reads {
            for (held, loads) in expand(&read.held, &results).iter() {
                found(held.clone(), loads, read.all, &read.needs, func);
            }
        }
        for (k, call) in self.calls.iter().enumerate() {
            for (key, passed) in &call.callees {
                for read in callee(key).iter().flat_map(|facts| &facts.reads) {
                    let at = site(call.span, key);
                    let needs =
                        at.map_or_else(|| Some(Needs::new()), |at| needs_at_call(&read.needs, at));
                    let (Some(needs), Some(objects)) = (needs, passed.get(&read.param)) else {
                        continue;
                    };
                    let given = expand(objects, &results);
                    for (held, loads) in given.iter() {
                        let depth = held.path.len();
                        let below =
                            (read.path.iter()).try_fold(held.clone(), |held, attr| held.read(attr));
                        if let Some(mut held) = below {
                            if let (None, Some(more)) = (held.each, read.each) {
                                held.each = Some(Each::Call(k as u32));
                                held.depth = depth + more;
                            }
                            found(held, loads, read.all, &needs, &read.by);
                        }
                    }
                }
            }
        }
        let returns = expand(&self.returns, &results);
        if returns.len() <= MAX_READS {
            let loaded = self.loaded.iter().cloned().collect();
            out.facts.returns = kept(&map(&returns, &loaded, Some));
        }
        out
    }
}

/// `held` with the objects that calls return in the place of the calls.
fn expand(held: &Kept, results: &Facts<Holds>) -> Holds {
    let mut out = Holds::new();
    for (held, loads) in held {
        let loads = loads.iter().cloned().collect();
        match held.source {
            Source::Call(k) => {
                out.join(&placed(results.get(k as usize), held, &loads));
            }
            _ => {
                out.insert(held.clone(), loads);
            }
        }
    }
    out
}

/// `held` with its source replaced by each of `objects`.
fn placed(objects: Option<&Holds>, held: &Held, loads: &Loads) -> Holds {
    objects.map_or_else(Holds::new, |objects| {
        map(objects, loads, |object| {
            let depth = object.path.len() + held.depth;
            let mut below =
                (held.path.iter()).try_fold(object, |object, attr| object.read(attr))?;
            (below.each, below.depth) = (held.each, depth);
            Some(below)
        })
    })
}

/// A call into the project: its place, and each function it may run with the parameters it binds.
pub(crate) struct ProjectCall {
    pub at: Position,
    pub span: Span,
    pub callees: Vec<(FuncKey, Vec<(u8, VarId)>)>,
}

type Position = (BlockId, usize);

/// Finds the local facts of a function.
pub(crate) struct Finder<'f, 'c> {
    pub shape: &'c FnShape<'f>,
    pub cx: &'c TypeCtx<'f>,
    pub inferred: &'c Inferred,
    pub callees: &'c FxHashMap<Position, Callee>,
    /// In the order of their places.
    pub calls: Vec<ProjectCall>,
    /// The tests of the function's parameters that hold in a block.
    pub needs: &'c dyn Fn(BlockId) -> Vec<InputGuard>,
}

impl Finder<'_, '_> {
    /// `None` when the function neither reads a relation nor hands an object on.
    pub(crate) fn local_reads(&self) -> Option<LocalReads> {
        let f = self.shape.f;
        let readers = |v: usize, out: &mut Vec<usize>| {
            let dst = |u: &Use| match u {
                Use::Phi(b, i) => Some(f.block(*b).phis[*i as usize].dst),
                Use::Inst(b, i) => f.block(*b).insts[*i as usize].kind.dst(),
                Use::Terminator(_) => None,
            };
            let readers = self.shape.readers(VarId(v as u32)).iter();
            out.extend(readers.filter_map(dst).map(|dst| dst.0 as usize));
        };
        let spec = Sparse {
            nodes: f.var_names.len(),
            readers: &readers,
            max_visits: 32,
        };
        let budget = Budget::of_function("relation reads", f);
        let changed = self.lists_changed();
        let facts = fixpoint(&budget, spec, |v, facts: &Facts<Holds>| {
            let mut holds = self.holds(VarId(v as u32), &|v| facts.get(v.0 as usize))?;
            if changed.contains(&VarId(v as u32)) {
                may_load_any(&mut holds);
            }
            Some(holds).filter(|holds| !holds.is_empty())
        });
        let Answer::Known(facts) = facts else {
            return None;
        };
        self.found(&|v| facts.get(v.0 as usize))
    }

    /// The displays, and what one of several is, that a method is called on, which may add an
    /// option.
    fn lists_changed(&self) -> BTreeSet<VarId> {
        let insts = self.shape.f.blocks.iter().flat_map(|b| &b.insts);
        let roots = insts.filter_map(|inst| match &inst.kind {
            InstKind::MethodCall { recv, .. } => Some(self.shape.copy_root(*recv)),
            _ => None,
        });
        let list = |i: &Inst| matches!(i.kind, InstKind::AllocBuiltin { .. });
        (roots.filter(|v| self.shape.inst(*v).is_none_or(list))).collect()
    }

    /// What the value `v` holds, from what the values it is made of hold.
    fn holds<'h>(&self, v: VarId, of: &dyn Fn(VarId) -> Option<&'h Holds>) -> Option<Holds> {
        let f = self.shape.f;
        match self.shape.def(v) {
            // The iterable that a generator expression takes is no parameter of the IR.
            Def::None | Def::Param => {
                let at = f.params.iter().position(|p| p.var == v);
                let at = at.or((f.var_name(v) == Some(".0")).then_some(0))?;
                let at = u8::try_from(at).ok()?;
                self.takes_objects(v)
                    .then(|| one(Held::new(Source::Param(at), None), Loads::new()))
            }
            Def::Phi(b, i) => {
                let phi = &f.block(b).phis[i as usize];
                let out = joined(phi.incoming.iter().map(|(_, v)| *v), of);
                let mut loads = Loads::new();
                for (_, more) in out.iter() {
                    loads.join(more);
                }
                Some(map(&out, &loads, Some))
            }
            Def::Inst(b, i) => {
                let inst = &f.block(b).insts[i as usize];
                self.made((b, i as usize), inst, of)
            }
        }
    }

    fn made<'h>(
        &self,
        at: Position,
        inst: &Inst,
        of: &dyn Fn(VarId) -> Option<&'h Holds>,
    ) -> Option<Holds> {
        let nothing = Loads::new();
        match &inst.kind {
            InstKind::Copy { src: v, .. }
            | InstKind::Await { value: v, .. }
            | InstKind::EnterWith { mgr: v, .. }
            | InstKind::MakeIter { iterable: v, .. }
            | InstKind::SubscriptLoad { obj: v, .. } => of(*v).cloned(),
            InstKind::IterNext { iter, .. } => {
                let round = Each::Loop(self.shape.innermost_index(at.0)? as u32);
                Some(map(of(*iter)?, &nothing, |mut held| {
                    if held.each.is_none() {
                        (held.each, held.depth) = (Some(round), held.path.len());
                    }
                    Some(held)
                }))
            }
            InstKind::AttrLoad { dst, obj, attr } => match of(*obj) {
                Some(held) if self.may_be_relation(at.0, *obj, attr) => {
                    Some(map(held, &nothing, |held| held.read(attr)))
                }
                _ => (self.rows_of(*obj, attr, *dst)).or_else(|| self.query(at, *dst)),
            },
            // `[order]` is no collection that a query filled.
            InstKind::AllocBuiltin { kind, elems, .. } => {
                let tuple = *kind == BuiltinKind::Tuple;
                let held = joined(elems.iter().copied(), of);
                let keeps = |held: &Held| tuple || held.source == Source::Options;
                Some(map(&held, &nothing, |held| Some(held).filter(keeps)))
            }
            InstKind::BinOp { lhs, rhs, .. } => Some(joined([*lhs, *rhs], of)),
            InstKind::MakeGenExpr { .. } | InstKind::Call { .. } | InstKind::MethodCall { .. } => {
                self.called(at, inst, of)
            }
            _ => None,
        }
    }

    /// What a call returns: a call into the project, what its functions do; a loader, and a query
    /// taking one, as the catalog says; any other call, what it was given.
    fn called<'h>(
        &self,
        at: Position,
        inst: &Inst,
        of: &dyn Fn(VarId) -> Option<&'h Holds>,
    ) -> Option<Holds> {
        if let Ok(k) = self.calls.binary_search_by_key(&at, |c| c.at) {
            let mut callees = self.calls[k].callees.iter();
            let constructs = callees.any(|(key, _)| key.qualname.ends_with(".__init__"));
            return (!constructs)
                .then(|| one(Held::new(Source::Call(k as u32), None), Loads::new()));
        }
        let call = call_args(&inst.kind)?;
        let name = self.name(at, inst)?;
        let options = |v, loads: &mut Loads| take(loads, of(v), |s| s == Source::Options);
        let mut loads = Loads::new();
        for row in self.libraries() {
            let named = |names: &[String]| is_one_of(name, names);
            if named(&row.apart) && !call.recv.is_some_and(|recv| self.is_container(recv)) {
                return None;
            }
            if named(&row.loaders) || named(&row.by_name) {
                self.names(call.args, of, &mut loads);
            }
            if named(&row.loaders) || named(&row.others) {
                // `selectinload(Order.items).joinedload(Item.product)` loads both.
                if let Some(option) = call.recv.filter(|v| of(*v).is_some()) {
                    options(option, &mut loads);
                }
                return Some(one(Held::new(Source::Options, None), loads));
            }
            if named(row.options.as_slice()) {
                call.args.iter().for_each(|v| options(*v, &mut loads));
            }
            let limit = |v: &VarId| self.shape.int_const(self.shape.copy_root(*v));
            let one = |v: &VarId| limit(v).is_some_and(|n| n <= 1);
            if named(&row.limits) && call.args.first().is_some_and(one) {
                loads.insert(few(0));
            }
            let mut keywords = call.kwargs.iter();
            if let Some((_, v)) = keywords.find(|(k, _)| k.is_some() && *k == row.options) {
                options(*v, &mut loads);
            }
        }
        // A method that a class of the project adds to a query may load any relation.
        let unknown = !matches!(self.callees.get(&at), Some(Callee::External(_)));
        if unknown && call.recv.is_some_and(|v| of(v).is_some()) && self.may_be_own(name) {
            loads.insert(ANY.to_owned());
        }
        let model = call.args.first().filter(|_| call.args.len() == 1);
        let manager = (call.recv).filter(|_| !is_one_of(name, &["all"]));
        let held = if let Some(rows) = model.and_then(|v| self.rows_of(*v, name, call.dst)) {
            Some(rows)
        } else if let Some((owner, attr)) = manager.and_then(|recv| self.manager(recv)) {
            // The library sets `owner` on the rows, as on those the attribute gives.
            let held = Held::new(Source::Query(call.dst.0), Some(owner?));
            Some(one(held.read(attr)?, Loads::new()))
        } else {
            // A session runs the statement it is given. An argument of any other method of a query
            // is only a part of it.
            let runs = self.libraries().any(|l| is_one_of(name, &l.runs));
            let whole = !runs && call.recv.is_some_and(|recv| of(recv).is_some());
            let args = call.args.iter().copied().filter(|_| !whole);
            Some(joined(call.recv.into_iter().chain(args), of)).filter(|held| !held.is_empty())
        };
        Some(map(
            &held.or_else(|| self.query(at, call.dst))?,
            &loads,
            |held| (held.source != Source::Options).then_some(held),
        ))
    }

    /// Whether a class of the project that derives from a library's query has the method `name`.
    fn may_be_own(&self, name: &str) -> bool {
        let mut classes = self.libraries().flat_map(|l| &l.classes);
        classes.any(|class| (self.cx.project).method_below(class, name, self.cx.asker()))
    }

    /// The rows of the class object `model`, when `name` is what a library calls its attribute,
    /// or the method taking it, that gives them.
    fn rows_of(&self, model: VarId, name: &str, dst: VarId) -> Option<Holds> {
        let gives = self.libraries().any(|l| is_one_of(name, &l.rows));
        let (Ty::Ref(class) | Ty::Class(class)) = self.inferred.ty(model)?.through_open() else {
            return None;
        };
        let class = self.cx.project.object_named(class, self.cx.asker());
        let rows = (gives && self.cx.project.is_project_class(&class))
            .then(|| Held::new(Source::Query(dst.0), Some(class)))?;
        Some(one(rows, Loads::new()))
    }

    /// What the catalog says of the queries of each library.
    fn libraries(&self) -> impl Iterator<Item = &RelationLoads> {
        self.cx.kb.relations.iter().filter_map(|r| r.loads.as_ref())
    }

    /// The name of what `inst` calls, with the class before it when the callee is known.
    fn name<'i>(&'i self, at: Position, inst: &'i Inst) -> Option<&'i str> {
        match (self.callees.get(&at), &inst.kind) {
            (Some(Callee::External(symbol)), _) => Some(symbol),
            (_, InstKind::MethodCall { method, .. }) => Some(method),
            _ => None,
        }
    }

    /// Notes the relations that `args` name (`Order.items`, `"items__product"`,
    /// `Prefetch("items", queryset)`, with those the query it takes loads).
    fn names<'h>(
        &self,
        args: &[VarId],
        of: &dyn Fn(VarId) -> Option<&'h Holds>,
        loads: &mut Loads,
    ) {
        let root = |v: VarId| self.shape.inst(self.shape.copy_root(v)).map(|i| &i.kind);
        let text = |v: VarId| self.shape.str_const(self.shape.copy_root(v));
        let note = |loads: &mut Loads, name: &str| {
            loads.insert(name.to_owned());
        };
        for &arg in args {
            let named = match root(arg).and_then(call_args) {
                Some(call) => {
                    let passed = call.args.iter().chain(call.kwargs.iter().map(|(_, v)| v));
                    let mut passed = passed.copied();
                    let path = passed.find(|v| text(*v).is_some());
                    for v in passed.filter(|v| path.is_some() && text(*v).is_none()) {
                        take(loads, of(v), |s| matches!(s, Source::Query(_)));
                    }
                    path.or(call.recv)
                }
                None => Some(arg),
            };
            match (named.and_then(root), named.and_then(text)) {
                (Some(InstKind::AttrLoad { attr, .. }), _) => note(loads, attr),
                (_, Some(path)) => {
                    (path.split("__").flat_map(|p| p.split('.'))).for_each(|name| note(loads, name))
                }
                _ => note(loads, ANY),
            }
        }
        if args.is_empty() {
            note(loads, ANY);
        }
    }

    /// Whether `attr` of `obj` in the block `b` is a relation, by the name alone where the class
    /// of `obj` is not known.
    fn may_be_relation(&self, b: BlockId, obj: VarId, attr: &str) -> bool {
        match self.inferred.ty_in(b, obj) {
            Some(ty) => (ty.through_open().members().iter())
                .any(|o| self.cx.relation(&o.class, attr).is_some()),
            None => self.cx.project.names_relation(attr),
        }
    }

    /// The attribute that `v` is the read of, with the class of the object where it is known, when
    /// it may be a relation that gives a manager.
    fn manager(&self, v: VarId) -> Option<(Option<String>, &str)> {
        let read = self.shape.inst(self.shape.copy_root(v))?;
        let InstKind::AttrLoad { obj, attr, .. } = &read.kind else {
            return None;
        };
        let owner = self.inferred.ty(*obj).and_then(|t| t.through_open().obj());
        let manager = match owner {
            Some(o) => self.cx.relation(&o.class, attr).is_some_and(|r| r.manager),
            None => self.cx.project.names_relation(attr),
        };
        manager.then(|| (owner.map(|o| o.class.clone()), attr.as_str()))
    }

    fn is_container(&self, v: VarId) -> bool {
        let ty = self.inferred.ty(v).and_then(|t| t.through_open().obj());
        ty.is_some_and(|o| ContainerFamily::of(&o.class).is_some())
    }

    /// Whether the parameter `v` may lead to an object of a relation: a session does not.
    fn takes_objects(&self, v: VarId) -> bool {
        let ty = self.inferred.ty(v).map(|t| t.through_open());
        ty.and_then(|t| t.obj()).is_none_or(|o| {
            self.cx.project.is_project_class(&o.class)
                || held_by(&o.args).is_some()
                || self.is_container(v)
        })
    }

    /// A new query, when the library that declares relations gives the value at `at` and it is,
    /// or holds, an object of a project class.
    fn query(&self, at: Position, dst: VarId) -> Option<Holds> {
        let ty = self.inferred.ty(dst)?.through_open();
        let obj = ty.members().first()?;
        let of_library = |name: &str| {
            let package = name.split('.').next();
            let mut symbols = self.cx.kb.relations.iter().flat_map(|row| &row.symbols);
            symbols.any(|s| s.split('.').next() == package)
        };
        let of_project = |class: &String| self.cx.project.is_project_class(class);
        let class = match (self.callees.get(&at), held_by(&obj.args)) {
            (Some(Callee::External(symbol)), _) if of_library(symbol) && of_project(&obj.class) => {
                obj.class.clone()
            }
            (_, Some(item)) if of_library(&obj.class) => item.through_open().obj()?.class.clone(),
            _ => return None,
        };
        of_project(&class).then(|| one(Held::new(Source::Query(dst.0), Some(class)), Loads::new()))
    }

    /// The facts, once `of` says what each value holds.
    fn found<'h>(&self, of: &dyn Fn(VarId) -> Option<&'h Holds>) -> Option<LocalReads> {
        let f = self.shape.f;
        let mut loaded = Loads::new();
        let mut loads: Vec<(Position, VarId, &str)> = Vec::new();
        let mut returned: Vec<VarId> = Vec::new();
        let mut managers: BTreeSet<VarId> = BTreeSet::new();
        for b in &f.blocks {
            for (i, inst) in b.insts.iter().enumerate() {
                managers.extend(self.takes_all((b.id, i), inst));
                match &inst.kind {
                    InstKind::AttrStore { attr, .. } => {
                        loaded.insert(attr.clone());
                    }
                    InstKind::AttrLoad { dst, attr, .. } => loads.push(((b.id, i), *dst, attr)),
                    InstKind::Call { .. } | InstKind::MethodCall { .. } => {
                        self.loads_into((b.id, i), inst, of, &mut loaded);
                    }
                    InstKind::Yield { value: Some(v), .. }
                    | InstKind::YieldFrom { value: v, .. } => returned.push(*v),
                    _ => {}
                }
            }
            if let Terminator::Return(Some(v)) = b.terminator {
                returned.push(v);
            }
        }
        let reads = loads.into_iter().filter_map(|(at, dst, attr)| {
            // What the function reads is a relation when the value was reached through one.
            let held = of(dst)?;
            let read = held
                .iter()
                .any(|(held, _)| held.path.last().is_some_and(|l| l == attr));
            read.then(|| Read {
                held: self.here(held, at),
                all: managers.contains(&dst),
                needs: (self.needs)(at.0),
            })
        });
        let reads: Vec<Read> = reads.collect();
        let passed = |call: &ProjectCall, binds: &[(u8, VarId)]| {
            let objects = |(p, v): &(u8, VarId)| {
                let mut held = self.here(of(*v)?, call.at);
                if self.is_small(*v) {
                    (held.iter_mut()).for_each(|(h, loads)| loads.push(few(h.path.len())));
                }
                Some((*p, held))
            };
            binds.iter().filter_map(objects).collect()
        };
        let calls: Vec<Called> = (self.calls.iter())
            .map(|call| Called {
                span: call.span,
                callees: (call.callees.iter())
                    .map(|(key, binds)| (key.clone(), passed(call, binds)))
                    .collect(),
            })
            .collect();
        let returns = map(&joined(returned, of), &Loads::new(), |mut held| {
            (held.each, held.depth) = (None, 0);
            if let Source::Query(_) = held.source {
                held.source = Source::Query(0);
            }
            (held.source != Source::Options).then_some(held)
        });
        let hands_on = |c: &Called| c.callees.iter().any(|(_, objects)| !objects.is_empty());
        let any = !reads.is_empty() || !returns.is_empty() || calls.iter().any(hands_on);
        any.then(|| LocalReads {
            function: f.id,
            calls,
            reads,
            returns: kept(&returns),
            loaded: loaded.iter().cloned().collect(),
            migration: false,
        })
    }

    /// Whether the code fixes a small number of items for `v`: a tuple display, or a slice that
    /// ends at a constant.
    fn is_small(&self, v: VarId) -> bool {
        let made = |v| self.shape.inst(self.shape.copy_root(v)).map(|i| &i.kind);
        let n = match made(v) {
            Some(InstKind::AllocBuiltin { elems, .. }) => Some(elems.len() as i64),
            Some(InstKind::SubscriptLoad { index, .. }) => (made(*index).map(InstKind::operands))
                .and_then(|bounds| self.shape.int_const(self.shape.copy_root(*bounds.get(1)?))),
            _ => None,
        };
        n.is_some_and(|n| (0..=i64::from(SMALL_MAX)).contains(&n))
    }

    /// Notes the relations that a call loads into the objects it is given first.
    fn loads_into<'h>(
        &self,
        at: Position,
        inst: &Inst,
        of: &dyn Fn(VarId) -> Option<&'h Holds>,
        loaded: &mut Loads,
    ) {
        let name = self.name(at, inst);
        let loads = name.is_some_and(|name| self.libraries().any(|l| is_one_of(name, &l.into)));
        let named = call_args(&inst.kind).filter(|c| loads && c.args.len() + c.kwargs.len() > 1);
        if let Some(call) = named {
            let keywords = call.kwargs.iter().map(|(_, v)| v);
            let given = call.args.iter().skip(1).chain(keywords);
            // `session.refresh(order, ["items"])` lists the names.
            let names = given.flat_map(|v| match self.shape.inst(*v).map(|i| &i.kind) {
                Some(InstKind::AllocBuiltin { elems, .. }) => elems.as_slice(),
                _ => std::slice::from_ref(v),
            });
            self.names(&names.copied().collect::<Vec<_>>(), of, loaded);
        }
    }

    /// The manager, when the function takes the rows of its `all()` at `at`, which may have been
    /// loaded: `all()` alone runs no query, and a method of its result makes another one.
    fn takes_all(&self, at: Position, inst: &Inst) -> Option<VarId> {
        let taken = match &inst.kind {
            InstKind::MakeIter { iterable: v, .. }
            | InstKind::SubscriptLoad {
                obj: v,
                is_slice: false,
                ..
            }
            | InstKind::YieldFrom { value: v, .. } => *v,
            kind if let Some((iterable, _)) = kind.comprehension_operands() => iterable,
            InstKind::Call { args, .. } => match self.callees.get(&at) {
                Some(Callee::External(name)) if name == "builtins.len" => *args.first()?,
                Some(Callee::External(name)) => *iterated_args(name, args).first()?,
                _ => return None,
            },
            _ => return None,
        };
        let made = |v: VarId| self.shape.inst(self.shape.copy_root(v)).map(|i| &i.kind);
        // A slice of a query is a query too, which runs where its rows are taken.
        let whole = match made(taken)? {
            InstKind::SubscriptLoad {
                obj,
                is_slice: true,
                ..
            } => made(*obj)?,
            whole => whole,
        };
        match whole {
            InstKind::MethodCall { recv, method, .. } if method == "all" => {
                Some(self.shape.copy_root(*recv))
            }
            _ => None,
        }
    }

    /// `holds` at a place: an object is one of many only in a loop that goes on to the next one
    /// from there, where the code does not fix how many there are.
    fn here(&self, holds: &Holds, (b, i): Position) -> Kept {
        let goes_on = |index: u32| {
            let lp = &self.shape.f.loops[index as usize];
            lp.bound == LoopBound::Unbounded && self.shape.repeats_after(lp, b, i).open_means(false)
        };
        kept(&map(holds, &Loads::new(), |mut held| {
            (held.each).take_if(|each| matches!(each, Each::Loop(index) if !goes_on(*index)));
            Some(held)
        }))
    }
}

/// What an object with the type arguments `args` holds: the items of a collection, the rows of a
/// statement or a result of the library.
fn held_by(args: &Args) -> Option<Ty> {
    match args {
        Args::TypeArgs(args) => args.first()?.clone().ty(),
        args => args.item().ty(),
    }
}

/// Notes what the objects of `held` whose source `is` says of loaded, all where it has none.
fn take(loads: &mut Loads, held: Option<&Holds>, is: impl Fn(Source) -> bool) {
    let held = held.into_iter().flat_map(Holds::iter);
    let mut given = held.filter(|(held, _)| is(held.source)).peekable();
    if given.peek().is_none() {
        loads.insert(ANY.to_owned());
    }
    given.for_each(|(_, more)| {
        loads.join(more);
    });
}

/// Whether the dotted `name` ends with one of `names`.
fn is_one_of(name: &str, names: &[impl AsRef<str>]) -> bool {
    names.iter().any(|end| {
        let before = name.strip_suffix(end.as_ref());
        before.is_some_and(|before| before.is_empty() || before.ends_with('.'))
    })
}

/// The option that `holds` has, if any, may load any relation.
fn may_load_any(holds: &mut Holds) {
    let option = Held::new(Source::Options, None);
    if holds.get(&option).is_some() {
        holds.insert(option, std::iter::once(ANY.to_owned()).collect());
    }
}

/// What the values `args` hold together. One that is no option heki knows may be another option.
fn joined<'h>(
    args: impl IntoIterator<Item = VarId>,
    of: &dyn Fn(VarId) -> Option<&'h Holds>,
) -> Holds {
    let (mut out, mut known) = (Holds::new(), true);
    for holds in args.into_iter().map(of) {
        let options = holds.and_then(|h| h.get(&Held::new(Source::Options, None)));
        known &= options.is_some();
        if let Some(holds) = holds {
            out.join(holds);
        }
    }
    if !known {
        may_load_any(&mut out);
    }
    out
}
