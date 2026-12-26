//! What the code that runs while a module loads may read of what its imports bind
//! ([`super::ImportSite::read_while_loading`]).

use super::{ANY_NAME, ImportForm, ImportSite, Named, ReadTime, Statement, Timing, class_bodies};
use crate::lambdas::dotted_name;
use crate::resolver::public::{Listed, exported_names};
use crate::resolver::{ProjectDecls, TypeCtx};
use crate::{CallSite, CallTarget, ModuleInput};
use heki_ast::Span;
use heki_ast::raw_ast::Expr;
use heki_ast::raw_ast::visitor::{Visitor, walk_expr};
use heki_ir::small::SmallMap;
use heki_ir::walk::{Answer, Budget, Closure, FnShape, KeySet, Visit, reach};
use heki_ir::{FunctionId, InstKind, IrFunction, ModuleIr, Terminator, VarId};
use heki_kb::{AnnotationsRead, StringAnnotations};
use heki_semantic::{ModuleImport, NameResolution, Scope, ScopeId, ScopeKind};
use rustc_hash::{FxHashMap, FxHashSet};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

/// The module globals that code running while the module loads may read: the module body with
/// the class bodies, comprehensions and type-parameter scopes it runs, where its decorators,
/// defaults, bases, the annotations the target version evaluates in place, and those a
/// decorator or base reads as it defines a class or function ([`AnnotationLoads`]) are read (from
/// the semantic model, and the target of an augmented assignment, which the model counts as a
/// binding only, from the IR); the module's functions that run meanwhile
/// ([`called_while_loading`], from their IR); and a star import of the module, which reads
/// what its `__all__` lists. By name, wherever the read is: a read after the module rebinds
/// the name, or under `if TYPE_CHECKING:`, counts too.
pub(super) struct LoadReads<'s> {
    names: FxHashSet<&'s str>,
    /// What the module's `__all__` lists ([`exported_names`]).
    exports: FxHashSet<String>,
    /// The module binds an `__all__` heki cannot read: a star import may read any name.
    any: bool,
    /// An import of another scope binds a class attribute.
    module_scope: Option<heki_semantic::ScopeId>,
    /// The names of `names` that code other than the module body itself reads: the scopes the
    /// module body runs (class bodies, comprehensions, type-parameter scopes) and the
    /// functions of `called`.
    outside_body: FxHashSet<&'s str>,
    /// The functions of the module that may run while it loads ([`called_while_loading`]).
    called: FxHashSet<&'s str>,
    /// The IR functions that may run while the module loads: the module body, the functions
    /// of `called`, and the class bodies these run.
    loading: FxHashSet<FunctionId>,
    /// The module globals the annotations of the functions read that code running while the
    /// module loads hands to a library function reading the annotations of what it is passed
    /// ([`handed_to_reader`]). Library code reads them through the functions' globals, not the
    /// module body: no binding of the body places such a read.
    handed: FxHashSet<String>,
}

impl<'s> LoadReads<'s> {
    /// Of `input`, whose call sites are `calls`.
    pub(super) fn of(
        input: &'s ModuleInput<'_>,
        cx: &TypeCtx<'_>,
        calls: &'s [CallSite],
        annotations: &'s AnnotationLoads,
    ) -> Self {
        let scopes = &input.semantic.scopes;
        let mut children: Vec<Vec<usize>> = vec![Vec::new(); scopes.len()];
        for (i, scope) in scopes.iter().enumerate() {
            if let Some(parent) = scope.parent.and_then(|p| children.get_mut(p.0 as usize)) {
                parent.push(i);
            }
        }
        let module = scopes.iter().position(|s| s.kind == ScopeKind::Module);
        let mut names = FxHashSet::default();
        let mut outside_body = FxHashSet::default();
        // Unmetered: each scope is visited once, and the walk is never open.
        reach(
            &Budget::unmetered("import_sites"),
            module,
            |i, out| out.extend((children[i].iter()).filter(|&&c| runs_with_its_block(&scopes[c]))),
            |i| {
                let scope = &scopes[i];
                let reads = (scope.reads.iter()).filter(|(_, r)| reads_a_global(scope, *r));
                let read = reads.map(|(name, _)| name.as_str());
                let read = read.chain(scope.inlined_comp_only_reads.iter().map(String::as_str));
                if Some(i) == module {
                    names.extend(read);
                } else {
                    for name in read {
                        names.insert(name);
                        outside_body.insert(name);
                    }
                }
                Visit::<()>::Expand
            },
        )
        .open_means(None);
        // A function reads a global by `LoadGlobal`, and a class body it runs reads one it
        // does not bind by `LoadGlobal` or `LoadName`, but not by the value a `del` leaves
        // where no later read uses it.
        // `VALUE += 1` in the module body reads `VALUE` first, which the semantic model counts
        // as a binding only.
        let ir = input.ir;
        let called = called_while_loading(ir, &input.module_name, calls);
        let mut loading = FxHashSet::default();
        let mut applications_run = FxHashSet::default();
        let mut handed = FxHashSet::default();
        for f in (ir.functions.iter()).filter(|f| !f.is_class_body) {
            let called_here = called.contains(f.qualname.as_str());
            if !called_here && !f.is_module_body {
                continue;
            }
            let bodies = std::iter::once(f).chain(class_bodies(ir, f).into_iter().map(|c| c.body));
            for body in bodies {
                loading.insert(body.id);
                let shape = std::cell::OnceCell::new();
                // The global each value of the module body is stored into, for a value handed to
                // a reader.
                let stored = std::cell::OnceCell::new();
                let insts = (body.blocks.iter()).flat_map(|b| &b.insts);
                for inst in insts {
                    match &inst.kind {
                        InstKind::LoadName { dst, .. }
                            if body.is_deletion_mark(*dst)
                                && shape
                                    .get_or_init(|| FnShape::new(body))
                                    .is_unread_deletion_mark(*dst) => {}
                        InstKind::LoadGlobal { name, .. } | InstKind::LoadName { name, .. }
                            if called_here =>
                        {
                            names.insert(name.as_str());
                            outside_body.insert(name.as_str());
                        }
                        InstKind::BinOp {
                            dst,
                            in_place: true,
                            ..
                        } if body.is_module_body => names.extend(body.var_name(*dst)),
                        // A definition whose decorator or base reads its annotations.
                        InstKind::MakeClosure {
                            func_id: Some(made),
                            ..
                        } => {
                            for read in annotations.read_by(*made) {
                                names.insert(read.name.as_str());
                                if !body.is_module_body {
                                    outside_body.insert(read.name.as_str());
                                }
                            }
                        }
                        InstKind::Call {
                            callee_var,
                            args,
                            kwargs,
                            ..
                        } => {
                            let shape = shape.get_or_init(|| FnShape::new(body));
                            if annotations.has_applications() {
                                let operands = (callee_var.iter().chain(args).copied())
                                    .chain(kwargs.iter().map(|(_, v)| *v));
                                applications_run.extend(annotations.run_by(shape, operands));
                            }
                            let callee =
                                callee_var.and_then(|c| dotted_name(shape, body.is_module_body, c));
                            handed.extend(handed_to_reader(cx, shape, callee, args, &stored));
                        }
                        InstKind::MethodCall {
                            recv,
                            method,
                            args,
                            kwargs,
                            ..
                        } => {
                            let shape = shape.get_or_init(|| FnShape::new(body));
                            if annotations.has_applications() {
                                let operands =
                                    (args.iter().copied()).chain(kwargs.iter().map(|(_, v)| *v));
                                applications_run.extend(annotations.run_by(shape, operands));
                            }
                            let callee = dotted_name(shape, body.is_module_body, *recv)
                                .map(|recv| format!("{recv}.{method}"));
                            handed.extend(handed_to_reader(cx, shape, callee, args, &stored));
                        }
                        _ => {}
                    }
                }
            }
        }
        // An application reads the annotations of the functions registered on it in the
        // library's code, through their globals, not in the module body: no binding of the body
        // places such a read.
        for name in applications_run
            .into_iter()
            .flat_map(|a| annotations.read_by_application(a))
        {
            names.insert(name);
            outside_body.insert(name);
        }
        let handed = handed_annotation_reads(cx, input.source, handed);
        let binds_all =
            module.is_some_and(|m| scopes[m].bindings.iter().any(|b| b.name == "__all__"));
        let listed = binds_all.then(|| exported_names(input).and_then(Listed::own));
        Self {
            names,
            any: matches!(listed, Some(None)),
            exports: (listed.flatten().into_iter())
                .flat_map(|names| names.into_vec())
                .collect(),
            module_scope: module.map(|m| scopes[m].id),
            outside_body,
            called,
            loading,
            handed,
        }
    }

