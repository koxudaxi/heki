//! The `object()` sentinels of a module, the attributes its classes bind to one, and the classes
//! it registers with `copyreg`: what `copy.deepcopy` does to an instance holding a sentinel
//! ([`super::ProjectDecls::held_sentinels`], [`super::ProjectDecls::copy_of`]). Also the classes
//! it registers with an ABC ([`super::ProjectDecls::implementers`]).

use super::relations::{Finder, Relations};
use super::stores::{self, AttrName};
use super::{
    ClassDecl, MADE, ModuleDecls, NamedAttr, PartialAttr, PassedFlag, TakenRead, TypeCtx,
    UNKNOWN_BASE, Val, const_literal, dataclass_args, display_keys, is_summarized_function,
    keyword_bool, literal_value, name_unknown_bases, qualifiers,
};
use crate::ModuleInput;
use crate::infer::ParamCells;
use crate::types::{Getter, HeldKeywords, Ty};

use heki_ast::Span;
use heki_ir::small::{SmallMap, SmallSet};
use heki_ir::walk::{Budget, Closure, FnShape, KeySet, Use};
use heki_ir::{
    BlockId, BuiltinKind, ConstLiteral, DictEntry, FunctionId, GlobalStores, Inst, InstKind,
    IrFunction, LastBindings, ModuleConstants, ModuleIr, VarId,
};
use heki_semantic::{NameResolution, ScopeKind};
use rustc_hash::{FxHashMap, FxHashSet};
use std::cell::OnceCell;

/// [`ModuleDecls::object_sentinels`]: the module body's names stored once, outside a loop, from a
/// call of the builtin `object` with no argument (through copies). Only such an object is one
/// that `copy.deepcopy` replaces: a PEP 661 `sentinel(...)`, like any other value, is none.
pub(super) fn object_sentinels(input: &ModuleInput<'_>, decls: &ModuleDecls) -> SmallSet<String> {
    let mut out = SmallSet::new();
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
pub(super) fn named_attrs(
    input: &ModuleInput<'_>,
    decls: &mut ModuleDecls,
    kb: &heki_kb::EffectiveEcosystemKb,
) {
    let mut found: Vec<(String, String, NamedAttr)> = Vec::new();
    let mut relations = Finder {
        kb,
        found: Relations::default(),
    };
    let mut defaults: FxHashMap<FunctionId, Vec<(VarId, String)>> = FxHashMap::default();
    let constants = &input.ir.constants;
    let staticmethod_trusted = !constants.dynamic && !constants.shadowed.contains("staticmethod");
    let stores = GlobalStores::of(&input.ir.functions);
    for body in input.ir.functions.iter().filter(|f| f.is_class_body) {
        class_body_names(
            body,
            decls,
            &stores,
            staticmethod_trusted,
            constants,
            &mut found,
            &mut relations,
        );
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
                    held: SmallSet::from([name]),
                    ..NamedAttr::default()
                };
                found.push((owner.clone(), attr.clone(), held));
            }
        }
    }
    relations.record(decls);
    // The semantic model declares every class the IR has (one AST).
    for (class, attr, named) in found {
        if let Some(c) = decls.classes.get_mut(&class) {
            c.named_attrs.entry(attr).or_default().join(named);
        }
    }
}

