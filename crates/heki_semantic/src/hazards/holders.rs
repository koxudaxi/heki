//! Which names of a module hold a module, class or function of [`super::names`], and where.

use super::names;
use crate::top_level::target_names;
use crate::walk::FunctionBodies;
use crate::{ModuleImport, NameResolution, Scope, ScopeId, ScopeKind, SemanticModel};
use heki_ast::Ranged;
use heki_ast::raw_ast::statement_visitor::{StatementVisitor, walk_stmt};
use heki_ast::raw_ast::{Expr, ExprCall, Stmt};
use rustc_hash::{FxHashMap, FxHashSet};

const MODULE: ScopeId = ScopeId(0);

/// A name in the scope that binds it.
type Holder<'a> = (ScopeId, &'a str);

/// Where a name is read: a scope of the model, and the lambdas and comprehensions around the read
/// in it, which the model's scopes do not tell apart by place.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct Block {
    pub(super) scope: ScopeId,
    inner: Option<usize>,
}

impl Block {
    pub(super) fn body(scope: ScopeId) -> Self {
        Self { scope, inner: None }
    }
}

/// The names a lambda or a comprehension binds, sorted, and the one around it.
struct Inner<'a> {
    names: Vec<&'a str>,
    around: Option<usize>,
}

/// What a name may hold: places of [`super::names`], certain unless only a star import binds it.
#[derive(Clone, Default)]
pub(super) struct Held {
    pub(super) places: Vec<&'static str>,
    pub(super) certain: bool,
}

/// An assignment, or the default of a parameter, that gives a name to what another name, or an
/// attribute of it, holds.
struct Alias<'a> {
    from: Holder<'a>,
    attributes: Vec<&'a str>,
    to: Holder<'a>,
}

pub(super) struct Holders<'a> {
    model: &'a SemanticModel,
    held: FxHashMap<Holder<'a>, Vec<&'static str>>,
    /// The names the module's namespace binds, from its body or by `global`.
    bound: FxHashSet<&'a str>,
    /// The modules whose names a star import binds: a place of [`super::names`], `None` for any
    /// other module.
    stars: Vec<Option<&'static str>>,
    /// What the names hold that the module does not bind, as far as asked.
    free: FxHashMap<&'a str, Held>,
    /// The scope each name asked for is read from, by block ([`Self::binder`]).
    binders: FxHashMap<(Block, &'a str), Option<ScopeId>>,
    inner: Vec<Inner<'a>>,
    /// What the imports bind, each as often as it is imported.
    pub(super) imported: Vec<&'static str>,
}