    /// Whether code running while the module loads may read what `import` binds: the name it
    /// binds in the module, or, for an import in a class body, the class attribute, which heki
    /// does not follow through attribute reads.
    pub(super) fn reads(&self, import: &ModuleImport) -> bool {
        let name = import.bound_name.as_str();
        Some(import.scope) != self.module_scope
            || self.any
            || self.names.contains(name)
            || self.exports.contains(name)
            || self.handed.contains(name)
    }
}

impl LoadReads<'_> {
    /// Whether code that runs while the module loads, other than the module body itself, may
    /// read the name the module-level `import` binds: a class body (also one reading the name
    /// before binding it in its own namespace), a comprehension or type-parameter scope it
    /// runs, or a function that runs meanwhile. The module body's own reads are placed by
    /// their bindings ([`super::lazy_loads`]).
    pub(super) fn read_outside_the_body(&self, import: &ModuleImport) -> bool {
        let name = import.bound_name.as_str();
        self.outside_body.contains(name) || self.handed.contains(name)
    }

    /// When `statement`, at `site`, reads the module it names: while the module loads for a
    /// statement the module body or a class body it runs holds, one in a function that runs
    /// meanwhile, and a lazy one whose name such code reads; later for the others; never
    /// under `TYPE_CHECKING`.
    fn time_of(&self, statement: Statement<'_>, site: &ImportSite) -> Option<ReadTime> {
        let read_while_loading = matches!(statement, Statement::Import(imp) if self.reads(imp));
        match site.timing {
            Answer::Known(Timing::TypeChecking) => None,
            Answer::Known(Timing::Function) if !self.called.contains(&*site.qualname) => {
                Some(ReadTime::Later)
            }
            Answer::Known(Timing::Lazy) if !read_while_loading => Some(ReadTime::Later),
            _ => Some(ReadTime::Loading),
        }
    }

    /// What the module reads of the namespaces of other modules
    /// ([`super::ModuleImports::names_read`]; [`ANY_NAME`] past the budget of [`HeldNames`]:
    /// any name of any module), `statements` its import statements with their sites: the
    /// name a `from` import takes, every public name a star import takes (`m.*`), and the
    /// attributes code reads off what an import binds (`import m` then `m.Name`, each step of
    /// `a.b.Name`), also through a module global the module body binds to it, or, where that
    /// value goes anywhere else (an argument, a return, an element), any name of it, private
    /// ones included (`m.**`: `getattr(m, "_private")`, `mock.patch.object(m, "_private")`).
    /// Of the modules `decls` declares, and off a name one of them may be under: nothing asks
    /// what a module reads of the others. The names the module body's `from` statements take
    /// are left to their sites ([`super::ModuleImports::names_taken`]).
    pub(super) fn names_read<'a>(
        &self,
        ir: &'a ModuleIr,
        decls: &ProjectDecls,
        statements: &[(Statement<'a>, &ImportSite)],
    ) -> SmallMap<String, ReadTime> {
        let mut read = NamesRead::default();
        let mut held = HeldNames::of(ir);
        // What each import binds, by the span of its site, and by the module global it binds.
        let mut bases: FxHashMap<Span, Node> = FxHashMap::default();
        let mut bound: FxHashMap<&'a str, Vec<Node>> = FxHashMap::default();
        for &(statement, site) in statements {
            let Answer::Known(named) = &site.modules else {
                continue;
            };
            let [Named::Module(module)] = &**named else {
                continue;
            };
            // The module whose names the statement hands on: `import a.b` binds `a`.
            let from = match statement {
                Statement::Import(imp) if !imp.is_from && !imp.has_alias => {
                    module.split('.').next().unwrap_or(module)
                }
                _ => module,
            };
            if module.is_empty() || !decls.holds_name(from) {
                continue;
            }
            let Some(time) = self.time_of(statement, site) else {
                continue;
            };
            let imp = match statement {
                Statement::Star(_) => {
                    read.add(format!("{module}.*"), time);
                    continue;
                }
                Statement::Import(imp) => imp,
            };
            let base = match &site.form {
                ImportForm::From(name) => {
                    let base = format!("{module}.{name}");
                    if site.timing != Answer::Known(Timing::Body) {
                        read.add(base.clone(), time);
                    }
                    if !decls.holds_name(&base) {
                        continue;
                    }
                    base
                }
                _ => from.to_owned(),
            };
            let base = held.name(base);
            if Some(imp.scope) == self.module_scope {
                bound.entry(imp.bound_name.as_str()).or_default().push(base);
            }
            bases.insert(site.span, base);
        }
        if bases.is_empty() {
            return read.0;
        }
        let mut globals: FxHashMap<&'a str, Node> = (bound.into_iter())
            .filter_map(|(name, nodes)| Some((name, held.any_of(nodes)?)))
            .collect();
        // The module body first: the globals it binds to what an import binds are known when
        // the functions read them.
        let (body, functions): (Vec<&IrFunction>, Vec<&IrFunction>) =
            ir.functions.iter().partition(|f| f.is_module_body);
        let walked = body.into_iter().chain(functions).all(|f| {
            let time = if self.loading.contains(&f.id) {
                ReadTime::Loading
            } else {
                ReadTime::Later
            };
            attributes_read(f, time, &bases, &mut globals, &mut held)
        });
        if !walked || !held.spell(&mut read) {
            // Past the budget, the module may read any name of any module.
            read.add(ANY_NAME.to_owned(), ReadTime::Loading);
        }
        read.0
    }
}