/// The members the module's code reads off an object it names ([`named_path`]) and runs on an
/// object of its choice, each with the class whose instances then run it as `self`
/// ([`TakenRead::binder`]): whatever the code shows running it ([`MemberReads::takers`]). Without
/// `types` those the text of the module tells ([`super::SparseDecls::taken_reads`]); with them
/// those whose receiver or whose name needs types ([`super::SparseDecls::taken_by_type`]).
pub(super) fn taken_reads(
    input: &ModuleInput<'_>,
    decls: &ModuleDecls,
    types: Option<&TypeCtx<'_>>,
) -> Box<[TakenRead]> {
    let imports = super::import_statement_targets(input);
    let due = |name: &Name<'_>, taker: &Taker| {
        types.is_some()
            == matches!(
                (name, taker),
                (Name::Computed(_), _) | (_, Taker::Object(..))
            )
    };
    // Whether each path read so far names a project class.
    let mut classes: FxHashMap<String, bool> = FxHashMap::default();
    let (cells, makes_classes) = (OnceCell::new(), OnceCell::new());
    let mut out = Vec::new();
    for f in &input.ir.functions {
        let reads = MemberReads::of(f, input, decls, (&imports, &cells, &makes_classes));
        for (bb, inst) in (f.blocks.iter()).flat_map(|b| b.insts.iter().map(|i| (b.id, i))) {
            let member = (reads.member(bb, &inst.kind))
                .filter(|(_, name, _, taker)| taker.as_ref().is_none_or(|t| due(name, t)));
            let Some((holder, name, dst, taker)) = member else {
                continue;
            };
            let mut of_project = |cx: &TypeCtx<'_>, path: &String| {
                let class =
                    |path: &String| cx.project.is_project_class(&cx.project.canonical(path));
                *(classes.entry(path.clone())).or_insert_with_key(class)
            };
            let holder = reads.path(holder).filter(|_| reads.runs(inst));
            let Some(holder) = holder.filter(|h| types.is_none_or(|cx| of_project(cx, h))) else {
                continue;
            };
            let takers = taker.map_or_else(|| reads.takers(dst), |t| vec![t]);
            let takers = takers.iter().filter(|t| due(&name, t));
            let binders = takers.flat_map(|taker| {
                let handed_by = match taker {
                    Taker::Own { method, .. } => Some(method),
                    _ => None,
                };
                (reads.binders(taker, types).into_iter()).map(move |b| (b, handed_by))
            });
            for (binder, handed_by) in binders {
                for name in reads.names_read(&name, types) {
                    out.push(TakenRead {
                        holder: holder.clone(),
                        name,
                        binder: binder.clone(),
                        handed_by: handed_by.cloned(),
                    });
                }
            }
        }
    }
    out.sort();
    out.dedup();
    out.into()
}

/// Files the reads the text of the module tells ([`taken_reads`]) in `decls`.
pub(super) fn record_taken_reads(input: &ModuleInput<'_>, decls: &mut ModuleDecls) {
    let taken_reads = taken_reads(input, decls, None);
    if !taken_reads.is_empty() {
        decls.sparse.get_or_insert_with(Box::default).taken_reads = taken_reads;
    }
}

/// Files the [`made_classes`] of the module in `decls`.
pub(super) fn record_made_classes(input: &ModuleInput<'_>, decls: &mut ModuleDecls) {
    let made_classes = made_classes(input, decls);
    if !made_classes.is_empty() {
        decls.sparse.get_or_insert_with(Box::default).made_classes = made_classes;
    }
}

/// The classes the module's code makes by a call ([`MemberReads::class_call`]), each as a `class`
/// statement would declare it: its bases, and the names its namespace binds, to objects heki does
/// not name. A namespace heki cannot read may bind any name: an unknown base before the others.
fn made_classes(input: &ModuleInput<'_>, decls: &ModuleDecls) -> Box<[ClassDecl]> {
    let imports = super::import_statement_targets(input);
    let (cells, makes_classes) = (OnceCell::new(), OnceCell::new());
    let mut out = Vec::new();
    for f in &input.ir.functions {
        let reads = MemberReads::of(f, input, decls, (&imports, &cells, &makes_classes));
        for inst in (f.blocks.iter().flat_map(|b| &b.insts)).filter(|i| reads.runs(i)) {
            let Some((metaclass, bases, namespace)) = reads.class_call(&inst.kind) else {
                continue;
            };
            let names = namespace.map(|v| display_keys(&reads.shape, v, inst, |_| true, true));
            let mut bases = (reads.bases(bases)).unwrap_or_else(|| vec![UNKNOWN_BASE.to_owned()]);
            if names == Some(None) {
                bases.insert(0, UNKNOWN_BASE.to_owned());
            }
            let qualname = format!("{MADE}{}", out.len());
            name_unknown_bases(&mut bases, &decls.module_name, &qualname);
            let members: SmallSet<String> = names.flatten().into_iter().flatten().collect();
            out.push(ClassDecl {
                bases,
                metaclass,
                possible_replacements: members.iter().map(|n| Box::from(&**n)).collect(),
                members,
                ..ClassDecl::default()
            });
        }
    }
    out.into()
}

/// The name of a member the code reads off an object ([`MemberReads::member`]).
enum Name<'k> {
    Text(&'k str),
    /// The string a variable holds.
    Computed(VarId),
}

/// Who runs a member the code reads off an object as `self` ([`MemberReads::takers`]).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Taker {
    /// The instances of a class the code names.
    Class(String),
    /// The `self` of a method of a class the module defines.
    Own {
        class: String,
        method: String,
    },
    /// The object a variable holds in a block.
    Object(VarId, BlockId),
    /// The instances of a class `type(name, bases, namespace)` makes, by the bases it names.
    Made(Vec<String>),
    /// What heki does not see of a dict holding the member ([`MemberReads::takers`]).
    Kept,
    Any,
}

