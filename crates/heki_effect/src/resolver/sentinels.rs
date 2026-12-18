//! The `object()` sentinels of a module, the attributes its classes bind to one, and the classes
//! it registers with `copyreg`: what `copy.deepcopy` does to an instance holding a sentinel
//! ([`super::ProjectDecls::held_sentinels`], [`super::ProjectDecls::copy_of`]). Also the classes
//! it registers with an ABC ([`super::ProjectDecls::implementers`]).

use super::{
    ModuleDecls, NamedAttr, PartialAttr, PassedFlag, TakenRead, const_literal, dataclass_args,
    is_summarized_function, keyword_bool, literal_value, qualifiers,
};
use crate::ModuleInput;
use crate::types::{Getter, HeldKeywords, Ty};

use heki_ast::Span;
use heki_ir::walk::FnShape;
use heki_ir::{
    BlockId, FunctionId, GlobalStores, InstKind, IrFunction, LastBindings, ModuleIr, VarId,
};
use heki_semantic::{NameResolution, ScopeKind};
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::{BTreeMap, BTreeSet};

/// [`ModuleDecls::object_sentinels`]: the module body's names stored once, outside a loop, from a
/// call of the builtin `object` with no argument (through copies). Only such an object is one
/// that `copy.deepcopy` replaces: a PEP 661 `sentinel(...)`, like any other value, is none.
pub(super) fn object_sentinels(input: &ModuleInput<'_>, decls: &ModuleDecls) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    if input.ir.constants.dynamic || input.ir.has_star_import || !builtin_object(input, decls) {
        return out;
    }
    let module_stores = GlobalStores::of(&input.ir.functions);
    object_calls(input.ir, |name, _| {
        if module_stores.once(name) && !decls.imports.contains_key(name) {
            out.insert(name.to_owned());
        }
    });
    out
}

/// The `object()` calls the module body stores in globals outside a loop, by name, that a call
/// `sentinel(...)` (PEP 661) can replace where the module reads `sentinel` as the builtin
/// ([`ModuleDecls::reads_builtin`]). The module's [`ModuleDecls::object_sentinels`] are among
/// the names.
pub fn object_sentinel_calls(ir: &ModuleIr) -> FxHashMap<String, Span> {
    let mut out = FxHashMap::default();
    object_calls(ir, |name, call| {
        out.insert(name.to_owned(), call);
    });
    out
}

/// Each store, outside a loop of the module body, of the result of a call `object()` in a global:
/// the name and the call (through copies). Whether `object` is the builtin is for the caller.
fn object_calls(ir: &ModuleIr, mut each: impl FnMut(&str, Span)) {
    for f in ir.functions.iter().filter(|f| f.is_module_body) {
        let shape = FnShape::new(f);
        for b in f.blocks.iter().filter(|b| shape.loop_depth(b.id) == 0) {
            for inst in &b.insts {
                let InstKind::StoreGlobal { name, value } = &inst.kind else {
                    continue;
                };
                if let Some(call) = object_call(&shape, *value) {
                    each(name, call);
                }
            }
        }
    }
}

/// Whether the module reads `object` as the builtin: its module scope reads it so, and the module
/// binds no global of that name.
fn builtin_object(input: &ModuleInput<'_>, decls: &ModuleDecls) -> bool {
    let read_as_builtin = input
        .semantic
        .scopes
        .iter()
        .filter(|sc| sc.kind == ScopeKind::Module)
        .flat_map(|sc| &sc.reads)
        .any(|(name, how)| name == "object" && *how == NameResolution::Builtin);
    read_as_builtin
        && !decls.imports.contains_key("object")
        && !decls.classes.contains_key("object")
        && !decls.functions.contains_key("object")
        && !decls.unknown_globals.contains("object")
}

/// The call `object()` whose result `value` is: a call, with no argument, of the global name
/// `object`.
fn object_call(shape: &FnShape<'_>, value: VarId) -> Option<Span> {
    let call = shape.inst(shape.copy_root(value))?;
    let InstKind::Call {
        callee_var: Some(callee),
        args,
        kwargs,
        star_from: None,
        ..
    } = &call.kind
    else {
        return None;
    };
    let of_object = matches!(
        shape.inst(shape.copy_root(*callee)).map(|i| &i.kind),
        Some(InstKind::LoadGlobal { name, .. }) if name == "object"
    );
    (args.is_empty() && kwargs.is_empty() && of_object).then_some(call.span)
}

/// The fqn of the module-level name that may be an `object()` sentinel which `value` holds: one
/// of the module's own sentinels, a name an import binds (and nothing in the module binds again),
/// or an attribute of such a name (`sentinels.MISSING`). Whether it is a sentinel is for its own
/// module to say. A class or function the module binds again (`stores`) is none: what the name
/// holds depends on when it is read.
pub(super) fn named_value(
    shape: &FnShape<'_>,
    value: VarId,
    decls: &ModuleDecls,
    stores: &GlobalStores<'_>,
) -> Option<String> {
    if let Some(name) = module_read(shape, value) {
        let own = if decls.classes.contains_key(name) || decls.functions.contains_key(name) {
            stores.once(name)
        } else {
            decls.object_sentinels.contains(name) || decls.aliases.contains_key(name)
        };
        if own && !decls.imports.contains_key(name) {
            return Some(format!("{}.{name}", decls.module_name));
        }
        return decls.fixed_import(name).cloned();
    }
    match shape.inst(shape.copy_root(value)).map(|i| &i.kind) {
        Some(InstKind::AttrLoad { obj, attr, .. }) => Some(format!(
            "{}.{attr}",
            decls.fixed_import(module_read(shape, *obj)?)?
        )),
        _ => None,
    }
}