/// What `f`, running at `time`, holds and reads of what the imports bind, kept in `held`:
/// `bases` by the span of the import, `globals` by the module global bound to it, which the
/// module body adds to. `false` past the budget of `held`.
fn attributes_read<'a>(
    f: &'a IrFunction,
    time: ReadTime,
    bases: &FxHashMap<Span, Node>,
    globals: &mut FxHashMap<&'a str, Node>,
    held: &mut HeldNames,
) -> bool {
    // What each value of `f` holds.
    let mut values: FxHashMap<VarId, Node> = FxHashMap::default();
    let escape = |held: &mut HeldNames, values: &FxHashMap<VarId, Node>, v: VarId| {
        if let Some(&of) = values.get(&v) {
            let every = held.attr(of, ANY_NAME);
            held.read(every, time);
        }
    };
    for block in &f.blocks {
        for phi in &block.phis {
            let joined = (phi.incoming.iter())
                .filter_map(|(_, v)| values.get(v).copied())
                .collect();
            if let Some(node) = held.any_of(joined) {
                values.insert(phi.dst, node);
            }
        }
        for inst in &block.insts {
            if held.budget.spent() {
                return false;
            }
            match &inst.kind {
                InstKind::Import { dst, .. } => {
                    if let Some(&node) = bases.get(&inst.span) {
                        values.insert(*dst, node);
                    }
                }
                InstKind::LoadGlobal { dst, name, .. } | InstKind::LoadName { dst, name } => {
                    if let Some(&node) = globals.get(name.as_str()) {
                        values.insert(*dst, node);
                    }
                }
                InstKind::Copy { dst, src } => {
                    if let Some(&node) = values.get(src) {
                        values.insert(*dst, node);
                    }
                }
                InstKind::AttrLoad { dst, obj, attr } => {
                    if let Some(&of) = values.get(obj) {
                        let node = held.attr(of, attr);
                        held.read(node, time);
                        values.insert(*dst, node);
                    }
                }
                InstKind::MethodCall {
                    recv,
                    method,
                    args,
                    kwargs,
                    ..
                } => {
                    if let Some(&of) = values.get(recv) {
                        let node = held.attr(of, method);
                        held.read(node, time);
                    }
                    for &v in args.iter().chain(kwargs.iter().map(|(_, v)| v)) {
                        escape(held, &values, v);
                    }
                }
                InstKind::AttrStore { value, .. } => escape(held, &values, *value),
                InstKind::AttrDelete { .. } => {}
                InstKind::StoreGlobal { name, value } if f.is_module_body => {
                    if let Some(&node) = values.get(value) {
                        let was = globals.get(name.as_str()).copied();
                        if let Some(joined) = held.any_of(was.into_iter().chain([node]).collect()) {
                            globals.insert(name.as_str(), joined);
                        }
                    }
                }
                kind => {
                    for v in kind.operands() {
                        escape(held, &values, v);
                    }
                }
            }
        }
        if let Terminator::Return(Some(v)) = &block.terminator {
            escape(held, &values, *v);
        }
    }
    !held.budget.spent()
}

/// A node of [`HeldNames`].
type Node = u32;

/// What a value may hold of what the imports bind ([`HeldNames`]).
enum Held {
    /// One dotted name: a module an import binds, or an attribute path off one.
    Name(String),
    /// What any of these nodes holds.
    AnyOf(Vec<Node>),
    /// The names an `AnyOf` node holds, each followed by this attribute path.
    Path(Node, String),
}

/// What the values of a module may hold of what its imports bind, and which of them the module
/// reads. A value joining others (a phi, a module global bound more than once) holds one node
/// naming theirs, and an attribute off it one node naming the path: a chain of joins keeps one
/// node per join, not every name each join may hold. The names are spelled out once per node
/// and attribute path, for the nodes read ([`Self::spell`]). One budget for the module, which
/// the names made and the nodes kept spend: a module global joins what its functions hold.
struct HeldNames {
    budget: Budget,
    nodes: Vec<Held>,
    names: FxHashMap<String, Node>,
    paths: FxHashMap<(Node, String), Node>,
    /// The nodes whose names the module reads, each with when.
    reads: Vec<(Node, ReadTime)>,
}

impl HeldNames {
    fn of(ir: &ModuleIr) -> Self {
        Self {
            budget: Budget::of_functions("import_names_read", &ir.functions),
            nodes: Vec::new(),
            names: FxHashMap::default(),
            paths: FxHashMap::default(),
            reads: Vec::new(),
        }
    }

    fn push(&mut self, held: Held) -> Node {
        self.nodes.push(held);
        (self.nodes.len() - 1) as Node
    }

    /// The node of the dotted name `name`.
    fn name(&mut self, name: String) -> Node {
        self.budget.take(name.len());
        if let Some(&node) = self.names.get(&name) {
            return node;
        }
        let node = self.push(Held::Name(name.clone()));
        self.names.insert(name, node);
        node
    }

    /// The node of the attribute `attr` off what `of` holds.
    fn attr(&mut self, of: Node, attr: &str) -> Node {
        let key = match &self.nodes[of as usize] {
            Held::Name(name) => return self.name(format!("{name}.{attr}")),
            Held::Path(any_of, path) => (*any_of, format!("{path}.{attr}")),
            Held::AnyOf(_) => (of, attr.to_owned()),
        };
        self.budget.take(key.1.len());
        if let Some(&node) = self.paths.get(&key) {
            return node;
        }
        let node = self.push(Held::Path(key.0, key.1.clone()));
        self.paths.insert(key, node);
        node
    }

    /// The node holding what any of `nodes` holds; `None` for none.
    fn any_of(&mut self, mut nodes: Vec<Node>) -> Option<Node> {
        self.budget.take(nodes.len());
        nodes.sort_unstable();
        nodes.dedup();
        match nodes.as_slice() {
            [] => None,
            &[node] => Some(node),
            _ => Some(self.push(Held::AnyOf(nodes))),
        }
    }

    fn read(&mut self, node: Node, time: ReadTime) {
        self.reads.push((node, time));
    }