/// What a variable holds of a member read off an object ([`MemberReads::takers`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Held {
    Member,
    /// What a call in a class body made of it.
    Wrapped,
    /// A dict holding it, which may be the namespace of a class.
    Namespace,
}

/// The reads of members off named objects in one function ([`taken_reads`]).
struct MemberReads<'a> {
    input: &'a ModuleInput<'a>,
    decls: &'a ModuleDecls,
    /// What the module's import statements bind ([`super::import_statement_targets`]).
    imports: &'a FxHashMap<Span, String>,
    shape: FnShape<'a>,
    /// The parameters of enclosing functions that nested scopes read.
    cells: &'a OnceCell<ParamCells>,
    /// [`Self::makes_classes`].
    classes_made: &'a OnceCell<bool>,
    /// The class of the instance the method gets first, with the variables holding it.
    receiver: Option<(&'a str, FxHashSet<VarId>)>,
    /// Per variable, who runs the member it holds ([`Self::takers`]).
    run_by: Closure<(VarId, Held), KeySet<Taker>>,
    /// The inferred values by variable, for the computed names.
    vals: OnceCell<FxHashMap<VarId, Val>>,
    budget: Budget,
}

impl<'a> MemberReads<'a> {
    fn of(
        f: &'a IrFunction,
        input: &'a ModuleInput<'a>,
        decls: &'a ModuleDecls,
        (imports, cells, classes_made): (
            &'a FxHashMap<Span, String>,
            &'a OnceCell<ParamCells>,
            &'a OnceCell<bool>,
        ),
    ) -> Self {
        Self {
            input,
            decls,
            imports,
            shape: FnShape::new(f),
            cells,
            classes_made,
            receiver: (instance_owner(f).zip(f.params.first()))
                .map(|(owner, p)| (owner, super::self_aliases(f, p.var))),
            run_by: Closure::new(),
            vals: OnceCell::new(),
            budget: Budget::of_function("taken reads", f),
        }
    }

    fn path(&self, v: VarId) -> Option<String> {
        named_path(self.input, (&self.shape, self.imports), self.decls, v)
    }

    /// Whether `inst` runs: code under `if TYPE_CHECKING:` never does.
    fn runs(&self, inst: &Inst) -> bool {
        !self.input.semantic.in_type_checking(inst.span.start)
    }