/// The module-level name `var` reads: a global, or in a class body a name the body binds but
/// has not bound on the way to the read, or deleted (`copy = staticmethod(partial(copy))`).
/// A class body looks such a name up in the module's globals, then the builtins, never in an
/// enclosing function. In a function body the same read is of an unbound local.
pub(super) fn module_read<'s>(shape: &FnShape<'s>, var: VarId) -> Option<&'s str> {
    match shape.inst(shape.copy_root(var)).map(|i| &i.kind) {
        Some(InstKind::LoadGlobal { name, .. }) => Some(name.as_str()),
        Some(InstKind::LoadName { name, .. }) if shape.f.is_class_body => Some(name.as_str()),
        _ => None,
    }
}

/// [`super::ClassDecl::named_attrs`] of the module's classes: what their bodies bind and
/// annotate, and what their methods store on `self` (a name, or a parameter whose default is
/// one), among the names that may be sentinels.
pub(super) fn named_attrs(input: &ModuleInput<'_>, decls: &mut ModuleDecls) {
    let mut found: Vec<(String, String, NamedAttr)> = Vec::new();
    let mut defaults: FxHashMap<FunctionId, Vec<(VarId, String)>> = FxHashMap::default();
    let constants = &input.ir.constants;
    let staticmethod_trusted = !constants.dynamic && !constants.shadowed.contains("staticmethod");
    let stores = GlobalStores::of(&input.ir.functions);
    for body in input.ir.functions.iter().filter(|f| f.is_class_body) {
        class_body_names(body, decls, &stores, staticmethod_trusted, &mut found);
        method_defaults(input, body, decls, &stores, &mut defaults);
    }
    // The methods of the module's classes that run on an instance, with their receiver.
    let methods = input.ir.functions.iter().filter_map(|f| {
        let owner = f.owner_class_qualname.as_ref()?;
        let receiver = f.params.first().filter(|p| !p.is_vararg && !p.kw_only)?;
        let bound = !f.is_class_body
            && is_summarized_function(f)
            && !f.has_decorator(&["staticmethod", "classmethod"], heki_ast::Branches::Any);
        bound.then_some((f, owner, receiver.var))
    });
    for (f, owner, receiver) in methods {
        let shape = FnShape::new(f);
        let defaulted = defaults.get(&f.id).map_or(&[][..], Vec::as_slice);
        let attr_stores = f
            .blocks
            .iter()
            .flat_map(|b| &b.insts)
            .filter_map(|i| match &i.kind {
                InstKind::AttrStore { obj, attr, value } if shape.copy_root(*obj) == receiver => {
                    Some((attr, *value))
                }
                _ => None,
            });
        for (attr, value) in attr_stores {
            let root = shape.copy_root(value);
            let name = named_value(&shape, value, decls, &stores).or_else(|| {
                defaulted
                    .iter()
                    .find_map(|(param, name)| (*param == root).then(|| name.clone()))
            });
            if let Some(name) = name {
                let held = NamedAttr {
                    held: BTreeSet::from([name]),
                    ..NamedAttr::default()
                };
                found.push((owner.clone(), attr.clone(), held));
            }
        }
    }
    // The semantic model declares every class the IR has (one AST).
    for (class, attr, named) in found {
        if let Some(c) = decls.classes.get_mut(&class) {
            c.named_attrs.entry(attr).or_default().join(named);
        }
    }
}