    /// The names the nodes read hold, each with the earliest time it is read, into `out`:
    /// `false` past the budget. One walk from every read, so a node reached with the same
    /// attribute path and time is visited once however many reads reach it.
    fn spell(&self, out: &mut NamesRead) -> bool {
        // The attribute paths the walk carries, interned: `None` for no path.
        let paths: RefCell<(Vec<String>, FxHashMap<String, u32>)> = RefCell::default();
        let after = |name: &str, path: Option<u32>| match path {
            Some(path) => format!("{name}.{}", paths.borrow().0[path as usize]),
            None => name.to_owned(),
        };
        let walked = reach(
            &self.budget,
            (self.reads.iter()).map(|&(node, time)| (node, None, time)),
            |(node, path, time), next| match &self.nodes[node as usize] {
                Held::Name(_) => {}
                Held::AnyOf(nodes) => next.extend(nodes.iter().map(|&n| (n, path, time))),
                Held::Path(any_of, first) => {
                    let joined = after(first, path);
                    self.budget.take(joined.len());
                    let mut paths = paths.borrow_mut();
                    let (spelled, ids) = &mut *paths;
                    let id = *ids.entry(joined).or_insert_with_key(|joined| {
                        spelled.push(joined.clone());
                        (spelled.len() - 1) as u32
                    });
                    next.push((*any_of, Some(id), time));
                }
            },
            |(node, path, time)| {
                if let Held::Name(name) = &self.nodes[node as usize] {
                    let name = after(name, path);
                    if !self.budget.take(name.len()) {
                        return Visit::Stop(());
                    }
                    out.add(name, time);
                }
                Visit::Expand
            },
        );
        matches!(walked, Answer::Known(None)) && !self.budget.spent()
    }
}

/// [`LoadReads::names_read`] as it is gathered: each name with the earliest time it is read.
#[derive(Default)]
struct NamesRead(SmallMap<String, ReadTime>);

impl NamesRead {
    fn add(&mut self, name: String, time: ReadTime) {
        let earliest = self.0.entry(name).or_insert(time);
        *earliest = (*earliest).min(time);
    }
}

/// Whether a read in `scope` resolved `resolution` may read a module global: any read of the
/// module body, and of a class body, whose own names fall back to the globals while unbound;
/// a global or builtin read elsewhere (the module may bind a builtin's name).
fn reads_a_global(scope: &Scope, resolution: NameResolution) -> bool {
    match resolution {
        NameResolution::Global | NameResolution::Builtin => true,
        NameResolution::Local => matches!(scope.kind, ScopeKind::Module | ScopeKind::Class),
        NameResolution::Enclosing => false,
    }
}

/// Whether a scope runs when the block holding it runs: a class body, a comprehension, and the
/// type-parameter scope of a generic `def` or `class` (its bases, and its annotations where the
/// target version evaluates them in place). A function, a lambda, and the lazily evaluated
/// annotation, type-variable and type-alias scopes run later.
fn runs_with_its_block(scope: &Scope) -> bool {
    matches!(
        scope.kind,
        ScopeKind::Class | ScopeKind::Comprehension | ScopeKind::TypeParameters
    )
}

/// The qualified names of the functions of `ir`, the module `module`, that run while it loads:
/// those the module body calls by the project callees of `calls`, and those its `def` and
/// `class` statements and those of its class bodies apply as decorators, then those these call,
/// and the functions nested in them (a decorator a factory returns, a closure it calls).
fn called_while_loading<'c>(
    ir: &'c ModuleIr,
    module: &str,
    calls: &'c [CallSite],
) -> FxHashSet<&'c str> {
    let mut callees: FxHashMap<&str, Vec<&str>> = FxHashMap::default();
    for site in calls.iter().filter(|site| site.caller.module == module) {
        let CallTarget::Project(bound) = &site.target else {
            continue;
        };
        let here = bound.iter().filter(|b| b.callee.module == module);
        (callees.entry(site.caller.qualname.as_str()).or_default())
            .extend(here.map(|b| b.callee.qualname.as_str()));
    }
    let mut functions: Vec<&str> = (ir.functions.iter())
        .filter(|f| !f.is_module_body)
        .map(|f| f.qualname.as_str())
        .collect();
    functions.sort_unstable();
    functions.dedup();
    let decorators = (ir.functions.iter())
        .filter(|f| !f.qualname.contains("<locals>"))
        .flat_map(|f| &f.decorators)
        .filter_map(|d| {
            functions
                .binary_search(&d.as_str())
                .ok()
                .map(|i| functions[i])
        });
    let mut called: FxHashSet<&str> = FxHashSet::default();
    // Unmetered: each function is visited once, and the walk is never open.
    reach(
        &Budget::unmetered("import_sites"),
        std::iter::once("<module>").chain(decorators),
        |caller, out| {
            let prefix = format!("{caller}.<locals>.");
            let from = functions.partition_point(|q| *q < prefix.as_str());
            let to = from + functions[from..].partition_point(|q| q.starts_with(&prefix));
            out.extend(callees.get(caller).into_iter().flatten());
            out.extend(&functions[from..to]);
        },
        |f| {
            called.insert(f);
            Visit::<()>::Expand
        },
    )
    .open_means(None);
    called.remove("<module>");
    called
}

/// The module global naming the function that a call in the function shaped `shape`, of the
/// value whose dotted name is `callee`, hands first (`args`) to a library function the catalog
/// says reads the annotations of what it is passed (`typer.run(main)`,
/// `typing.get_type_hints(f)`): one read as a global, or in the module body, the value stored
/// into one (`stored`, built once). A callee or an argument a parameter or a local holds names
/// no such function.
fn handed_to_reader<'a>(
    cx: &TypeCtx<'_>,
    shape: &FnShape<'a>,
    callee: Option<String>,
    args: &[VarId],
    stored: &std::cell::OnceCell<FxHashMap<VarId, &'a str>>,
) -> Option<String> {
    let symbol = cx.module.resolve_dotted(&callee?, false)?;
    if !cx.kb.reads_passed_annotations(&symbol) {
        return None;
    }
    let root = shape.copy_root(*args.first()?);
    match shape.inst(root).map(|i| &i.kind) {
        Some(InstKind::LoadGlobal { name, .. } | InstKind::LoadName { name, .. }) => {
            Some(name.clone())
        }
        _ if shape.f.is_module_body => {
            let stored = stored.get_or_init(|| stored_globals(shape));
            stored.get(&root).map(|name| (*name).to_owned())
        }
        _ => None,
    }
}

/// The module global each value of the module body shaped `shape` is stored into, by its copy
/// root: the first, for a value stored into several.
fn stored_globals<'a>(shape: &FnShape<'a>) -> FxHashMap<VarId, &'a str> {
    let mut out = FxHashMap::default();
    for inst in (shape.f.blocks.iter()).flat_map(|b| &b.insts) {
        if let InstKind::StoreGlobal { name, value } = &inst.kind {
            out.entry(shape.copy_root(*value)).or_insert(name.as_str());
        }
    }
    out
}

