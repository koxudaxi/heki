//! Which names of a module hold a module, class or function of [`super::names`], and where.

use super::names;
use crate::mangling::{is_private, mangle};
use crate::top_level::target_names;
use crate::walk::FunctionBodies;
use crate::{Binding, ModuleImport, NameResolution, Scope, ScopeId, ScopeKind, SemanticModel};
use heki_ast::Ranged;
use heki_ast::raw_ast::statement_visitor::{StatementVisitor, walk_stmt};
use heki_ast::raw_ast::{Expr, ExprCall, Stmt};
use rustc_hash::{FxHashMap, FxHashSet};
use std::rc::Rc;

const MODULE: ScopeId = ScopeId(0);

const GETATTR: &str = "builtins.getattr";

/// How often the assignments are read: one pass finds `read = getattr`, and the next what
/// `env = read(os, "environ")` holds. What a longer chain of such names holds is not known.
const PASSES: usize = 3;

/// Stands among the attributes of an [`Alias`] for an item, which no name of [`super::names`] is.
const ITEM: &str = "[]";

/// A name in the scope that binds it, as the model spells it.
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

/// What a name holds that other code reaches through a module.
#[derive(Clone, Copy, Default)]
pub(super) struct Shared {
    /// The module binds the name. Otherwise only a star import may, or a function gives the name to
    /// what may be a number as well.
    pub(super) certain: bool,
    /// A list, a mapping or a set that the module makes.
    pub(super) container: bool,
    /// A method that changes such an object: `push = ROWS.append`.
    pub(super) change: bool,
}

/// An assignment, or the default of a parameter, that gives a name to what another name, or an
/// attribute of it, holds.
struct Alias<'a> {
    from: Holder<'a>,
    attributes: Rc<[&'a str]>,
    to: Holder<'a>,
}

pub(super) struct Holders<'a> {
    model: &'a SemanticModel,
    held: FxHashMap<Holder<'a>, Vec<&'static str>>,
    /// The names the module's namespace binds, from its body or by `global`, each with whether code
    /// that runs is the first to bind it. If not, the name may still be a builtin or one of a star
    /// import.
    bound: FxHashMap<&'a str, bool>,
    /// The modules whose names a star import binds: a place of [`super::names`], `None` for any
    /// other module. Each once.
    stars: FxHashSet<Option<&'static str>>,
    /// What the names hold that the module does not bind, as far as asked.
    free: FxHashMap<&'a str, Held>,
    /// Which name each one asked for is, by block ([`Self::binder`]).
    binders: FxHashMap<(Block, &'a str), Option<Holder<'a>>>,
    inner: Vec<Inner<'a>>,
    /// What the imports bind, each as often as it is imported.
    pub(super) imported: Vec<&'static str>,
    /// The starts of the assignments whose value is followed under its new names.
    followed: FxHashSet<u32>,
}

impl<'a> Holders<'a> {
    pub(super) fn of(model: &'a SemanticModel, bodies: &FunctionBodies, suite: &'a [Stmt]) -> Self {
        let live = |at: u32| !model.in_type_checking(at) && !model.in_main_guard(at);
        let mut bound = FxHashMap::default();
        for scope in &model.scopes {
            let of_module = |name: &str| scope.id == MODULE || declares(&scope.global_decls, name);
            let seen = scope.bindings.iter().filter(|b| !b.in_comprehension);
            for binding in seen.filter(|b| of_module(&b.name)) {
                *bound.entry(&*binding.name).or_default() |= live(binding.span.start);
            }
        }
        let mut holders = Self {
            model,
            held: FxHashMap::default(),
            bound,
            stars: (model.star_imports.iter())
                .filter(|star| live(star.span.start))
                .map(|star| place_of(star.module.as_deref().filter(|_| star.level == 0)?))
                .collect(),
            free: FxHashMap::default(),
            binders: FxHashMap::default(),
            inner: Vec::new(),
            imported: Vec::new(),
            followed: FxHashSet::default(),
        };
        let mut new = Vec::new();
        for import in model.imports.iter().filter(|i| live(i.span.start)) {
            let place = imported_place(import);
            let holder = holders.holder(&import.bound_name, Block::body(import.scope));
            for place in place.into_iter().chain([names::OBJECT]) {
                (holder.into_iter()).for_each(|holder| holders.hold(holder, place, &mut new));
            }
            holders.imported.extend(place);
        }
        for _ in 0..PASSES {
            let mut found = Aliases {
                holders: &mut holders,
                bodies,
                scope: MODULE,
                found: Vec::new(),
                containers: Vec::new(),
            };
            found.visit_body(suite);
            let (aliases, containers) = (found.found, found.containers);
            for holder in containers {
                holders.hold(holder, names::CONTAINER, &mut new);
            }
            let known = holders.names_of_getattr();
            holders.follow(&aliases, new);
            if holders.names_of_getattr() == known {
                break;
            }
            let held = holders.held.iter();
            new = held
                .flat_map(|(holder, places)| places.iter().map(|place| (*holder, *place)))
                .collect();
        }
        holders
    }