/// [`super::SparseDecls::taken_reads`]: the members the module's code reads off an object it
/// names ([`named_path`]) to run them on an object of its choice, each with the class whose
/// instances then run it as `self` ([`TakenRead::binder`]):
/// - a read in a class body (`export = Store.export`, `dump = pkg.store.Store.export`), for that
///   class;
/// - a read stored on an object (`Live.export = Store.export`, also by `setattr`), for the class
///   object the store names, or any object;
/// - a read handed to `types.MethodType` or `functools.partial`, for any object;
/// - a call of a member read off a named object with the `self` of the method making it first
///   (`Store.export(self)`), for that method's class.
pub(super) fn taken_reads(input: &ModuleInput<'_>, decls: &ModuleDecls) -> Box<[TakenRead]> {
    let module = &decls.module_name;
    let imports = super::import_statement_targets(input);
    let mut out = Vec::new();
    for f in &input.ir.functions {
        let shape = FnShape::new(f);
        let path = |v: VarId| named_path(input, (&shape, &imports), decls, v);
        let read = |v: VarId| match shape.inst(shape.copy_root(v)).map(|i| &i.kind) {
            Some(InstKind::AttrLoad { obj, attr, .. }) => Some((path(*obj)?, attr.clone())),
            _ => None,
        };
        // The class of the instance the method gets first, with the variables holding it.
        let receiver = f.owner_class_qualname.as_ref().filter(|_| {
            !f.is_class_body
                && is_summarized_function(f)
                && !f.has_decorator(&["staticmethod", "classmethod"], heki_ast::Branches::Any)
        });
        let selfs = (receiver.zip(f.params.first())).map(|(_, p)| super::self_aliases(f, p.var));
        let is_self = |v: &VarId| {
            selfs
                .as_ref()
                .is_some_and(|s| s.contains(&shape.copy_root(*v)))
        };
        // A member read (`Store.export`), and whether a builtin `staticmethod` or `classmethod`
        // wraps it, which hands it whatever the call passes first, or the class.
        let taken = |v: VarId| match &shape.inst(shape.copy_root(v))?.kind {
            InstKind::Call { callee, args, .. }
                if matches!(&**callee, "staticmethod" | "classmethod") && !decls.binds(callee) =>
            {
                read(*args.first()?).map(|(holder, name)| (holder, name, true))
            }
            _ => read(v).map(|(holder, name)| (holder, name, false)),
        };
        // The class of the object `v` holds where the code says it: the method's own `self`, an
        // instance it constructs by a name (`Store()`, `pkg.Store()`), or a parameter annotated
        // with one class (also `Optional`, quoted).
        let class_of = |v: VarId| {
            let root = shape.copy_root(v);
            if is_self(&root) {
                return receiver.map(|owner| format!("{module}.{owner}"));
            }
            match shape.inst(root).map(|i| &i.kind) {
                Some(InstKind::Call {
                    callee_var: Some(callee),
                    ..
                }) => path(*callee),
                Some(InstKind::MethodCall { recv, method, .. }) => {
                    Some(format!("{}.{method}", path(*recv)?))
                }
                _ => {
                    let param = f.params.iter().find(|p| p.var == root)?;
                    let annotation = param.annotation.as_deref()?;
                    match decls.resolve_signature_ty(f, annotation)? {
                        Ty::Inst(o) => Some(o.class),
                        _ => None,
                    }
                }
            }
        };
        // A call of one of [`BINDERS`] (spelled by its name or an import of it, then by what it
        // resolves to) with a member read first, and the class of the receiver it binds.
        let bound = |text: &str, callee: &dyn Fn() -> Option<String>, args: &[VarId]| {
            let last = text.rsplit('.').next().unwrap_or(text);
            let named = (BINDERS.iter())
                .any(|b| b.rsplit_once('.').is_some_and(|(_, n)| n == last))
                || (decls.imports.get(text)).is_some_and(|t| BINDERS.contains(&t.as_str()));
            let binds = named && callee().is_some_and(|c| BINDERS.contains(&c.as_str()));
            let (holder, name) = binds.then(|| read(*args.first()?)).flatten()?;
            Some((holder, name, args.get(1).and_then(|r| class_of(*r))))
        };
        // A class body binds a name to what a statement gives it.
        let binds_name = |dst: Option<VarId>| {
            let name = dst.and_then(|d| f.var_name(d));
            f.is_class_body && name.is_some_and(|n| !n.starts_with('.'))
        };
        for inst in f.blocks.iter().flat_map(|b| &b.insts) {
            let found = match &inst.kind {
                InstKind::MethodCall {
                    recv, method, args, ..
                } if args.first().is_some_and(is_self) => {
                    let binder = receiver.map(|owner| format!("{module}.{owner}"));
                    path(*recv).map(|holder| (holder, method.clone(), binder))
                }
                kind if binds_name(kind.dst()) => {
                    let class = || format!("{module}.{}", f.qualname);
                    (kind.dst().and_then(taken))
                        .map(|(holder, name, wrapped)| (holder, name, (!wrapped).then(class)))
                }
                InstKind::AttrStore { obj, value, .. } => taken(*value)
                    .map(|(holder, name, wrapped)| (holder, name, path(*obj).filter(|_| !wrapped))),
                InstKind::Call {
                    callee: text, args, ..
                } if &**text == "setattr" && args.len() == 3 && !decls.binds("setattr") => {
                    taken(args[2]).map(|(holder, name, wrapped)| {
                        (holder, name, path(args[0]).filter(|_| !wrapped))
                    })
                }
                InstKind::Call {
                    callee_var: Some(callee),
                    callee: text,
                    args,
                    ..
                } => bound(text, &|| path(*callee), args),
                InstKind::MethodCall {
                    recv, method, args, ..
                } => bound(method, &|| Some(format!("{}.{method}", path(*recv)?)), args),
                _ => None,
            };
            // A binding under `if TYPE_CHECKING:` never runs.
            let runs = || !input.semantic.in_type_checking(inst.span.start);
            if let Some((holder, name, binder)) = found.filter(|_| runs()) {
                out.push(TakenRead {
                    holder,
                    name,
                    binder,
                });
            }
        }
    }
    out.sort();
    out.dedup();
    out.into()
}

/// The calls whose first argument they bind to a receiver of the caller's choice
/// ([`taken_reads`]).
const BINDERS: [&str; 2] = ["types.MethodType", "functools.partial"];