/// The module globals the annotations of the functions the module defines at its top level as
/// `handed` may read, where a library function reads them ([`handed_to_reader`]): any name they
/// spell, since the catalog does not say when nor how such a function reads them
/// (`fastapi.Depends` reads none as it is called).
fn handed_annotation_reads(
    cx: &TypeCtx<'_>,
    source: &str,
    handed: FxHashSet<String>,
) -> FxHashSet<String> {
    let ir = cx.ir();
    let definitions = Definitions::new(cx, source);
    let functions = (ir.functions.iter())
        .filter(|g| !g.is_class_body && !g.is_module_body && handed.contains(&g.qualname));
    let mut out = FxHashSet::default();
    for g in functions {
        let scope = definitions.scope(g);
        let bound = |name: &str| definitions.binds(g, scope, name);
        for text in Definitions::texts(g) {
            let names =
                annotation_reads(cx, text, ir.has_future_annotations, Reader::Maybe, &bound);
            out.extend(names.into_iter().map(|(name, _)| name));
        }
    }
    out
}

/// Which of `names`, module globals, the annotations of the module's definitions outside its
/// functions read, also in the strings nested in them: of the module body's variables, of its
/// classes' fields, and of the parameters and returns of its functions and their methods.
/// Something may evaluate such an annotation from the module's globals at any time, after the
/// module has loaded too (`typing.get_type_hints`, the `__annotate__` of PEP 649, a Typer
/// application running a command), and its annotation scope sees no local of a function. The
/// annotations of a function or class nested in a function see that function's locals.
pub(super) fn read_by_annotations(
    cx: &TypeCtx<'_>,
    source: &str,
    names: &FxHashSet<&str>,
) -> FxHashSet<String> {
    let ir = cx.ir();
    let definitions = Definitions::new(cx, source);
    let mut out = FxHashSet::default();
    for g in (ir.functions.iter()).filter(|g| !g.qualname.contains("<locals>")) {
        let scope = std::cell::OnceCell::new();
        for text in Definitions::texts_spelling(g, names) {
            let scope = *scope.get_or_init(|| definitions.scope(g));
            let bound = |name: &str| definitions.binds(g, scope, name);
            let read = annotation_reads(cx, text, ir.has_future_annotations, Reader::Maybe, &bound);
            out.extend(
                (read.into_iter())
                    .filter_map(|(name, _)| names.contains(name.as_str()).then_some(name)),
            );
        }
    }
    out
}

/// A module global that the annotations of one definition may read when a decorator or base
/// reads them as the definition runs ([`AnnotationLoads`]).
pub(super) struct AnnotationRead {
    pub(super) name: String,
    /// The reader reads the name there: the catalog says when it reads the annotations and,
    /// for a string one, how. Otherwise it only may.
    pub(super) certain: bool,
}

/// The annotations that library code reads while a definition runs, by the definition (its
/// function or class body), from the catalog ([`heki_kb::AnnotationReaders`]): the fields of a
/// class a decorator or a library base of its MRO reads when the class is created
/// (`@dataclass`, `NamedTuple`, `TypedDict`, a pydantic model), and the parameter and return
/// annotations of a function a decorator reads where it is applied (`register` of a
/// `singledispatch` function), or may read (one whose row does not say when it reads them).
/// From 3.14 no annotation runs where it is written, so these reads run only through the
/// reader: a lazy import such an annotation names loads there (PEP 810). By name, as
/// [`LoadReads`] counts.
#[derive(Default)]
pub(super) struct AnnotationLoads {
    by_definition: FxHashMap<FunctionId, Vec<AnnotationRead>>,
    /// The module globals the annotations read of the functions that a decorator the catalog
    /// says reads them when the registered function is used (`when = "call"`) registers on a
    /// module global holding a library instance (`@app.command()` after `app = typer.Typer()`),
    /// by that global, the application. It reads them when it runs, which a call of it or a
    /// call it is handed to may do ([`Self::run_by`]).
    by_application: FxHashMap<String, BTreeSet<String>>,
    /// The module globals the module body binds to an application (`runner = app`), with the
    /// application's global.
    aliases: FxHashMap<String, String>,
    /// The values the module body stores into the global of an application, by their copy
    /// root, with that global: the module body reads its own globals back as these values.
    module_body_values: FxHashMap<VarId, String>,
}

/// When a reader reads the annotations of a definition ([`AnnotationLoads`]), and how it reads a
/// string one (`None`: the catalog does not say).
#[derive(Clone, Copy)]
enum Reader {
    AsDefined(Option<StringAnnotations>),
    Maybe,
}

/// A reader of the annotations of a function ([`function_readers`]), with the module global
/// holding the application it registers the function on, for one that reads them only when the
/// application runs.
struct FunctionReader<'f> {
    reader: Reader,
    application: Option<&'f str>,
}

impl AnnotationLoads {
    pub(super) fn of(cx: &TypeCtx<'_>, source: &str) -> Self {
        let ir = cx.ir();
        let mut out = Self::default();
        // The functions by qualified name, for the decorators that are an attribute of one.
        let functions = std::cell::OnceCell::new();
        let functions = || {
            functions.get_or_init(|| {
                let mut by_name: FxHashMap<&str, Vec<&IrFunction>> = FxHashMap::default();
                for g in (ir.functions.iter()).filter(|g| !g.is_class_body) {
                    by_name.entry(g.qualname.as_str()).or_default().push(g);
                }
                by_name
            })
        };
        let definitions = Definitions::new(cx, source);
        let inherited = InheritedReaders::default();
        // Nothing asks for the reads of other names.
        let imported: FxHashSet<&str> = (cx.semantic.imports.iter())
            .map(|imp| imp.bound_name.as_str())
            .collect();
        for g in (ir.functions.iter()).filter(|g| !g.is_module_body) {
            let texts = Definitions::texts_spelling(g, &imported);
            if texts.is_empty() {
                continue;
            }
            let readers = if g.is_class_body {
                let fields = field_readers(cx, g, &inherited).into_iter();
                fields
                    .map(|reader| FunctionReader {
                        reader,
                        application: None,
                    })
                    .collect()
            } else {
                function_readers(cx, g, functions)
            };
            if readers.is_empty() {
                continue;
            }
            let scope = definitions.scope(g);
            let bound = |name: &str| definitions.binds(g, scope, name);
            let mut read: BTreeMap<String, bool> = BTreeMap::new();
            for FunctionReader {
                reader,
                application,
            } in readers
            {
                for text in &texts {
                    let names =
                        annotation_reads(cx, text, ir.has_future_annotations, reader, &bound);
                    match application {
                        Some(application) => {
                            let held = out.by_application.entry(application.to_owned());
                            held.or_default()
                                .extend(names.into_iter().map(|(name, _)| name));
                        }
                        None => {
                            for (name, certain) in names {
                                *read.entry(name).or_default() |= certain;
                            }
                        }
                    }
                }
            }
            if !read.is_empty() {
                let reads = read
                    .into_iter()
                    .map(|(name, certain)| AnnotationRead { name, certain });
                out.by_definition.insert(g.id, reads.collect());
            }
        }
        if !out.by_application.is_empty() {
            out.bind_module_body_values(ir);
        }
        out
    }