impl<'a> Holders<'a> {
    pub(super) fn of(model: &'a SemanticModel, bodies: &FunctionBodies, suite: &'a [Stmt]) -> Self {
        let binds = |scope: &'a Scope| {
            let of_module = |name: &str| scope.id == MODULE || declares(&scope.global_decls, name);
            let seen = scope.bindings.iter().filter(|b| !b.in_comprehension);
            (seen.map(|b| b.name.as_str())).filter(move |name| of_module(name))
        };
        let live = |at: u32| !model.in_type_checking(at) && !model.in_main_guard(at);
        let mut holders = Self {
            model,
            held: FxHashMap::default(),
            bound: model.scopes.iter().flat_map(binds).collect(),
            stars: (model.star_imports.iter())
                .filter(|star| live(star.span.start))
                .map(|star| place_of(star.module.as_deref().filter(|_| star.level == 0)?))
                .collect(),
            free: FxHashMap::default(),
            binders: FxHashMap::default(),
            inner: Vec::new(),
            imported: Vec::new(),
        };
        let mut new = Vec::new();
        for import in model.imports.iter().filter(|i| live(i.span.start)) {
            if let Some(place) = imported_place(import) {
                let holder = holders.holder(&import.bound_name, Block::body(import.scope));
                holders.hold(holder, place, &mut new);
                holders.imported.push(place);
            }
        }
        let mut found = Aliases {
            holders: &holders,
            bodies,
            scope: MODULE,
            found: Vec::new(),
        };
        found.visit_body(suite);
        let aliases = found.found;
        holders.follow(&aliases, new);
        holders
    }

    /// Gives each alias what the name it is made from holds, once per name and place.
    fn follow(&mut self, aliases: &[Alias<'a>], mut new: Vec<(Holder<'a>, &'static str)>) {
        let mut made_from: FxHashMap<Holder<'a>, Vec<&Alias<'a>>> = FxHashMap::default();
        for alias in aliases {
            made_from.entry(alias.from).or_default().push(alias);
            let (scope, name) = alias.from;
            if scope == MODULE && !self.bound.contains(name) {
                let held = self.free(name);
                let places = held.places.into_iter().filter(|_| held.certain);
                for place in places.filter_map(|place| below(place, &alias.attributes)) {
                    self.hold(alias.to, place, &mut new);
                }
            }
        }
        while let Some((holder, place)) = new.pop() {
            for alias in made_from.get(&holder).into_iter().flatten() {
                if let Some(place) = below(place, &alias.attributes) {
                    self.hold(alias.to, place, &mut new);
                }
            }
        }
    }

    fn hold(
        &mut self,
        holder: Holder<'a>,
        place: &'static str,
        new: &mut Vec<(Holder<'a>, &'static str)>,
    ) {
        let places = self.held.entry(holder).or_default();
        if !places.contains(&place) {
            places.push(place);
            new.push((holder, place));
        }
    }

    /// What `name` may hold where `block` reads it.
    pub(super) fn held(&mut self, name: &'a str, block: Block) -> Held {
        let Some(scope) = self.binder(name, block) else {
            return Held::default();
        };
        let mut places = Vec::new();
        for holder in self.read_from((scope, name)) {
            if holder.0 == MODULE && !self.bound.contains(name) && places.is_empty() {
                return self.free(name);
            }
            places.extend(self.held.get(&holder).into_iter().flatten().copied());
        }
        Held {
            certain: !places.is_empty(),
            places,
        }
    }

    /// Where Python looks for the name `holder` binds: while a class body has not bound a name of
    /// its own yet, the module gives it (`environ = environ`).
    fn read_from(&self, holder: Holder<'a>) -> impl Iterator<Item = Holder<'a>> + use<'a> {
        let (scope, name) = holder;
        let of_class = is_class(self.model, scope);
        std::iter::once(holder).chain(of_class.then_some((MODULE, name)))
    }

    /// Whether `expr` is a name that neither the module nor `block` binds: a builtin, or one of a
    /// star import.
    pub(super) fn is_free(&mut self, expr: &'a Expr, block: Block) -> bool {
        expr.as_name_expr().is_some_and(|name| {
            let name = name.id.as_str();
            self.binder(name, block) == Some(MODULE) && !self.bound.contains(name)
        })
    }

    /// Whether `expr` is the builtin of one of these names.
    pub(super) fn is_builtin(&mut self, expr: &'a Expr, block: Block, among: &[&str]) -> bool {
        let named = |name: &heki_ast::raw_ast::ExprName| among.contains(&name.id.as_str());
        expr.as_name_expr().is_some_and(named) && self.is_free(expr, block)
    }

    /// The block of a lambda or a comprehension that binds `names`.
    pub(super) fn block_inside(&mut self, around: Block, mut names: Vec<&'a str>) -> Block {
        names.sort_unstable();
        self.inner.push(Inner {
            names,
            around: around.inner,
        });
        Block {
            inner: Some(self.inner.len() - 1),
            ..around
        }
    }

    /// [`Self::holder`], `None` for a name that a lambda or a comprehension of the block binds. Found
    /// once per name and block: many reads can stand below many lambdas.
    fn binder(&mut self, name: &'a str, block: Block) -> Option<ScopeId> {
        if let Some(known) = self.binders.get(&(block, name)) {
            return *known;
        }
        let inside = self.binds_inside(name, block);
        let binder = (!inside).then(|| self.holder(name, block).0);
        self.binders.insert((block, name), binder);
        binder
    }

    fn binds_inside(&self, name: &str, block: Block) -> bool {
        std::iter::successors(block.inner.and_then(|i| self.inner.get(i)), |inner| {
            inner.around.and_then(|i| self.inner.get(i))
        })
        .any(|inner| inner.names.binary_search(&name).is_ok())
    }

    /// The scope that binds `name` as `block` reads it, the module when none below it does: as the
    /// model resolved the name, and for a name read only in a lambda by the scopes around it.
    fn holder(&self, name: &'a str, block: Block) -> Holder<'a> {
        let mut sees_class = block.inner.is_none();
        let mut next = self.model.scope(block.scope);
        while let Some(scope) = next.filter(|scope| scope.kind != ScopeKind::Module) {
            let resolved = (scope
                .reads
                .binary_search_by(|(read, _)| read.as_str().cmp(name)))
            .ok()
            .and_then(|i| Some(scope.reads.get(i)?.1));
            let of_module = matches!(
                resolved,
                Some(NameResolution::Global | NameResolution::Builtin)
            );
            if scope.kind != ScopeKind::Class || sees_class {
                if of_module || declares(&scope.global_decls, name) {
                    break;
                }
                let binds = (scope.bindings).binary_search_by(|b| b.name.as_str().cmp(name));
                let binding = binds.ok().and_then(|i| scope.bindings.get(i));
                let seen = binding.is_some_and(|b| !b.in_comprehension);
                if seen && !declares(&scope.nonlocal_decls, name) {
                    return (scope.id, name);
                }
            }
            sees_class = false;
            next = scope.parent.and_then(|parent| self.model.scope(parent));
        }
        (MODULE, name)
    }

    /// What a name the module does not bind may hold: a builtin, or what a star import brings.
    fn free(&mut self, name: &'a str) -> Held {
        if let Some(held) = self.free.get(name) {
            return held.clone();
        }
        let held = match names::leads_to("builtins", name) {
            Some(builtin) => Held {
                places: vec![builtin],
                certain: true,
            },
            None => Held {
                places: (self.stars.iter())
                    .flat_map(|star| match star {
                        Some(module) => names::leads_to(module, name).into_iter().collect(),
                        None => names::spelled(name).collect::<Vec<_>>(),
                    })
                    .collect(),
                certain: false,
            },
        };
        self.free.insert(name, held.clone());
        held
    }
}

fn declares(sorted: &[String], name: &str) -> bool {
    (sorted.binary_search_by(|declared| declared.as_str().cmp(name))).is_ok()
}

/// The place the attributes of `place` lead to, the first one first.
fn below(place: &'static str, attributes: &[&str]) -> Option<&'static str> {
    (attributes.iter()).try_fold(place, |place, attribute| names::leads_to(place, attribute))
}

fn place_of(dotted: &str) -> Option<&'static str> {
    let mut parts = dotted.split('.');
    let root = names::root(parts.next()?)?;
    below(root, &parts.collect::<Vec<_>>())
}

/// What an import binds its name to.
fn imported_place(import: &ModuleImport) -> Option<&'static str> {
    if import.level > 0 {
        return None;
    }
    match &import.module {
        Some(module) => names::leads_to(place_of(module)?, &import.imported_name),
        None if import.has_alias => place_of(&import.imported_name),
        None => place_of(&import.bound_name),
    }
}