/// The object `var` of the function `shape` holds by a name the module reads (through copies,
/// [`super::module_read`] with the targets of the module's imports): by the fqn of its import or
/// of the module's own binding, or a dotted path below one (`pkg.store.Store`), or a class the
/// module body defines, read there.
fn named_path(
    input: &ModuleInput<'_>,
    (shape, imports): (&FnShape<'_>, &FxHashMap<Span, String>),
    decls: &ModuleDecls,
    var: VarId,
) -> Option<String> {
    match super::module_read(shape, imports, var) {
        Some(super::ModuleRead::Name(text)) => return decls.resolve_dotted(&text, false),
        Some(super::ModuleRead::Imported(fqn)) => return Some(fqn),
        None => {}
    }
    match &shape.inst(shape.copy_root(var))?.kind {
        InstKind::MakeClosure {
            func_id: Some(id), ..
        } => {
            let class = input.ir.function(*id);
            (class.is_class_body).then(|| format!("{}.{}", decls.module_name, class.qualname))
        }
        _ => None,
    }
}

impl NamedAttr {
    /// Whether the class body binds the attribute to named objects, which a read of it on the
    /// class or an instance finds ([`super::ProjectDecls::class_aliases`]): one name, names on
    /// different paths, a `functools.partial` object or a getter object, and no field.
    pub(super) fn names_objects(&self) -> bool {
        let binds = self.body.is_some()
            || !self.body_paths.is_empty()
            || self.body_partial.is_some()
            || self.body_getter.is_some();
        binds && !self.annotated
    }

    /// Add what `other`, found after it for the same attribute, says: the class body's binding
    /// found first stays, and the flags and the names held add up.
    fn join(&mut self, other: NamedAttr) {
        if self.body.is_none() && other.body.is_some() {
            self.body_static = other.body_static;
        }
        self.body = self.body.take().or(other.body);
        if self.body_paths.is_empty() {
            self.body_paths = other.body_paths;
            self.body_defined = other.body_defined;
        }
        self.body_partial = self.body_partial.take().or(other.body_partial);
        self.body_call = self.body_call.take().or(other.body_call);
        self.body_getter = self.body_getter.take().or(other.body_getter);
        self.body_method = self.body_method.take().or(other.body_method);
        self.body_member = self.body_member.take().or(other.body_member);
        self.annotated |= other.annotated;
        self.validates_default |= other.validates_default;
        self.held.extend(other.held);
    }
}

/// The parameters of the methods a class body defines whose default is a name that may be a
/// sentinel (`def __init__(self, default=MISSING)`), by method. A `def` in a class body hands
/// its function object the defaults first, in the order of the parameters that have one (a
/// class body has no cells of its own to hand over before them).
fn method_defaults(
    input: &ModuleInput<'_>,
    body: &IrFunction,
    decls: &ModuleDecls,
    stores: &GlobalStores<'_>,
    out: &mut FxHashMap<FunctionId, Vec<(VarId, String)>>,
) {
    let mut shape = None;
    for inst in body.blocks.iter().flat_map(|b| &b.insts) {
        let InstKind::MakeClosure {
            func_id: Some(id),
            captured,
            ..
        } = &inst.kind
        else {
            continue;
        };
        let method = input.ir.function(*id);
        let defaulted = method
            .params
            .iter()
            .filter(|p| p.has_default && !p.is_vararg && !p.is_kwarg);
        let shape = shape.get_or_insert_with(|| FnShape::new(body));
        let named: Vec<(VarId, String)> = defaulted
            .zip(captured)
            .filter(|(p, _)| p.default.is_none())
            .filter_map(|(p, value)| Some((p.var, named_value(shape, *value, decls, stores)?)))
            .collect();
        if !named.is_empty() {
            out.insert(*id, named);
        }
    }
}

/// How a class body binds a name ([`class_body_names`]).
#[derive(Clone, Copy)]
enum Binding {
    /// A named copy of the value (`name = value`).
    Copy(VarId),
    /// The class's own `def name(...)` or `class name`.
    Def,
    /// Anything else: an import, an augmented assignment, an `except` clause.
    Other,
}

/// The names one class body binds last to a name that may be a sentinel, with the defaults of
/// the fields that the `__init__` a stdlib `@dataclass` generates stores; and the names it binds
/// last to different names, or to its own `def`, on different paths (`def fetch(...)`, then
/// `if flag: fetch = _quiet`).
fn class_body_names(
    body: &IrFunction,
    decls: &ModuleDecls,
    stores: &GlobalStores<'_>,
    staticmethod_trusted: bool,
    found: &mut Vec<(String, String, NamedAttr)>,
) {
    let resolve = |name: &str| decls.resolve_dotted(name, true);
    let shape = FnShape::new(body);
    // Every binding of a name, by block and statement start: a named copy, or a value the
    // statement makes under the name. A read names its value too and binds nothing; `del name`
    // unbinds it.
    let mut bindings: FxHashMap<&str, Vec<(BlockId, u32, Binding)>> = FxHashMap::default();
    let mut deleted: Vec<&str> = Vec::new();
    for bb in &body.blocks {
        for inst in &bb.insts {
            let binding = match &inst.kind {
                InstKind::Delete { name, .. } => {
                    deleted.push(name);
                    continue;
                }
                InstKind::LoadGlobal { .. }
                | InstKind::LoadName { .. }
                | InstKind::LoadDeref { .. }
                | InstKind::LoadCell { .. } => {
                    continue;
                }
                InstKind::Copy { src, .. } => Binding::Copy(*src),
                InstKind::MakeClosure { .. } => Binding::Def,
                _ => Binding::Other,
            };
            let Some(name) = inst
                .kind
                .dst()
                .and_then(|d| body.var_name(d))
                .filter(|n| !n.starts_with('.'))
            else {
                continue;
            };
            let defines =
                |q: String| decls.functions.contains_key(&q) || decls.classes.contains_key(&q);
            let binding = match binding {
                Binding::Def if !defines(format!("{}.{name}", body.qualname)) => Binding::Other,
                b => b,
            };
            bindings
                .entry(name)
                .or_default()
                .push((bb.id, inst.span.start, binding));
        }
    }
    let dataclass = (body.decorators.iter()).find_map(|d| dataclass_args(d, &resolve));
    // The `__init__` a stdlib `@dataclass` generates stores each field it takes: `init` left on,
    // and no `__init__` of the class's own, which it would keep.
    let generated_init = (dataclass.as_ref()).is_some_and(|a| a.flag("init", true) == Some(true))
        && !bindings.contains_key("__init__")
        && !decls
            .functions
            .contains_key(&format!("{}.__init__", body.qualname));
    // Per annotated name: whether it declares a field, and whether it asks to validate the default.
    let fields: FxHashMap<&str, (bool, bool)> = body
        .local_annotations
        .iter()
        .filter(|a| !a.target.contains('.'))
        .map(|a| {
            let (q, _) = qualifiers(&a.annotation, &resolve);
            let field = !q.class_var && !q.pseudo_field;
            let validates = a.annotation.contains("validate_default");
            (a.target.as_str(), (field, validates))
        })
        .collect();
    let last = LastBindings::of(&shape);
    for (name, binds) in bindings {
        if deleted.contains(&name) {
            continue;
        }
        let at: Vec<(BlockId, u32)> = binds.iter().map(|&(b, start, _)| (b, start)).collect();
        // A name some paths leave unbound is what the bases give there.
        let (reaching, bound) = last.last_of(&shape, &at);
        if !bound {
            continue;
        }
        let (field, validates_default) = fields.get(name).copied().unwrap_or((false, false));
        let attr = match reaching[..] {
            [i] => {
                let Binding::Copy(value) = binds[i].2 else {
                    continue;
                };
                if !field && let Some(attr) = method_binding(&shape, value, decls, stores) {
                    found.push((body.qualname.clone(), name.to_owned(), attr));
                    continue;
                }
                // `attr: T = field(default=NAME)`: a stdlib dataclass makes `NAME` the class
                // attribute, and `init=False` leaves the field out of `__init__`.
                let (named, init, body_static) = match field_default(&shape, value, &resolve) {
                    Some((default, init)) if dataclass.is_some() => {
                        (named_value(&shape, default, decls, stores), init, false)
                    }
                    Some(_) => continue,
                    None => match static_method_of(&shape, value, staticmethod_trusted) {
                        Some(wrapped) => (named_value(&shape, wrapped, decls, stores), true, true),
                        None => (named_value(&shape, value, decls, stores), true, false),
                    },
                };
                let Some(named) = named else {
                    // `copy = staticmethod(partial(copy_field, deep=False))`.
                    let (wrapped, is_static) =
                        match static_method_of(&shape, value, staticmethod_trusted) {
                            Some(wrapped) => (wrapped, true),
                            None => (value, false),
                        };
                    let Some(partial) = partial_of(&shape, wrapped, decls, stores, is_static)
                    else {
                        if !is_static
                            && let Some(callee) = called_name(&shape, value, decls, stores)
                        {
                            let attr = NamedAttr {
                                body_getter: getter_made(&shape, value, &callee).map(Box::new),
                                body_call: Some(callee),
                                annotated: field,
                                validates_default,
                                ..NamedAttr::default()
                            };
                            found.push((body.qualname.clone(), name.to_owned(), attr));
                        }
                        continue;
                    };
                    let attr = NamedAttr {
                        body_partial: Some(Box::new(partial)),
                        annotated: field,
                        validates_default,
                        ..NamedAttr::default()
                    };
                    found.push((body.qualname.clone(), name.to_owned(), attr));
                    continue;
                };
                let held = if field && init && generated_init {
                    BTreeSet::from([named.clone()])
                } else {
                    BTreeSet::new()
                };
                NamedAttr {
                    body: Some(named),
                    body_static,
                    held,
                    ..NamedAttr::default()
                }
            }
            _ => {
                let bound = reaching.iter().map(|&i| binds[i].2);
                let Some((paths, defined)) =
                    bound_on_paths(&shape, decls, stores, staticmethod_trusted, bound)
                else {
                    continue;
                };
                NamedAttr {
                    body_paths: paths,
                    body_defined: defined,
                    ..NamedAttr::default()
                }
            }
        };
        let attr = NamedAttr {
            annotated: field,
            validates_default,
            ..attr
        };
        found.push((body.qualname.clone(), name.to_owned(), attr));
    }
}

/// What a class body binds a name to when it binds `value`, read in the class body `shape`: a
/// copy of the function a `def` of the body binds (`flush = close`, [`NamedAttr::body_method`],
/// by its qualname), or an attribute of a class the module defines and binds once (`fetch =
/// Client.fetch`, [`NamedAttr::body_member`]).
fn method_binding(
    shape: &FnShape<'_>,
    value: VarId,
    decls: &ModuleDecls,
    stores: &GlobalStores<'_>,
) -> Option<NamedAttr> {
    let root = shape.copy_root(value);
    match shape.inst(root).map(|i| &i.kind) {
        Some(InstKind::MakeClosure { .. }) => {
            let qualname = format!("{}.{}", shape.f.qualname, shape.f.var_name(root)?);
            decls.functions.contains_key(&qualname).then(|| NamedAttr {
                body_method: Some(qualname),
                ..NamedAttr::default()
            })
        }
        Some(InstKind::AttrLoad { obj, attr, .. }) => {
            let class = module_read(shape, *obj)
                .filter(|c| decls.classes.contains_key(*c) && stores.once(c))?;
            Some(NamedAttr {
                body_member: Some((class.to_owned(), attr.clone())),
                ..NamedAttr::default()
            })
        }
        _ => None,
    }
}

/// [`NamedAttr::body_paths`] and [`NamedAttr::body_defined`] of the bindings of one name that
/// may each be its last (`bound`): each binds a name, wrapped in `staticmethod` or not, or is
/// the class's own `def`. `None` when one binds anything else, or one name binds it on every
/// path.
fn bound_on_paths(
    shape: &FnShape<'_>,
    decls: &ModuleDecls,
    stores: &GlobalStores<'_>,
    staticmethod_trusted: bool,
    bound: impl Iterator<Item = Binding>,
) -> Option<(Vec<(String, bool)>, bool)> {
    let mut paths: Vec<(String, bool)> = Vec::new();
    let mut defined = false;
    for binding in bound {
        let value = match binding {
            Binding::Def => {
                defined = true;
                continue;
            }
            Binding::Copy(value) => value,
            Binding::Other => return None,
        };
        let (value, is_static) = match static_method_of(shape, value, staticmethod_trusted) {
            Some(wrapped) => (wrapped, true),
            None => (value, false),
        };
        let named = (named_value(shape, value, decls, stores)?, is_static);
        if !paths.contains(&named) {
            paths.push(named);
        }
    }
    let one_name = paths.len() == 1 && !defined;
    (!paths.is_empty() && !one_name).then_some((paths, defined))
}

/// The value `staticmethod(value)` wraps, when `value` holds such a call of the builtin
/// (`trusted`: the module does not rebind the name).
fn static_method_of(shape: &FnShape<'_>, value: VarId, trusted: bool) -> Option<VarId> {
    match shape.inst(shape.copy_root(value)).map(|i| &i.kind) {
        Some(InstKind::Call {
            callee,
            args,
            kwargs,
            star_from: None,
            ..
        }) if trusted && callee == "staticmethod" && kwargs.is_empty() && args.len() == 1 => {
            Some(args[0])
        }
        _ => None,
    }
}

/// The `functools.partial` object `value` holds, when a call of `functools.partial` (by an
/// import of it, or through `functools`) makes it of a name ([`named_value`]) and keywords only
/// (no positional argument after the callable, no `*` or `**` unpacking): a call through it
/// passes its own arguments first, as a call of the name would.
fn partial_of(
    shape: &FnShape<'_>,
    value: VarId,
    decls: &ModuleDecls,
    stores: &GlobalStores<'_>,
    is_static: bool,
) -> Option<PartialAttr> {
    let (partial, args, kwargs) = match shape.inst(shape.copy_root(value)).map(|i| &i.kind) {
        Some(InstKind::Call {
            callee_var: Some(callee),
            args,
            kwargs,
            star_from: None,
            ..
        }) => (named_value(shape, *callee, decls, stores)?, args, kwargs),
        // `functools.partial(...)` through the module.
        Some(InstKind::MethodCall {
            recv,
            method,
            args,
            kwargs,
            star_from: None,
            ..
        }) => {
            let module = decls.fixed_import(module_read(shape, *recv)?)?;
            (format!("{module}.{method}"), args, kwargs)
        }
        _ => return None,
    };
    let [callable] = args[..] else {
        return None;
    };
    (partial == "functools.partial" && kwargs.iter().all(|(k, _)| k.is_some())).then_some(())?;
    let fact = |v| {
        let name_of = |n| named_value(shape, n, decls, stores);
        crate::partial::held_fact(|d| shape.inst(d), name_of, &|_| None, v)
    };
    Some(PartialAttr {
        callable: named_value(shape, callable, decls, stores)?,
        keywords: HeldKeywords::of(kwargs, fact),
        is_static,
    })
}

/// The module-level name whose call gives `value` (`StreamManager()`, `models.Manager()`), by
/// the fqn its module gives it ([`named_value`]), or a name of a module it imports.
fn called_name(
    shape: &FnShape<'_>,
    value: VarId,
    decls: &ModuleDecls,
    stores: &GlobalStores<'_>,
) -> Option<String> {
    match shape.inst(shape.copy_root(value)).map(|i| &i.kind) {
        Some(InstKind::Call {
            callee_var: Some(callee),
            ..
        }) => named_value(shape, *callee, decls, stores),
        // A name of an imported module (`models.CharField(...)`).
        Some(InstKind::MethodCall { recv, method, .. }) => Some(format!(
            "{}.{method}",
            decls.fixed_import(module_read(shape, *recv)?)?
        )),
        _ => None,
    }
}

/// The `operator.attrgetter` or `operator.itemgetter` object `value` holds when it is what a
/// call of `callee`, the name [`called_name`] gives the call, makes of constants
/// ([`Getter::made`]): neither class takes a keyword, and what `*` unpacks is no constant heki
/// reads.
fn getter_made(shape: &FnShape<'_>, value: VarId, callee: &str) -> Option<Getter> {
    if !Getter::is_class(callee) {
        return None;
    }
    let (InstKind::Call {
        args,
        kwargs,
        star_from: None,
        ..
    }
    | InstKind::MethodCall {
        args,
        kwargs,
        star_from: None,
        ..
    }) = &shape.inst(shape.copy_root(value))?.kind
    else {
        return None;
    };
    let constant = |a: &VarId| const_literal(|v| shape.inst(v), *a).and_then(literal_value);
    kwargs
        .is_empty()
        .then(|| Getter::made(callee, args.iter().map(constant)))
        .flatten()
}

/// `(default, init)` of a field specifier `value` holds (`dataclasses.field(default=NAME)`):
/// the default's value, and whether `init` is left on.
pub(super) fn field_default(
    shape: &FnShape<'_>,
    value: VarId,
    resolve: &impl Fn(&str) -> Option<String>,
) -> Option<(VarId, bool)> {
    let Some(InstKind::Call { callee, kwargs, .. }) =
        shape.inst(shape.copy_root(value)).map(|i| &i.kind)
    else {
        return None;
    };
    if resolve(callee).as_deref() != Some("dataclasses.field") {
        return None;
    }
    let keyword = |key: &str| {
        kwargs
            .iter()
            .find_map(|(k, v)| (k.as_deref() == Some(key)).then_some(*v))
    };
    let init = keyword("init").is_none_or(|v| shape.bool_const(v) == Some(true));
    Some((keyword("default")?, init))
}

/// Whether the arguments of a `@dataclass(...)` decorator leave `init` on: no `init=` other than
/// `True`, and without one no `**` mapping, which may pass `init=False` (beside `init=True` it
/// cannot pass it again).
pub(super) fn init_left_on(args: &str) -> bool {
    keyword_bool(args, "init")
        .unwrap_or_else(|| PassedFlag::of_args(args, "init").or(Some(true)) == Some(true))
}

/// [`ModuleDecls::copy_registrations`]: the classes `copyreg.pickle(C, ...)` and
/// `copyreg.dispatch_table[C] = ...` name in any function of the module.
pub(super) fn copy_registrations(input: &ModuleInput<'_>, decls: &ModuleDecls) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for f in &input.ir.functions {
        let mentions = f
            .blocks
            .iter()
            .flat_map(|b| &b.insts)
            .any(|i| match &i.kind {
                InstKind::MethodCall { method, .. } => method == "pickle",
                InstKind::Call { callee, .. } => callee.rsplit('.').next() == Some("pickle"),
                InstKind::AttrLoad { attr: name, .. } | InstKind::LoadGlobal { name, .. } => {
                    name == "dispatch_table"
                }
                _ => false,
            });
        if !mentions {
            continue;
        }
        let shape = FnShape::new(f);
        // A module body reads its own globals as the values it stored.
        let stored_as: FxHashMap<VarId, &str> = f
            .blocks
            .iter()
            .flat_map(|b| &b.insts)
            .filter_map(|i| match &i.kind {
                InstKind::StoreGlobal { name, value } => {
                    Some((shape.copy_root(*value), name.as_str()))
                }
                _ => None,
            })
            .collect();
        let dotted = |var: VarId| dotted_name(&shape, &stored_as, var, decls);
        for inst in f.blocks.iter().flat_map(|b| &b.insts) {
            let class = match &inst.kind {
                InstKind::MethodCall {
                    recv, method, args, ..
                } if method == "pickle" && dotted(*recv).as_deref() == Some("copyreg") => {
                    args.first()
                }
                InstKind::Call {
                    callee_var: Some(callee),
                    args,
                    ..
                } if dotted(*callee).as_deref() == Some("copyreg.pickle") => args.first(),
                InstKind::SubscriptStore { obj, index, .. }
                    if dotted(*obj).as_deref() == Some("copyreg.dispatch_table") =>
                {
                    Some(index)
                }
                _ => continue,
            };
            out.insert(
                class
                    .and_then(|c| dotted(*c))
                    .unwrap_or_else(|| "*".to_owned()),
            );
        }
    }
    out
}