    /// The member `kind`, in the block `bb`, reads off an object: the object, the member's name,
    /// what holds the member then, and who runs it where `kind` calls it at once.
    fn member<'k>(
        &'k self,
        bb: BlockId,
        kind: &'k InstKind,
    ) -> Option<(VarId, Name<'k>, VarId, Option<Taker>)> {
        Some(match kind {
            InstKind::MethodCall {
                dst,
                recv,
                method,
                args,
                star_from,
                ..
            } => {
                let taker = self.handed(bb, args, 0, *star_from)?;
                (*recv, Name::Text(method), *dst, Some(taker))
            }
            InstKind::AttrLoad { dst, obj, attr } => (*obj, Name::Text(attr), *dst, None),
            InstKind::Call {
                dst, callee, args, ..
            } if callee == "getattr" && args.len() >= 2 && !self.decls.binds(callee) => {
                let name = self.shape.str_const(args[1]);
                let name = name.map_or(Name::Computed(args[1]), Name::Text);
                (args[0], name, *dst, None)
            }
            // `vars(Store)[name]`, `Store.__dict__[name]`.
            InstKind::SubscriptLoad {
                dst,
                obj,
                index,
                key_const,
                ..
            } => {
                let holder = match &self.shape.inst(self.shape.copy_root(*obj))?.kind {
                    InstKind::AttrLoad { obj, attr, .. } if attr == "__dict__" => *obj,
                    InstKind::Call { callee, args, .. }
                        if callee == "vars" && !self.decls.binds(callee) =>
                    {
                        *args.first()?
                    }
                    _ => return None,
                };
                let name = key_const.as_deref().map(Name::Text);
                (holder, name.unwrap_or(Name::Computed(*index)), *dst, None)
            }
            _ => return None,
        })
    }

    /// The names `name` may be, as [`TakenRead::name`] gives them.
    fn names_read(&self, name: &Name<'_>, types: Option<&TypeCtx<'_>>) -> Vec<String> {
        let key = match *name {
            Name::Text(name) => return vec![name.to_owned()],
            Name::Computed(key) => key,
        };
        let f = self.shape.f;
        let def = |v| self.shape.inst(v);
        let vals = |cx: &TypeCtx<'_>| cx.infer(f);
        match types.map(|cx| stores::key_name(cx, f, key, &def, self.vals.get_or_init(|| vals(cx))))
        {
            Some(AttrName::Named(name)) => vec![name.into_owned()],
            Some(AttrName::OneOf(names)) => names,
            _ => vec![String::new()],
        }
    }

    /// The objects `taker` is, each by the classes [`TakenRead::binder`] names for it, and none
    /// for `None`, on which a method reading its `self` raises.
    fn binders(&self, taker: &Taker, types: Option<&TypeCtx<'_>>) -> Vec<Vec<String>> {
        let (v, bb) = match taker {
            Taker::Any | Taker::Kept => return vec![Vec::new()],
            Taker::Made(bases) => return vec![bases.clone()],
            Taker::Class(class) | Taker::Own { class, .. } => return vec![vec![class.clone()]],
            Taker::Object(v, bb) => (*v, *bb),
        };
        let inferred = types.map(|cx| cx.infer_types(self.shape.f));
        let held = inferred.as_ref().and_then(|types| types.ty_in(bb, v));
        match held.filter(|t| !t.is_open()).map(Ty::members) {
            Some(members) if !members.is_empty() => (members.iter())
                .filter(|o| o.class != "builtins.NoneType")
                .map(|o| vec![o.class.clone()])
                .collect(),
            _ => vec![Vec::new()],
        }
    }

    /// The instructions reading `v` that run, each with its block.
    fn uses(&self, v: VarId) -> impl Iterator<Item = (BlockId, &InstKind)> {
        self.shape.readers(v).iter().filter_map(|u| match *u {
            Use::Inst(b, i) => {
                let inst = &self.shape.f.block(b).insts[i as usize];
                self.runs(inst).then_some((b, &inst.kind))
            }
            Use::Phi(..) | Use::Terminator(_) => None,
        })
    }

    /// Who runs the member `value` holds, followed through copies, choices, and unpacking:
    /// - the class whose body binds a name to it (`export = Store.export`), or to what a call
    ///   taking it there gives (`field(default=Store.export)`, `property(Store.export)`);
    /// - the class `type()` makes of a dict holding it ([`Self::made_class`]): any object where
    ///   heki does not see what becomes of the dict, in a module that makes classes so
    ///   ([`Self::makes_classes`]);
    /// - whatever else the code does with it, as [`Self::taker`] says.
    fn takers(&self, value: VarId) -> Vec<Taker> {
        let f = self.shape.f;
        let next = |(v, held): (VarId, Held), out: &mut Vec<(VarId, Held)>| {
            out.extend(self.shape.readers(v).iter().filter_map(|u| match *u {
                Use::Phi(b, i) => Some((f.block(b).phis[i as usize].dst, held)),
                Use::Inst(..) | Use::Terminator(_) => None,
            }));
            out.extend(self.uses(v).filter_map(|(_, kind)| {
                if let InstKind::Copy { dst, .. } = kind {
                    return Some((*dst, held));
                }
                let kept = self.kept_in(v, held, kind);
                let kept = kept.map(|dict| (dict, Held::Namespace));
                let Some(call) = self.call(kind).filter(|_| held != Held::Namespace) else {
                    return kept;
                };
                // `partial(Store.export, flag=True)` still takes its receiver.
                let unbound =
                    call.args == [v] && call.callee.as_deref() == Some("functools.partial");
                let taken = f.is_class_body && call.callee_var != Some(v);
                let held = if unbound { held } else { Held::Wrapped };
                (unbound || taken).then_some((call.dst, held)).or(kept)
            }));
            // `export, label = Store.export, "live"` reads each item back by its position.
            for (_, kind) in self.uses(v) {
                if let InstKind::AllocBuiltin { dst, elems, .. } = kind
                    && self.shape.first_starred(*dst).is_none()
                {
                    out.extend(self.uses(*dst).filter_map(|(_, read)| match read {
                        InstKind::SubscriptLoad { dst, index, .. } => {
                            let at = usize::try_from(self.shape.int_const(*index)?).ok()?;
                            (elems.get(at) == Some(&v)).then_some((*dst, held))
                        }
                        _ => None,
                    }));
                }
            }
        };
        let own = |(v, held): (VarId, Held)| {
            if held == Held::Namespace {
                let made = (self.uses(v)).filter_map(|(_, kind)| self.made_class(v, kind));
                return made.chain([Taker::Kept]).collect();
            }
            let named = f.is_class_body && f.var_name(v).is_some_and(|n| !n.starts_with('.'));
            let class = || Taker::Class(format!("{}.{}", self.decls.module_name, f.qualname));
            let uses = (self.uses(v)).filter_map(|(bb, kind)| self.taker(v, bb, kind));
            (named.then(class).into_iter())
                .chain(uses.filter(|_| held == Held::Member))
                .collect()
        };
        let takers = (self.run_by).ask(&self.budget, (value, Held::Member), own, next);
        // Past the budget the value may go anywhere.
        let mut takers: Vec<Taker> =
            (takers.map(|t| t.iter().cloned().collect())).open_means(vec![Taker::Any]);
        let made = takers.iter().any(|t| matches!(t, Taker::Made(_)));
        takers.retain(|t| *t != Taker::Kept || (!made && self.makes_classes()));
        takers
    }

    /// The dict `kind` puts the member `v` into (`{"export": v}`, `dict(export=v)`,
    /// `namespace["export"] = v`, `namespace.update(export=v)`), or the items of the dict `v`
    /// (`{**v}`, `dict(v)`, `namespace.update(v)`, `v.copy()`, `v | more`).
    fn kept_in(&self, v: VarId, held: Held, kind: &InstKind) -> Option<VarId> {
        let items = held == Held::Namespace;
        let dict = match kind {
            InstKind::DictLiteral { dst, entries }
                if !items || entries.contains(&DictEntry::Unpack { dict: v }) =>
            {
                dst
            }
            InstKind::Call { dst, callee, .. } if callee == "dict" => dst,
            InstKind::SubscriptStore { obj, .. } if !items => obj,
            InstKind::MethodCall { recv, method, .. } if method == "update" => recv,
            InstKind::MethodCall { dst, method, .. } if items && method == "copy" => dst,
            InstKind::BinOp { dst, .. } if items => dst,
            _ => return None,
        };
        Some(self.shape.copy_root(*dict))
    }

    /// The class `kind` makes of the namespace `v`, where it is a call `type(name, bases, v)`: any
    /// class where the code does not name the bases.
    fn made_class(&self, v: VarId, kind: &InstKind) -> Option<Taker> {
        let (_, bases, _) = (self.class_call(kind))
            .filter(|(metaclass, _, namespace)| metaclass.is_none() && *namespace == Some(v))?;
        let named = self
            .bases(bases)
            .filter(|bases| !bases.iter().any(|b| b == UNKNOWN_BASE));
        Some(named.map_or(Taker::Any, Taker::Made))
    }

    /// The metaclass the code names, the bases and the namespace of the class `kind` makes: a call
    /// of `type`, of the metaclass of another class (`type(base)(name, (base,), {})`) or of one by
    /// name (`abc.ABCMeta(name, bases, {})`), or of `types.new_class`.
    fn class_call(&self, kind: &InstKind) -> Option<(Option<String>, VarId, Option<VarId>)> {
        let call = self.call(kind)?;
        if call.callee.as_deref() == Some("types.new_class") {
            let given = |at: usize, name: &str| {
                let named = (call.kwargs.iter()).find(|k| k.0.as_deref().is_none_or(|k| k == name));
                (call.args.get(at).copied()).or(named.map(|(_, v)| *v))
            };
            return Some((None, given(1, "bases")?, given(3, "exec_body")));
        }
        let [_, bases, namespace] = *call.args else {
            return None;
        };
        // Without a tuple of bases it makes an instance: `type(self)(red, green, blue)`.
        let of_type = |v: VarId| {
            let kind = &self.shape.inst(self.shape.copy_root(v))?.kind;
            let of = self.call(kind).filter(|c| c.args.len() == 1)?.callee;
            of.filter(|c| c == "type" && self.bases(bases).is_some())
        };
        let callee = (call.callee).or_else(|| of_type(call.callee_var?))?;
        Some(((callee != "type").then_some(callee), bases, Some(namespace)))
    }

    /// The bases the tuple display `bases` gives a class: each by the name the code reads it by,
    /// else an unknown base, as one a star import may bind is. A builtin heki does not list is left
    /// out.
    fn bases(&self, bases: VarId) -> Option<Vec<String>> {
        let shape = &self.shape;
        let display = shape.copy_root(bases);
        let base = |(i, v): (usize, &VarId)| {
            let builtin = module_read(shape, *v).is_some_and(|n| self.decls.reads_builtin(n));
            let path = self.path(*v).filter(|_| !shape.is_starred(display, i));
            path.or_else(|| (!builtin).then(|| UNKNOWN_BASE.to_owned()))
        };
        match &shape.inst(display)?.kind {
            InstKind::AllocBuiltin { kind, elems, .. } if *kind == BuiltinKind::Tuple => {
                Some((0..).zip(elems).filter_map(base).collect())
            }
            _ => None,
        }
    }

    /// Whether a call in the module makes a class of a namespace it may be given: `type(name,
    /// bases, namespace)`, `types.new_class(name, bases, {}, body)`, or a metaclass calling
    /// `super().__new__`. A dict written in the call (`type(name, (Exception,), {})`) is none
    /// another statement fills, unless it takes what one holds (`{**d}`, `{"run": d[name]}`).
    fn makes_classes(&self) -> bool {
        let given = |shape: &FnShape<'_>, namespace: VarId| {
            let item = |v: VarId| {
                matches!(
                    shape.inst(shape.copy_root(v)).map(|i| &i.kind),
                    Some(InstKind::SubscriptLoad { .. } | InstKind::MethodCall { .. })
                )
            };
            let takes = |e: &DictEntry| match e {
                DictEntry::KeyValue { value, .. } => item(*value),
                DictEntry::Unpack { .. } => true,
            };
            !(shape.inst(namespace)).is_some_and(|i| {
                matches!(&i.kind, InstKind::DictLiteral { entries, .. }
                    if !entries.iter().any(takes) && shape.readers(namespace).len() == 1)
            })
        };
        *self.classes_made.get_or_init(|| {
            self.input.ir.functions.iter().any(|f| {
                let shape = OnceCell::new();
                let given = |v| given(shape.get_or_init(|| FnShape::new(f)), v);
                let mut insts = f.blocks.iter().flat_map(|b| &b.insts);
                insts.any(|i| match &i.kind {
                    InstKind::Call { callee, args, .. } => {
                        callee == "new_class"
                            || (callee == "type" && args.len() == 3 && given(args[2]))
                    }
                    InstKind::MethodCall { method, args, .. } => {
                        method == "new_class" || (method == "__new__" && args.len() == 4)
                    }
                    _ => false,
                })
            })
        })
    }

    /// Who runs the member `v` holds because of its use in `kind`, in the block `bb`: the object a
    /// call of it hands it first (`fn(self)`), or `__get__`, `partial` and `MethodType` bind it to;
    /// the class object a store binds it on (`Live.export = Store.export`, `setattr(Live, name,
    /// fn)`), any object where the code does not name that; any object where `staticmethod` or
    /// `classmethod` wraps it, which hand it whatever a call passes. An attribute of it
    /// (`Store.export.__name__`) and a test take nothing, and neither does code that only keeps
    /// it or passes it on (a module global, a container, a result, an argument): who runs it
    /// there the code does not show, and such a name is often only compared with.
    fn taker(&self, v: VarId, bb: BlockId, kind: &InstKind) -> Option<Taker> {
        let named = |obj: VarId| self.path(obj).map_or(Taker::Any, Taker::Class);
        if let InstKind::AttrStore { obj, value, .. } = kind {
            return (*value == v).then(|| named(*obj));
        }
        let call = self.call(kind)?;
        // `Store.export.__get__(live)`.
        let bound = matches!(kind, InstKind::MethodCall { recv, method, .. }
            if *recv == v && method == "__get__");
        if bound || call.callee_var == Some(v) {
            return self.handed(bb, call.args, 0, call.star_from);
        }
        match call.callee?.as_str() {
            "setattr" if call.args.len() == 3 && call.args[2] == v => Some(named(call.args[0])),
            "staticmethod" | "classmethod" => Some(Taker::Any),
            "functools.partial" | "types.MethodType" if call.args.first() == Some(&v) => {
                self.handed(bb, call.args, 1, call.star_from)
            }
            _ => None,
        }
    }

    /// The object a call in the block `bb` passes at the position `at`, if it passes one: the
    /// `self` of the method making it or enclosing the scope that makes it, or what the argument
    /// holds, any object from a `*` argument on. `None` is no object to run it on.
    fn handed(
        &self,
        bb: BlockId,
        args: &[VarId],
        at: usize,
        star_from: Option<u8>,
    ) -> Option<Taker> {
        if star_from.is_some_and(|s| usize::from(s) <= at) {
            return Some(Taker::Any);
        }
        let arg = *args.get(at)?;
        let root = self.shape.copy_root(arg);
        let f = self.shape.f;
        let own = match (&self.receiver, self.shape.inst(root).map(|i| &i.kind)) {
            (Some((owner, selfs)), _) if selfs.contains(&root) => Some((*owner, f)),
            // `Store.export.__get__(None, Store)` is the function.
            (_, Some(InstKind::Const { literal, .. })) if *literal == ConstLiteral::None => {
                return None;
            }
            (_, Some(InstKind::LoadDeref { name, .. })) => {
                let cells = self.cells.get_or_init(|| ParamCells::of(self.input.ir));
                (cells.param(self.input.ir, f, name))
                    .filter(|(_, param)| *param == 0)
                    .and_then(|(method, _)| Some((instance_owner(method)?, method)))
            }
            _ => None,
        };
        Some(
            own.map_or(Taker::Object(arg, bb), |(owner, method)| Taker::Own {
                class: format!("{}.{owner}", self.decls.module_name),
                method: method.qualname.clone(),
            }),
        )
    }

    /// `kind` where it is a call.
    fn call<'k>(&self, kind: &'k InstKind) -> Option<CallOf<'k>> {
        let (dst, callee, callee_var, args, kwargs, star_from) = match kind {
            InstKind::Call {
                dst,
                callee_var,
                args,
                kwargs,
                star_from,
                ..
            } => {
                // Not a parameter or a local of the name (`def fail(path, type=OSError)`).
                let read = callee_var.and_then(|v| module_read(&self.shape, v));
                let builtin = read.filter(|n| BUILTINS.contains(n) && !self.decls.binds(n));
                let path = || self.path((*callee_var)?);
                let callee = builtin.map(str::to_owned).or_else(path);
                (dst, callee, *callee_var, args, kwargs, star_from)
            }
            InstKind::MethodCall {
                dst,
                recv,
                method,
                args,
                kwargs,
                star_from,
                ..
            } => {
                let wraps =
                    matches!(&**method, "partial" | "MethodType" | "new_class") || args.len() == 3;
                let module = wraps.then(|| self.path(*recv)).flatten();
                let callee = module.map(|module| format!("{module}.{method}"));
                (dst, callee, None, args, kwargs, star_from)
            }
            _ => return None,
        };
        Some(CallOf {
            dst: *dst,
            callee,
            callee_var,
            args,
            kwargs,
            star_from: *star_from,
        })
    }
}