    /// Adds what the module body binds to an application, in the order of its blocks: the
    /// values it stores into the global of one ([`Self::module_body_values`]), and the module
    /// globals it binds to one ([`Self::aliases`]).
    fn bind_module_body_values(&mut self, ir: &ModuleIr) {
        let body = ir.function(ir.module_fn);
        let shape = FnShape::new(body);
        for inst in (body.blocks.iter()).flat_map(|b| &b.insts) {
            let InstKind::StoreGlobal { name, value } = &inst.kind else {
                continue;
            };
            match self.application(&shape, *value) {
                Some(held) => {
                    let held = held.to_owned();
                    self.aliases.insert(name.clone(), held);
                }
                None if self.by_application.contains_key(name.as_str()) => {
                    (self.module_body_values).insert(shape.copy_root(*value), name.clone());
                }
                None => {}
            }
        }
    }

    /// The module global of the application that the value `v` of the function shaped `shape`
    /// holds, if it holds one: read from that global or an alias of it, or, in the module body,
    /// the value stored into the global.
    fn application<'a>(&'a self, shape: &FnShape<'_>, v: VarId) -> Option<&'a str> {
        let root = shape.copy_root(v);
        let name = match shape.inst(root).map(|i| &i.kind) {
            _ if shape.f.is_module_body && self.module_body_values.contains_key(&root) => {
                &self.module_body_values[&root]
            }
            Some(InstKind::LoadGlobal { name, .. } | InstKind::LoadName { name, .. }) => {
                self.aliases.get(name).unwrap_or(name)
            }
            _ => return None,
        };
        (self.by_application.get_key_value(name.as_str())).map(|(name, _)| name.as_str())
    }

    /// Whether some definition is registered on an application ([`Self::by_application`]).
    pub(super) fn has_applications(&self) -> bool {
        !self.by_application.is_empty()
    }

    /// The applications a call in the function shaped `shape` may run, by their globals,
    /// `operands` the values it calls and hands over: one it calls, and one it hands to a call
    /// (`get_command(app)`, `app.add_typer(users)`).
    pub(super) fn run_by<'a>(
        &'a self,
        shape: &FnShape<'_>,
        operands: impl Iterator<Item = VarId>,
    ) -> impl Iterator<Item = &'a str> {
        let run: Vec<&str> = operands
            .filter_map(|v| self.application(shape, v))
            .collect();
        run.into_iter()
    }

    /// The module globals the annotations of the functions registered on the application
    /// `application` (its global) read when it runs. None is certain: heki does not establish
    /// that the call runs after the registration or reaches the same object.
    pub(super) fn read_by_application(&self, application: &str) -> impl Iterator<Item = &str> {
        self.by_application[application].iter().map(String::as_str)
    }

    /// What the annotations of the definition `made` (its function or class body) read when it
    /// runs.
    pub(super) fn read_by(&self, made: FunctionId) -> &[AnnotationRead] {
        self.by_definition.get(&made).map_or(&[], Vec::as_slice)
    }
}

/// The definitions of a module, with what the annotation scope of each sees bound short of the
/// module ([`Self::binds`]).
struct Definitions<'a, 'c> {
    cx: &'a TypeCtx<'c>,
    source: &'a str,
    lines: std::cell::OnceCell<heki_ast::LineIndex>,
    scopes: std::cell::OnceCell<heki_semantic::FunctionScopes<'a>>,
}

impl<'a, 'c> Definitions<'a, 'c> {
    fn new(cx: &'a TypeCtx<'c>, source: &'a str) -> Self {
        Self {
            cx,
            source,
            lines: std::cell::OnceCell::new(),
            scopes: std::cell::OnceCell::new(),
        }
    }

    /// The annotations of the definition `g`: of a class or the module body, those of the names
    /// it binds (a class's fields), and of a function, those of its parameters and return.
    fn texts(g: &IrFunction) -> Vec<&str> {
        if g.is_class_body || g.is_module_body {
            let fields = g.local_annotations.iter();
            let fields = fields.filter(|a| !a.target.contains(['.', '[', '(']));
            fields.map(|a| a.annotation.as_str()).collect()
        } else {
            let params = g.params.iter().filter_map(|p| p.annotation.as_deref());
            params.chain(g.return_annotation.as_deref()).collect()
        }
    }

    /// The [`Self::texts`] of `g` that may read one of `names`: those that spell it as a word,
    /// and those Python may read one from that they do not spell: by an escape
    /// (`"m\x6fdels.Base"`), in parts (`"mod" "els.Base"`), or in letters it takes for others.
    fn texts_spelling<'g>(g: &'g IrFunction, names: &FxHashSet<&str>) -> Vec<&'g str> {
        let in_parts = |text: &str| text.matches(['"', '\'']).nth(2).is_some();
        let mut texts = Self::texts(g);
        texts.retain(|text| {
            text.contains('\\')
                || !text.is_ascii()
                || in_parts(text)
                || (text.split(|c: char| !(c.is_alphanumeric() || c == '_')))
                    .any(|w| names.contains(w))
        });
        texts
    }

    /// The scope whose names the annotation scope of `g` sees first: the class body for its
    /// fields, and for a function its own scope, found by its name and the line of the `def` it
    /// shares, whose parent runs the `def`. None for the module body, which sees the module.
    fn scope(&self, g: &IrFunction) -> Option<ScopeId> {
        if g.is_module_body {
            None
        } else if g.is_class_body {
            (g.owner_class)
                .and_then(|c| self.cx.semantic.classes.get(c.0 as usize))
                .map(|c| c.scope)
        } else {
            let lines = (self.lines).get_or_init(|| heki_ast::LineIndex::from_source(self.source));
            let scopes = (self.scopes).get_or_init(|| self.cx.semantic.function_scopes());
            scopes.get(&g.name, lines.line(g.undecorated.start))
        }
    }

    /// Whether the annotation scope of `g`, which sees `scope` ([`Self::scope`]), finds `name`
    /// bound short of the module: in the class body, the block running the `def`, or a function
    /// around them.
    fn binds(&self, g: &IrFunction, scope: Option<ScopeId>, name: &str) -> bool {
        scope.is_some_and(|scope| {
            if !g.is_class_body {
                return self.cx.semantic.annotation_binder(scope, name).is_some();
            }
            // A bare annotation (`uuid: uuid.UUID`) binds no class attribute: the class body
            // binds the name where it stores a value into it.
            let stores = || g.var_names.iter().flatten().any(|v| v == name);
            (self.cx.semantic.class_annotation_binder(scope, name))
                .is_some_and(|binder| binder.id != scope || stores())
        })
    }
}