/// [`ModuleDecls::abc_registrations`]: by the fqn of the class registered with, the classes a
/// `register` call names in any function of the module (`Mapping.register(C)`) and those a
/// class decorator registers (`@Mapping.register`), `*` for an argument heki cannot name. A
/// receiver heki names no global or attribute chain for (a local, `self`) is not read.
pub(super) fn abc_registrations(
    input: &ModuleInput<'_>,
    decls: &ModuleDecls,
) -> BTreeMap<String, BTreeSet<String>> {
    let mut out: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for (qualname, class) in &decls.classes {
        for dec in &class.decorators {
            if let Some(receiver) = dec.head.strip_suffix(".register") {
                (out.entry(receiver.to_owned()).or_default())
                    .insert(format!("{}.{qualname}", decls.module_name));
            }
        }
    }
    let bound = register_bindings(input, decls);
    for f in &input.ir.functions {
        let mentions = (f.blocks.iter().flat_map(|b| &b.insts)).any(|i| match &i.kind {
            InstKind::MethodCall { method, .. } => method == "register",
            InstKind::AttrLoad { attr, .. } => attr == "register",
            InstKind::LoadGlobal { name, .. } => !register_names(decls, &bound, name).is_empty(),
            _ => false,
        });
        if !mentions {
            continue;
        }
        let shape = FnShape::new(f);
        let stored_as: FxHashMap<VarId, &str> = (f.blocks.iter().flat_map(|b| &b.insts))
            .filter_map(|i| match &i.kind {
                InstKind::StoreGlobal { name, value } => {
                    Some((shape.copy_root(*value), name.as_str()))
                }
                _ => None,
            })
            .collect();
        let dotted = |var: VarId| dotted_name(&shape, &stored_as, var, decls);
        let called: FxHashSet<VarId> = (f.blocks.iter().flat_map(|b| &b.insts))
            .filter_map(|i| match &i.kind {
                InstKind::Call {
                    callee_var: Some(callee),
                    ..
                } => Some(shape.copy_root(*callee)),
                _ => None,
            })
            .collect();
        for inst in f.blocks.iter().flat_map(|b| &b.insts) {
            // A module-level alias of a `register` the function passes on instead of calling,
            // or one the module binds to different methods on different paths: the classes it
            // registers are not named.
            if let InstKind::LoadGlobal { name, dst, .. } = &inst.kind {
                let resolved =
                    decls.aliases.contains_key(name) && called.contains(&shape.copy_root(*dst));
                if !resolved {
                    for receiver in register_names(decls, &bound, name) {
                        out.entry(receiver).or_default().insert("*".to_owned());
                    }
                }
                continue;
            }
            let (receiver, args) = match &inst.kind {
                InstKind::MethodCall {
                    recv, method, args, ..
                } if method == "register" => (dotted(*recv), args),
                InstKind::Call {
                    callee_var: Some(callee),
                    args,
                    ..
                } => match dotted(*callee) {
                    Some(name) if name.ends_with(".register") => (
                        Some(name[..name.len() - ".register".len()].to_owned()),
                        args,
                    ),
                    _ => continue,
                },
                _ => continue,
            };
            let Some(receiver) = receiver else { continue };
            let class = (args.first().and_then(|c| dotted(*c))).unwrap_or_else(|| "*".to_owned());
            out.entry(receiver).or_default().insert(class);
        }
    }
    out
}