/// The names an assignment gives to what another name holds, and the expression it takes that
/// from: `cd = os.chdir`, `a = b = os`.
pub(super) fn given_names(stmt: &Stmt) -> Option<(Vec<&str>, &Expr)> {
    let (targets, value) = match stmt {
        Stmt::Assign(assign) => (&*assign.targets, &*assign.value),
        Stmt::AnnAssign(assign) => {
            let target = std::slice::from_ref(&*assign.target);
            (target, assign.value.as_deref()?)
        }
        _ => return None,
    };
    let mut names = Vec::new();
    let all = targets.iter().all(Expr::is_name_expr);
    targets.iter().for_each(|t| target_names(t, &mut names));
    let (base, ..) = path(value);
    (all && base.is_name_expr()).then_some((names, value))
}

/// The expression `expr` starts from, the attributes it takes of it, the first one first, and the
/// calls of `getattr` that name one of them (`getattr(os, "environ")`).
pub(super) fn path(expr: &Expr) -> (&Expr, Vec<&str>, Vec<&ExprCall>) {
    let (mut base, mut attributes, mut calls) = (expr, Vec::new(), Vec::new());
    loop {
        base = match base {
            Expr::Attribute(attribute) => {
                attributes.push(attribute.attr.as_str());
                &attribute.value
            }
            Expr::Call(call) => match named_attribute(call) {
                Some((object, name)) => {
                    attributes.push(name);
                    calls.push(call);
                    object
                }
                None => break,
            },
            _ => break,
        };
    }
    attributes.reverse();
    (base, attributes, calls)
}