/// The library classes a class derives from that the catalog lists as reading the fields of
/// their subclasses. The class bodies of a module share what their common bases give.
#[derive(Default)]
struct InheritedReaders {
    /// The classes asked about, each by its place, and the places by class.
    classes: RefCell<(Vec<String>, FxHashMap<String, usize>)>,
    readers: Closure<usize, KeySet<String>>,
}

impl InheritedReaders {
    fn place(&self, class: String) -> usize {
        let (classes, places) = &mut *self.classes.borrow_mut();
        *places.entry(class).or_insert_with_key(|class| {
            classes.push(class.clone());
            classes.len() - 1
        })
    }

    fn of(&self, cx: &TypeCtx<'_>, class: &str) -> Vec<String> {
        let class_at = |place: usize| self.classes.borrow().0[place].clone();
        let own = |place| {
            let class = class_at(place);
            let reads = cx.kb.base_reads_annotations(&class) == Some(AnnotationsRead::Fields)
                && cx.project.class_decl(&class).is_none();
            reads.then_some(class).into_iter().collect()
        };
        let next = |place, out: &mut Vec<usize>| {
            let bases = cx.project.direct_bases(&class_at(place));
            out.extend(bases.into_iter().map(|base| self.place(base)));
        };
        // Unmetered: the walk visits each class once.
        let budget = Budget::unmetered("import_annotation_readers");
        let found = (self.readers).ask(&budget, self.place(class.to_owned()), own, next);
        found.open_means(Rc::default()).iter().cloned().collect()
    }
}

/// The readers of the fields of the class body `body`: its decorators and the library classes it
/// derives from ([`InheritedReaders`]) that the catalog lists as reading the fields when the
/// class is created. A base whose row reads only a class naming it among its own bases
/// (`NamedTuple`) counts only there.
fn field_readers(cx: &TypeCtx<'_>, body: &IrFunction, inherited: &InheritedReaders) -> Vec<Reader> {
    let fields = |read: Option<AnnotationsRead>| read == Some(AnnotationsRead::Fields);
    let decorators = body
        .decorators
        .iter()
        .filter_map(|d| cx.module.decorator_symbol(d));
    let decorators = decorators.filter(|s| fields(cx.kb.decorator_reads_annotations(s)));
    let class = format!("{}.{}", cx.module.module_name, body.qualname);
    let direct = cx.project.direct_bases(&class);
    let bases = inherited.of(cx, &class).into_iter();
    // A base whose class keeps no metaclass reading fields (`NamedTuple`) reads only the class
    // naming it.
    let bases = bases.filter(|c| direct.contains(c) || !cx.kb.reads_direct_subclasses_only(c));
    (decorators.chain(bases))
        .map(|s| Reader::AsDefined(cx.kb.annotation_strings(&s)))
        .collect()
}

/// The readers of the annotations of the function `f`: its decorators the catalog lists as
/// reading a function's annotations, as it is applied where the row says how it reads a string
/// one, else at a time heki does not know. One the row says reads them only when the
/// registered function is used reads them when the application it is called on runs
/// ([`TypeCtx::decorator_receiver`]), and nothing for another receiver.
fn function_readers<'f, 'm>(
    cx: &TypeCtx<'_>,
    f: &'f IrFunction,
    functions: impl Fn() -> &'m FxHashMap<&'m str, Vec<&'m IrFunction>>,
) -> Vec<FunctionReader<'f>> {
    let symbols =
        (f.decorators.iter()).filter_map(|d| Some((d, decorator_symbol(cx, f, d, &functions)?)));
    let symbols = symbols
        .filter(|(_, s)| cx.kb.decorator_reads_annotations(s) == Some(AnnotationsRead::Functions));
    symbols
        .filter_map(|(d, s)| {
            let reader = match cx.kb.annotation_strings(&s) {
                Some(strings) => Reader::AsDefined(Some(strings)),
                None => Reader::Maybe,
            };
            let application = if cx.kb.decorator_reads_at_call(&s) {
                Some(cx.decorator_receiver(f, d)?)
            } else {
                None
            };
            Some(FunctionReader {
                reader,
                application,
            })
        })
        .collect()
}

/// The symbol of the decorator `text` of the function `f`: for an attribute applied without a
/// call of a function the same scope defines (`@f.register` after `@singledispatch def f`), that
/// attribute of the symbol of the function's decorator whose attribute the catalog lists as
/// reading annotations (`functools.singledispatch.register`), else
/// [`crate::resolver::ModuleDecls::decorator_symbol`]. A function bound by an assignment
/// (`show = singledispatch(f)`) is not followed.
fn decorator_symbol<'m>(
    cx: &TypeCtx<'_>,
    f: &IrFunction,
    text: &str,
    functions: impl Fn() -> &'m FxHashMap<&'m str, Vec<&'m IrFunction>>,
) -> Option<String> {
    // An attribute of a function the scope defines: the module's names do not bind it.
    let attribute = || {
        let (owner, attr) = text
            .trim()
            .rsplit_once('.')
            .filter(|_| !text.contains('('))?;
        let owner = match f.qualname.rsplit_once('.') {
            Some((scope, _)) => format!("{scope}.{owner}"),
            None => owner.to_owned(),
        };
        let defined = functions().get(owner.as_str())?;
        let decorators = defined.iter().flat_map(|g| &g.decorators);
        // The decorator whose attribute the catalog lists: another one applied over it (`cache`)
        // keeps the attribute, but its own `register` names no reader.
        (decorators.filter_map(|d| cx.module.decorator_symbol(d)))
            .map(|symbol| format!("{symbol}.{attr}"))
            .find(|symbol| cx.kb.decorator_reads_annotations(symbol).is_some())
    };
    attribute().or_else(|| cx.decorator_symbol(f, text))
}