    fn names_of_getattr(&self) -> usize {
        let is_getattr = |places: &&Vec<&str>| places.contains(&GETATTR);
        self.held.values().filter(is_getattr).count()
    }

    /// Gives each alias what the name it is made from holds, once per name and place.
    fn follow(&mut self, aliases: &[Alias<'a>], mut new: Vec<(Holder<'a>, &'static str)>) {
        let mut made_from: FxHashMap<Holder<'a>, Vec<&Alias<'a>>> = FxHashMap::default();
        for alias in aliases {
            made_from.entry(alias.from).or_default().push(alias);
            let (scope, name) = alias.from;
            if scope == MODULE && self.of_module(name).is_some() {
                let part = below(names::OBJECT, &alias.attributes);
                (part.into_iter()).for_each(|part| self.hold(alias.to, part, &mut new));
            }
            if scope == MODULE && !self.binds(name) {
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
        let Some(binder) = self.binder(name, block) else {
            return Held::default();
        };
        let mut places = Vec::new();
        for holder in self.read_from(binder) {
            let known = self.held.get(&holder).into_iter().flatten().copied();
            places.extend(known.filter(|place| !is_state(place)));
            if holder.0 == MODULE && !self.binds(holder.1) && places.is_empty() {
                return self.free(holder.1);
            }
        }
        Held {
            certain: !places.is_empty(),
            places,
        }
    }

    /// Whether other code reaches what `name` holds where `block` reads it.
    pub(super) fn shared(&mut self, name: &'a str, block: Block) -> Option<Shared> {
        let mut found = None;
        let binder = self.binder(name, block)?;
        for holder in self.read_from(binder) {
            let held = self.held.get(&holder).map_or(&[][..], Vec::as_slice);
            let of_module = (holder.0 == MODULE).then(|| self.of_module(holder.1));
            let named = held.iter().any(|place| is_state(place));
            if let Some(certain) = of_module.flatten().or(named.then_some(false)) {
                found = found.or(Some(Shared {
                    certain,
                    container: held.contains(&names::CONTAINER),
                    change: held.contains(&names::CHANGE),
                }));
            }
        }
        found
    }

    /// Whether the module binds `name`, `Some(false)` if only a star import may.
    fn of_module(&self, name: &str) -> Option<bool> {
        let bound = self.bound.contains_key(name);
        (bound || !self.stars.is_empty()).then_some(bound)
    }

    /// Whether the module gives `name` a value of its own wherever it is read.
    fn binds(&self, name: &str) -> bool {
        self.bound.get(name).is_some_and(|live| *live)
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
        let binder = (expr.as_name_expr()).and_then(|name| self.binder(&name.id, block));
        binder.is_some_and(|(scope, name)| scope == MODULE && !self.bound.contains_key(name))
    }

    /// Whether the value of the assignment that starts at `start` is followed under its new names.
    pub(super) fn follows(&self, start: u32) -> bool {
        self.followed.contains(&start)
    }

    /// The expression `expr` starts from, the attributes it takes of it, the first one first, and
    /// the calls of `getattr` that name one of them (`getattr(os, "environ")`).
    pub(super) fn path(
        &mut self,
        expr: &'a Expr,
        block: Block,
    ) -> (&'a Expr, Vec<&'a str>, Vec<&'a ExprCall>) {
        let (mut base, mut attributes, mut calls) = (expr, Vec::new(), Vec::new());
        loop {
            base = match base {
                Expr::Attribute(attribute) => {
                    attributes.push(attribute.attr.as_str());
                    &attribute.value
                }
                Expr::Call(call) => match named_attribute(call) {
                    Some((object, name)) if self.is_getattr(&call.func, block) => {
                        attributes.push(name);
                        calls.push(call);
                        object
                    }
                    _ => break,
                },
                _ => break,
            };
        }
        attributes.reverse();
        (base, attributes, calls)
    }

    /// Whether `callee` is the builtin `getattr` and nothing else, whatever its name is here.
    fn is_getattr(&mut self, callee: &'a Expr, block: Block) -> bool {
        let is = |place| place == Some(GETATTR);
        let (certain, places) = self.places(callee, block);
        certain && places.into_iter().all(is)
    }

    /// Whether `callee` may be one of these places, whatever its name is here.
    pub(super) fn may_be(&mut self, callee: &'a Expr, block: Block, among: &[&str]) -> bool {
        let is = |place: Option<&str>| place.is_some_and(|place| among.contains(&place));
        self.places(callee, block).1.into_iter().any(is)
    }

    /// What `callee` may be, `None` for what is no place of [`super::names`], and whether that is
    /// certain ([`Held`]).
    fn places(&mut self, callee: &'a Expr, block: Block) -> (bool, Vec<Option<&'static str>>) {
        let (mut base, mut attributes) = (callee, Vec::new());
        while let Expr::Attribute(attribute) = base {
            attributes.push(attribute.attr.as_str());
            base = &attribute.value;
        }
        attributes.reverse();
        let held = (base.as_name_expr()).map(|name| self.held(&name.id, block));
        let held = held.unwrap_or_default();
        let places = (held.places.into_iter()).map(|place| below(place, &attributes));
        (held.certain, places.collect())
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

    /// [`Self::holder`], `None` as well for a name that a lambda or a comprehension of the block
    /// binds. Found once per name and block: many reads can stand below many lambdas.
    fn binder(&mut self, name: &'a str, block: Block) -> Option<Holder<'a>> {
        if let Some(known) = self.binders.get(&(block, name)) {
            return *known;
        }
        let inside = self.binds_inside(name, block);
        let binder = (!inside).then(|| self.holder(name, block)).flatten();
        self.binders.insert((block, name), binder);
        binder
    }

    fn binds_inside(&self, name: &str, block: Block) -> bool {
        std::iter::successors(block.inner.and_then(|i| self.inner.get(i)), |inner| {
            inner.around.and_then(|i| self.inner.get(i))
        })
        .any(|inner| inner.names.binary_search(&name).is_ok())
    }

    /// `name` as the model spells it where `scope` reads it: Python mangles a private name inside a
    /// class. `None` when nothing binds the name it makes of it.
    fn spelled(&self, name: &'a str, scope: ScopeId) -> Option<&'a str> {
        if !is_private(name) {
            return Some(name);
        }
        let around = || {
            std::iter::successors(self.model.scope(scope), |scope| {
                self.model.scope(scope.parent?)
            })
        };
        let Some(class) = around().find(|scope| scope.kind == ScopeKind::Class) else {
            return Some(name);
        };
        let mangled = mangle(&class.name, name);
        let bound = around().find_map(|scope| Some(&*binding(scope, &mangled)?.name));
        bound.or_else(|| Some(*self.bound.get_key_value(&*mangled)?.0))
    }

    /// The scope that binds `name` as `block` reads it, the module when none below it does: as the
    /// model resolved the name, and for a name read only in a lambda by the scopes around it.
    fn holder(&self, name: &'a str, block: Block) -> Option<Holder<'a>> {
        let name = self.spelled(name, block.scope)?;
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
                let seen = binding(scope, name).is_some_and(|b| !b.in_comprehension);
                if seen && !declares(&scope.nonlocal_decls, name) {
                    return Some((scope.id, name));
                }
            }
            sees_class = false;
            next = scope.parent.and_then(|parent| self.model.scope(parent));
        }
        Some((MODULE, name))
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

pub(super) fn binding<'a>(scope: &'a Scope, name: &str) -> Option<&'a Binding> {
    let i = (scope.bindings).binary_search_by(|binding| binding.name.as_str().cmp(name));
    scope.bindings.get(i.ok()?)
}

fn declares(sorted: &[String], name: &str) -> bool {
    (sorted.binary_search_by(|declared| declared.as_str().cmp(name))).is_ok()
}

/// Whether `place` is no name of [`super::names::NAMES`], but tells of an object of a module.
fn is_state(place: &str) -> bool {
    matches!(place, names::OBJECT | names::CONTAINER | names::CHANGE)
}

/// The place the attributes of `place` lead to, the first one first.
fn below(place: &'static str, attributes: &[&str]) -> Option<&'static str> {
    if matches!(place, names::OBJECT | names::CONTAINER) {
        return Some(match attributes.last() {
            None => place,
            Some(last) if names::CHANGES.contains(last) => names::CHANGE,
            Some(_) => names::OBJECT,
        });
    }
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

/// The targets of an assignment that are all names, and the value they get: `a = b = os.chdir`.
fn named_values(stmt: &Stmt) -> Option<(&[Expr], &Expr)> {
    let (targets, value) = match stmt {
        Stmt::Assign(assign) => (&*assign.targets, &*assign.value),
        Stmt::AnnAssign(assign) => {
            let target = std::slice::from_ref(&*assign.target);
            (target, assign.value.as_deref()?)
        }
        _ => return None,
    };
    (targets.iter().all(Expr::is_name_expr)).then_some((targets, value))
}

/// The object and the attribute that `call` takes if it calls `getattr`: `getattr(object, "name")`,
/// with or without a default.
fn named_attribute(call: &ExprCall) -> Option<(&Expr, &str)> {
    let (object, name) = match &*call.arguments.args {
        [object, name] | [object, name, _] if !object.is_starred_expr() => (object, name),
        _ => return None,
    };
    Some((object, name.as_string_literal_expr()?.value.to_str()))
}

/// Whether `value` is a new list, mapping or set.
fn makes_container(value: &Expr) -> bool {
    let callee = match value {
        Expr::List(_) | Expr::Dict(_) | Expr::Set(_) => return true,
        Expr::ListComp(_) | Expr::DictComp(_) | Expr::SetComp(_) => return true,
        Expr::Call(call) => &*call.func,
        _ => return false,
    };
    let name = match callee {
        Expr::Name(name) => name.id.as_str(),
        Expr::Attribute(attribute) => attribute.attr.as_str(),
        _ => return false,
    };
    names::MAKERS.contains(&name)
}

/// Collects the aliases of the statements that run.
struct Aliases<'h, 'a> {
    holders: &'h mut Holders<'a>,
    bodies: &'h FunctionBodies,
    scope: ScopeId,
    found: Vec<Alias<'a>>,
    /// The names of the module that get a list, a mapping or a set made there.
    containers: Vec<Holder<'a>>,
}

impl<'a> Aliases<'_, 'a> {
    /// `value`, evaluated in `scope`, becomes what the names `to` of the scope `of` hold. Whether it
    /// can be followed.
    fn alias(
        &mut self,
        value: &'a Expr,
        scope: ScopeId,
        to: impl Iterator<Item = &'a str>,
        of: ScopeId,
        item: bool,
    ) -> bool {
        let (mut base, mut attributes, _) = self.holders.path(value, Block::body(scope));
        let whole = base.is_name_expr();
        let last = attributes.last().copied().filter(|_| !whole);
        while let Expr::Subscript(item) = base {
            (base, attributes, _) = self.holders.path(&item.value, Block::body(scope));
            attributes.push(ITEM);
        }
        attributes.extend(last);
        if item {
            attributes.push(ITEM);
        }
        let Expr::Name(base) = base else {
            return false;
        };
        let attributes: Rc<[&str]> = attributes.into();
        let read = self.holders.holder(&base.id, Block::body(scope));
        let to = to.filter_map(|name| self.holders.holder(name, Block::body(of)));
        for (to, read) in to.flat_map(|to| read.map(|read| (to, read))) {
            let from = self.holders.read_from(read);
            self.found.extend(from.map(|from| Alias {
                from,
                attributes: attributes.clone(),
                to,
            }));
        }
        whole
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
                    let name = parameter.name().as_str();
                    if let Some(value) = &parameter.default {
                        self.alias(value, around, std::iter::once(name), body, false);
                    }
                }
                self.scope = body;
            }
            Stmt::ClassDef(class) => self.scope = class_scope(model, class.start().to_u32()),
            _ => {}
        }
        if let Some((targets, value)) = named_values(stmt) {
            let names = (targets.iter()).filter_map(|target| Some(&*target.as_name_expr()?.id));
            if self.alias(value, around, names.clone(), around, false) {
                self.holders.followed.insert(start);
            } else if around == MODULE && makes_container(value) {
                self.containers.extend(names.map(|name| (MODULE, name)));
            }
        }
        if let Stmt::For(each) = stmt {
            let mut names = Vec::new();
            target_names(&each.target, &mut names);
            let over = match &*each.iter {
                // `CACHE.values()`
                Expr::Call(call) if call.arguments.is_empty() => &*call.func,
                iter => iter,
            };
            self.alias(over, around, names.into_iter(), around, true);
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