/// The object and the attribute of `getattr(object, "name")`, with or without a default.
fn named_attribute(call: &ExprCall) -> Option<(&Expr, &str)> {
    let called = call.func.as_name_expr()?.id.as_str() == "getattr";
    let (object, name) = match &*call.arguments.args {
        [object, name] | [object, name, _] if called && !object.is_starred_expr() => (object, name),
        _ => return None,
    };
    Some((object, name.as_string_literal_expr()?.value.to_str()))
}

/// Collects the aliases of the statements that run.
struct Aliases<'h, 'a> {
    holders: &'h Holders<'a>,
    bodies: &'h FunctionBodies,
    scope: ScopeId,
    found: Vec<Alias<'a>>,
}

impl<'a> Aliases<'_, 'a> {
    /// `value`, evaluated in `scope`, becomes what each of `to` holds.
    fn alias(&mut self, value: &'a Expr, scope: ScopeId, to: impl IntoIterator<Item = Holder<'a>>) {
        let (base, attributes, _) = path(value);
        if let Expr::Name(base) = base {
            let read = (self.holders).holder(base.id.as_str(), Block::body(scope));
            for to in to {
                let from = self.holders.read_from(read);
                self.found.extend(from.map(|from| Alias {
                    from,
                    attributes: attributes.clone(),
                    to,
                }));
            }
        }
    }
}

impl<'a> StatementVisitor<'a> for Aliases<'_, 'a> {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        let start = stmt.start().to_u32();
        let model = self.holders.model;
        if model.in_type_checking(start) || model.in_main_guard(start) {
            return;
        }
        let around = self.scope;
        match stmt {
            Stmt::FunctionDef(def) => {
                let body = self.bodies.at(start).unwrap_or(around);
                for parameter in def.parameters.iter_non_variadic_params() {
                    let to = (body, parameter.name().as_str());
                    (parameter.default.iter()).for_each(|value| self.alias(value, around, [to]));
                }
                self.scope = body;
            }
            Stmt::ClassDef(class) => self.scope = class_scope(model, class.start().to_u32()),
            _ => {}
        }
        if let Some((names, value)) = given_names(stmt) {
            let holders = self.holders;
            let holder = |name| holders.holder(name, Block::body(around));
            self.alias(value, around, names.into_iter().map(holder));
        }
        walk_stmt(self, stmt);
        self.scope = around;
    }
}

/// The class whose statement starts at `start`: they are numbered as they follow one another.
pub(super) fn class_at(model: &SemanticModel, start: u32) -> Option<&crate::ClassInfo> {
    let i = (model.classes).binary_search_by_key(&start, |class| class.span.start);
    model.classes.get(i.ok()?)
}

pub(super) fn is_class(model: &SemanticModel, scope: ScopeId) -> bool {
    (model.scope(scope)).is_some_and(|scope| scope.kind == ScopeKind::Class)
}

fn class_scope(model: &SemanticModel, start: u32) -> ScopeId {
    class_at(model, start).map_or(MODULE, |class| class.scope)
}