/// The names the annotation `text` (its source) reads when `reader` reads it, each with whether
/// it certainly does ([`AnnotationRead::certain`]). Under `from __future__ import annotations`
/// (`future`) the annotation is the string of its source, as is one that does not parse as an
/// expression. The names of an annotation that is not a string are evaluated in the annotation
/// scope of its definition: one `bound` there reads no module name. A string one is evaluated
/// in the module's namespace (`get_type_hints` of a function, the leading name `dataclass`
/// looks up).
fn annotation_reads(
    cx: &TypeCtx<'_>,
    text: &str,
    future: bool,
    reader: Reader,
    bound: &dyn Fn(&str) -> bool,
) -> Vec<(String, bool)> {
    let resolve = |dotted: &str| cx.module.resolve_dotted(dotted, true);
    let expr = (!future)
        .then(|| heki_ast::parse_expression(text))
        .flatten();
    let string = match &expr {
        Some(Expr::StringLiteral(s)) => Some(s.value.to_str().to_owned()),
        Some(_) => None,
        None => Some(text.to_owned()),
    };
    let mut out = Vec::new();
    match (reader, string) {
        (Reader::AsDefined(strings), None) => {
            let names = expr
                .as_ref()
                .map(|e| AnnotationNames::of(e, &resolve))
                .unwrap_or_default();
            out.extend((names.names.into_iter()).filter_map(|n| (!bound(&n)).then_some((n, true))));
            // A string nested in the annotation stays a string, unless the reader evaluates it.
            let nested = strings.map(|s| s == StringAnnotations::Evaluated);
            for string in names.strings {
                out.extend(string_reads(&string, nested, &resolve));
            }
        }
        (Reader::AsDefined(Some(StringAnnotations::Kept)), Some(_)) => {}
        (Reader::AsDefined(Some(StringAnnotations::LeadingName)), Some(string)) => {
            out.extend(leading_names(cx, &string).into_iter().map(|n| (n, true)));
        }
        (Reader::AsDefined(Some(StringAnnotations::Evaluated)), Some(string)) => {
            out.extend(string_reads(&string, Some(true), &resolve));
        }
        (Reader::AsDefined(None), Some(string)) => {
            out.extend(string_reads(&string, None, &resolve));
        }
        (Reader::Maybe, Some(string)) => out.extend(string_reads(&string, None, &resolve)),
        (Reader::Maybe, None) => {
            let names = expr
                .as_ref()
                .map(|e| AnnotationNames::of(e, &resolve))
                .unwrap_or_default();
            out.extend(
                (names.names.into_iter()).filter_map(|n| (!bound(&n)).then_some((n, false))),
            );
            for string in names.strings {
                out.extend(string_reads(&string, None, &resolve));
            }
        }
    }
    out
}

/// The names the string annotation `string` spells, the strings nested in it included, read
/// certainly (`Some(true)`), not at all (`Some(false)`), or maybe (`None`).
fn string_reads(
    string: &str,
    certain: Option<bool>,
    resolve: &dyn Fn(&str) -> Option<String>,
) -> Vec<(String, bool)> {
    if certain == Some(false) {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut pending = vec![string.to_owned()];
    // Each string is parsed once: a nested string is shorter than the one holding it.
    while let Some(text) = pending.pop() {
        let Some(expr) = heki_ast::parse_expression(&text) else {
            continue;
        };
        let names = AnnotationNames::of(&expr, resolve);
        out.extend(names.names.into_iter().map(|n| (n, certain == Some(true))));
        pending.extend(names.strings);
    }
    out
}

/// The names the standard library `dataclass` looks up of the string annotation `string`
/// ([`StringAnnotations::LeadingName`]): it matches `^(?:\s*(\w+)\s*\.)?\s*(\w+)` and reads the
/// first name, and the second where the first is the module `typing` or `dataclasses`.
fn leading_names(cx: &TypeCtx<'_>, string: &str) -> Vec<String> {
    let word = |s: &str| -> (String, usize) {
        let s = s.trim_start();
        let end = s
            .find(|c: char| !(c.is_alphanumeric() || c == '_'))
            .unwrap_or(s.len());
        (s[..end].to_owned(), end)
    };
    let rest = string.trim_start();
    let (first, end) = word(rest);
    let second = rest[end..]
        .trim_start()
        .strip_prefix('.')
        .map(|after| word(after).0);
    let module = cx.module.imports.get(&first).map(String::as_str);
    let mut out = vec![first];
    if matches!(module, Some("typing" | "dataclasses")) {
        out.extend(second);
    }
    // No word where the pattern needs one: it matches nothing there.
    out.retain(|name| !name.is_empty());
    out
}

/// The names an expression reads, and the strings it holds as forward references: not the
/// values of a `Literal` nor the metadata of an `Annotated`, which `get_type_hints` leaves as
/// they are.
#[derive(Default)]
struct AnnotationNames {
    names: Vec<String>,
    strings: Vec<String>,
}

impl AnnotationNames {
    /// `resolve` gives the object a dotted name of the module reads (`typing.Annotated`).
    fn of(expr: &Expr, resolve: &dyn Fn(&str) -> Option<String>) -> Self {
        let mut collect = CollectNames {
            out: Self::default(),
            resolve,
            values: false,
        };
        collect.visit_expr(expr);
        collect.out
    }
}

struct CollectNames<'r> {
    out: AnnotationNames,
    resolve: &'r dyn Fn(&str) -> Option<String>,
    /// Inside a `Literal` or the metadata of an `Annotated`: a string there is a value.
    values: bool,
}

impl CollectNames<'_> {
    fn visit_values(&mut self, expr: &Expr) {
        let outer = std::mem::replace(&mut self.values, true);
        self.visit_expr(expr);
        self.values = outer;
    }
}

impl<'a> Visitor<'a> for CollectNames<'_> {
    fn visit_expr(&mut self, expr: &'a Expr) {
        match expr {
            Expr::Name(n) => self.out.names.push(n.id.to_string()),
            Expr::StringLiteral(s) if !self.values => {
                self.out.strings.push(s.value.to_str().to_owned());
            }
            Expr::Subscript(sub) => {
                self.visit_expr(&sub.value);
                let form = dotted(&sub.value).and_then(|name| (self.resolve)(&name));
                match form.as_deref() {
                    Some("typing.Literal" | "typing_extensions.Literal") => {
                        self.visit_values(&sub.slice);
                    }
                    // `Annotated` takes a type and at least one metadata argument.
                    Some("typing.Annotated" | "typing_extensions.Annotated") => {
                        if let Expr::Tuple(t) = &*sub.slice {
                            for (i, arg) in t.elts.iter().enumerate() {
                                if i == 0 {
                                    self.visit_expr(arg);
                                } else {
                                    self.visit_values(arg);
                                }
                            }
                        } else {
                            // One argument is no `Annotated` at run time: read it as any other.
                            self.visit_expr(&sub.slice);
                        }
                    }
                    _ => self.visit_expr(&sub.slice),
                }
            }
            _ => walk_expr(self, expr),
        }
    }
}

/// The dotted name `expr` spells (`typing.Annotated`), if it is one.
fn dotted(expr: &Expr) -> Option<String> {
    let mut parts = Vec::new();
    let mut at = expr;
    while let Expr::Attribute(a) = at {
        parts.push(a.attr.as_str());
        at = &a.value;
    }
    let Expr::Name(head) = at else { return None };
    parts.push(head.id.as_str());
    parts.reverse();
    Some(parts.join("."))
}