/// The class whose instance `f` gets first, where it is a method that gets one.
fn instance_owner(f: &IrFunction) -> Option<&str> {
    f.owner_class_qualname.as_deref().filter(|_| {
        is_summarized_function(f)
            && !f.has_decorator(&["staticmethod", "classmethod"], heki_ast::Branches::Any)
    })
}

/// A call, with what it calls: a builtin by its name, or the path of a named object
/// ([`MemberReads::call`]).
struct CallOf<'k> {
    dst: VarId,
    callee: Option<String>,
    callee_var: Option<VarId>,
    args: &'k [VarId],
    kwargs: &'k [(Option<String>, VarId)],
    star_from: Option<u8>,
}

/// The builtins that bind a member they are passed, or wrap it ([`MemberReads::taker`]), or make
/// a class of a dict holding it ([`MemberReads::made_class`]).
const BUILTINS: &[&str] = &["classmethod", "setattr", "staticmethod", "type"];

/// The object `var` of the function `shape` holds by a name the module reads (through copies,
/// [`super::module_read`] with the targets of the module's imports): by the fqn of its import or
/// of the module's own binding, or a dotted path below one (`pkg.store.Store`), or a class the
/// module body defines, read there.
pub(super) fn named_path(
    input: &ModuleInput<'_>,
    (shape, imports): (&FnShape<'_>, &FxHashMap<Span, String>),
    decls: &ModuleDecls,
    var: VarId,
) -> Option<String> {
    match super::module_read(shape, imports, var) {
        Some(super::ModuleRead::Name(text)) => return decls.resolve_dotted(&text, false),
        Some(super::ModuleRead::Imported(fqn, _)) => return Some(fqn),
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
        if self.body_items.is_empty() {
            self.body_items = other.body_items;
        }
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
    constants: &ModuleConstants,
    found: &mut Vec<(String, String, NamedAttr)>,
    relations: &mut Finder<'_>,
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
    let dataclass = (body.decorators.iter()).find_map(|d| dataclass_args(d, &resolve, constants));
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
                relations.bind(&shape, name, value, (decls, stores));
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
                        let callee = called_name(&shape, value, decls, stores);
                        let items = display_items(&shape, value, decls, stores);
                        if !is_static && (callee.is_some() || !items.is_empty()) {
                            let getter =
                                callee.as_ref().and_then(|c| getter_made(&shape, value, c));
                            let attr = NamedAttr {
                                body_getter: getter.map(Box::new),
                                body_call: callee,
                                body_items: items,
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
                    SmallSet::from([named.clone()])
                } else {
                    SmallSet::new()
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

/// The value `staticmethod(value)` wraps ([`wrapped_in`]).
fn static_method_of(shape: &FnShape<'_>, value: VarId, trusted: bool) -> Option<VarId> {
    wrapped_in(shape, value, "staticmethod", trusted)
}

/// The value a call of the builtin `descriptor` (`staticmethod`, `classmethod`) wraps, when
/// `value` holds such a call (`trusted`: the module does not rebind the name).
pub(super) fn wrapped_in(
    shape: &FnShape<'_>,
    value: VarId,
    descriptor: &str,
    trusted: bool,
) -> Option<VarId> {
    match shape.inst(shape.copy_root(value)).map(|i| &i.kind) {
        Some(InstKind::Call {
            callee,
            args,
            kwargs,
            star_from: None,
            ..
        }) if trusted && callee == descriptor && kwargs.is_empty() && args.len() == 1 => {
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
/// the fqn its module gives it ([`named_value`]), a name of a module it imports, or the class of
/// the list, dictionary or set a display makes.
pub(super) fn called_name(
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
        Some(InstKind::DictLiteral { .. }) => Some("builtins.dict".to_owned()),
        Some(InstKind::AllocBuiltin { kind, .. }) if *kind != BuiltinKind::Tuple => {
            Some(format!("builtins.{}", kind.name()))
        }
        _ => None,
    }
}

/// [`NamedAttr::body_items`] of the display `value`, read in the class body `shape`.
fn display_items(
    shape: &FnShape<'_>,
    value: VarId,
    decls: &ModuleDecls,
    stores: &GlobalStores<'_>,
) -> SmallSet<Box<str>> {
    let made = |v: VarId| shape.inst(shape.copy_root(v)).map(|i| &i.kind);
    let named = |item: &VarId| match made(*item) {
        Some(InstKind::AllocBuiltin { elems, .. }) if !elems.is_empty() => None,
        Some(InstKind::DictLiteral { entries, .. }) if !entries.is_empty() => None,
        _ => called_name(shape, *item, decls, stores),
    };
    let item = |item: &VarId| {
        let constant = const_literal(|v| shape.inst(v), *item).is_some();
        (!constant).then(|| named(item).unwrap_or_default().into_boxed_str())
    };
    match made(value) {
        Some(InstKind::AllocBuiltin { elems, .. }) => elems.iter().filter_map(item).collect(),
        Some(InstKind::DictLiteral { entries, .. }) => (entries.iter())
            .filter_map(|entry| match entry {
                DictEntry::KeyValue { value, .. } => item(value),
                DictEntry::Unpack { .. } => Some(Box::default()),
            })
            .collect(),
        _ => SmallSet::new(),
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
/// `True`, and without one no `**` mapping that may pass `init=False` (beside `init=True` it
/// cannot pass it again): a mapping the module binds to dict displays passes the keys of them
/// alone ([`ModuleConstants::dict_keys`]).
pub(super) fn init_left_on(args: &str, constants: &ModuleConstants) -> bool {
    keyword_bool(args, "init").unwrap_or_else(|| {
        PassedFlag::of_args(args, "init", constants).or(Some(true)) == Some(true)
    })
}

/// [`ModuleDecls::copy_registrations`]: the classes `copyreg.pickle(C, ...)` and
/// `copyreg.dispatch_table[C] = ...` name in any function of the module.
pub(super) fn copy_registrations(input: &ModuleInput<'_>, decls: &ModuleDecls) -> SmallSet<String> {
    let mut out = SmallSet::new();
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
) -> SmallMap<String, SmallSet<String>> {
    let mut out: SmallMap<String, SmallSet<String>> = SmallMap::new();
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
    bound: &SmallMap<String, SmallSet<String>>,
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
) -> SmallMap<String, SmallSet<String>> {
    let mut out: SmallMap<String, SmallSet<String>> = SmallMap::new();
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