/// The receivers (`collections.abc.Mapping`) of the `register` methods the module-level `name`
/// is bound to: by one alias, by every path of a name bound differently on different paths, or
/// by any store of one of them (`bound`).
fn register_names(
    decls: &ModuleDecls,
    bound: &BTreeMap<String, BTreeSet<String>>,
    name: &str,
) -> Vec<String> {
    let paths = (decls.alias_paths.get(name).into_iter().flatten()).chain(decls.aliases.get(name));
    let named = paths
        .filter_map(|target| target.strip_suffix(".register"))
        .map(str::to_owned);
    named
        .chain(bound.get(name).into_iter().flatten().cloned())
        .collect()
}

/// The module-level names the module body stores a `register` method of a named receiver in
/// (`register_mapping = Mapping.register`), by name, with the receivers: a name bound twice is
/// no alias ([`ModuleDecls::aliases`]), but any function reading it may call that method.
fn register_bindings(
    input: &ModuleInput<'_>,
    decls: &ModuleDecls,
) -> BTreeMap<String, BTreeSet<String>> {
    let mut out: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for f in input.ir.functions.iter().filter(|f| f.is_module_body) {
        let shape = FnShape::new(f);
        let stored_as: FxHashMap<VarId, &str> = (f.blocks.iter().flat_map(|b| &b.insts))
            .filter_map(|i| match &i.kind {
                InstKind::StoreGlobal { name, value } => {
                    Some((shape.copy_root(*value), name.as_str()))
                }
                _ => None,
            })
            .collect();
        for inst in f.blocks.iter().flat_map(|b| &b.insts) {
            let InstKind::StoreGlobal { name, value } = &inst.kind else {
                continue;
            };
            let Some(InstKind::AttrLoad { obj, attr, .. }) =
                shape.inst(shape.copy_root(*value)).map(|i| &i.kind)
            else {
                continue;
            };
            if attr != "register" {
                continue;
            }
            if let Some(receiver) = dotted_name(&shape, &stored_as, *obj, decls) {
                out.entry(name.clone()).or_default().insert(receiver);
            }
        }
    }
    out
}

/// The fqn of the global name or attribute chain `var` holds (`copyreg.pickle`,
/// `models.Node`), resolved through the module's names; `stored_as` names the values the
/// function stores in globals.
fn dotted_name(
    shape: &FnShape<'_>,
    stored_as: &FxHashMap<VarId, &str>,
    var: VarId,
    decls: &ModuleDecls,
) -> Option<String> {
    let mut attrs = Vec::new();
    let mut cur = shape.copy_root(var);
    let head = loop {
        if let Some(name) = stored_as.get(&cur) {
            break *name;
        }
        match shape.inst(cur).map(|i| &i.kind)? {
            InstKind::AttrLoad { obj, attr, .. } => {
                attrs.push(attr.as_str());
                cur = shape.copy_root(*obj);
            }
            InstKind::LoadGlobal { name, .. } => break name.as_str(),
            _ => return None,
        }
    };
    let mut text = head.to_owned();
    for attr in attrs.iter().rev() {
        text.push('.');
        text.push_str(attr);
    }
    decls.resolve_dotted(&text, false)
}
