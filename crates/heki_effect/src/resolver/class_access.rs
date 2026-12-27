//! Attribute reads, writes, constructor store checks, and exact-binding helpers on instances of a
//! class: exact-class checks stay on the class's MRO without walking subclasses, while open-
//! receiver checks share cached class-wide facts across functions, siblings, and attributes on
//! `ProjectDecls`.

use std::borrow::Cow;
use std::cell::OnceCell;
use std::collections::VecDeque;
use std::sync::Arc;

use heki_ast::Span;
use heki_ir::walk::{Budget, Visit, reach};
use heki_ir::{BlockId, InstKind, Terminator, VarId};
use heki_semantic::mangling;
use rustc_hash::{FxHashMap, FxHashSet};

use super::accessors::{AccessOn, Runs};
use super::{
    Asker, AttrRead, BodyBindings, Chase, ClassDecl, ContainerFamily, EVERY_STORE, FnShape,
    FromImport, KeptAnswers, KeyKind, MADE, MethodOwner, ModuleDecls, ModuleInput, NewInstance,
    PLAIN_BASES, ProjectDecls, StarBinding, TypeCtx, member_fqn, runtime_builtin, typing_alias,
    unread_base,
};
use crate::FuncKey;

/// The class the base `base` of a class statement is at run time: the builtin container a
/// `typing` alias names (`Dict[str, int]`), or the one `TypedDict` and `NamedTuple` stand for
/// ([`runtime_builtin`]).
pub(super) fn base_at_run_time(base: &str) -> Cow<'_, str> {
    match base.strip_prefix("typing.").and_then(typing_alias) {
        Some(builtin) => format!("builtins.{builtin}").into(),
        None => runtime_builtin(base).unwrap_or(base).into(),
    }
}

/// How a class or module receiver reference was read at a construction site, separating bare
/// global/local lookups inside the reader's module from attribute reads on a bare global receiver
/// (carrying the reader module's name length), direct `from mod import cls` imports, and attribute
/// reads off a locally imported module receiver.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ClassRead {
    BareGlobal,
    BareAttr(usize),
    DirectImport,
    ImportedAttr,
}

/// The unchased name a module receiver variable is read under, plus how its root was read.
pub(crate) fn module_receiver_read(
    cx: &TypeCtx<'_>,
    shape: &FnShape<'_>,
    recv: VarId,
) -> Option<(String, ClassRead)> {
    let mut attrs: Vec<&str> = Vec::new();
    let mut cur = recv;
    loop {
        let inst = shape.inst(shape.copy_root(cur))?;
        match &inst.kind {
            InstKind::LoadGlobal { name, .. } | InstKind::LoadName { name, .. } => {
                let mut fqn = format!("{}.{name}", cx.module_name());
                for a in attrs.iter().rev() {
                    fqn.push('.');
                    fqn.push_str(a);
                }
                return Some((fqn, ClassRead::BareAttr(cx.module_name().len())));
            }
            InstKind::Import { .. } => {
                let mut fqn = cx.import_target(inst.span)?.to_owned();
                for a in attrs.iter().rev() {
                    fqn.push('.');
                    fqn.push_str(a);
                }
                return Some((fqn, ClassRead::ImportedAttr));
            }
            InstKind::AttrLoad { obj, attr, .. } if attrs.len() < 7 => {
                attrs.push(attr.as_str());
                cur = *obj;
            }
            _ => return None,
        }
    }
}

/// The name the class object `callee` is read under, plus how it was read (bare global/local in
/// the current module, direct `from mod import cls`, or attribute read on an imported module).
pub(crate) fn class_read<'n>(
    cx: &TypeCtx<'_>,
    shape: &FnShape<'_>,
    callee: VarId,
    named: impl Fn(VarId) -> Option<&'n str>,
) -> Option<(String, ClassRead)> {
    let inst = shape.inst(shape.copy_root(callee))?;
    match &inst.kind {
        InstKind::LoadGlobal { name, .. } | InstKind::LoadName { name, .. } => Some((
            format!("{}.{name}", cx.module_name()),
            ClassRead::BareGlobal,
        )),
        InstKind::Import { .. } => cx
            .import_target(inst.span)
            .map(|t| (t.to_owned(), ClassRead::DirectImport)),
        InstKind::MakeClosure { .. } => {
            named(callee).map(|n| (n.to_owned(), ClassRead::BareGlobal))
        }
        InstKind::AttrLoad { obj, attr, .. } => named(*obj)
            .filter(|m| cx.project.module(m).is_some())
            .and_then(|_| module_receiver_read(cx, shape, *obj))
            .map(|(base, form)| (format!("{base}.{attr}"), form)),
        _ => None,
    }
}

/// Record module-body exactness flags (`maybe_unbound` and `after_hook`) on `decls`: bindings or
/// star imports whose block does not dominate module completion, or whose exception handler may
/// still allow the module body to return normally, enter `maybe_unbound`; unconditional bindings
/// that only run after the module's first `__getattr__` or star import enter `after_hook`.
pub(super) fn record_exact_binding_flags(
    input: &ModuleInput<'_>,
    bindings: &BodyBindings<'_>,
    stars: &[(Span, String)],
    decls: &mut ModuleDecls,
) {
    let body = input.ir.function(input.ir.module_fn);
    let reaches_return = OnceCell::new();
    let exc_may_complete = |bb: BlockId| {
        let Some(handler) = body.block(bb).exc_target else {
            return false;
        };
        reaches_return
            .get_or_init(|| {
                let budget = Budget::of_function("class_access::exc_may_complete", body);
                let starts = body
                    .blocks
                    .iter()
                    .filter(|b| matches!(b.terminator, Terminator::Return(_)))
                    .map(|b| b.id);
                let mut reached = FxHashSet::default();
                let outcome = reach(
                    &budget,
                    starts,
                    |b, next| next.extend(bindings.shape.preds(b).iter().copied()),
                    |b| {
                        reached.insert(b);
                        Visit::<()>::Expand
                    },
                );
                (!outcome.is_open()).then_some(reached)
            })
            .as_ref()
            .is_none_or(|reached| reached.contains(&handler))
    };
    let always_completes =
        |bb: BlockId| bindings.last().always_runs(&bindings.shape, bb) && !exc_may_complete(bb);
    let getattr_start = decls
        .binds("__getattr__")
        .then(|| {
            body.blocks
                .iter()
                .flat_map(|bb| &bb.insts)
                .filter_map(|i| match &i.kind {
                    InstKind::StoreGlobal { name, .. } if name == "__getattr__" => {
                        Some(i.span.start)
                    }
                    _ => None,
                })
                .chain(bindings.first_binding("__getattr__"))
                .min()
        })
        .flatten();
    let first_hook = getattr_start
        .into_iter()
        .chain(stars.first().map(|(span, _)| span.start))
        .min();
    let always_before = |name: &str, before: Option<u32>| {
        bindings.by_name.get(name).is_some_and(|binds| {
            binds
                .at
                .iter()
                .any(|&(bb, at)| before.is_none_or(|h| at < h) && always_completes(bb))
        })
    };
    let mut maybe: Vec<Box<str>> = Vec::new();
    let mut after: Vec<Box<str>> = Vec::new();
    for n in decls
        .classes
        .keys()
        .filter(|q| !q.contains('.'))
        .chain(decls.imports.keys())
    {
        if !always_before(n, None) || decls.deleted_names.contains(n) {
            maybe.push(n.as_str().into());
        } else if first_hook.is_some() && !always_before(n, first_hook) {
            after.push(n.as_str().into());
        }
    }
    if !stars.is_empty() {
        let mut cond_star = false;
        let mut post_hook_star = false;
        for &(bb, span) in &input.ir.star_imports {
            if input.semantic.in_type_checking(span.start) {
                continue;
            }
            if !always_completes(bb) {
                cond_star = true;
            } else if first_hook.is_some_and(|h| span.start > h) {
                post_hook_star = true;
            }
        }
        if cond_star {
            maybe.push("*".into());
        }
        if post_hook_star {
            after.push("*".into());
        }
    }
    if !decls.aliases.is_empty() {
        let alias_stores: FxHashMap<&str, (BlockId, u32)> = body
            .blocks
            .iter()
            .flat_map(|bb| bb.insts.iter().map(move |i| (bb.id, i)))
            .filter_map(|(bb, i)| match &i.kind {
                InstKind::StoreGlobal { name, .. } if decls.aliases.contains_key(name) => {
                    Some((name.as_str(), (bb, i.span.start)))
                }
                _ => None,
            })
            .collect();
        for name in decls.aliases.keys() {
            match alias_stores.get(name.as_str()) {
                Some(&(bb, at)) if always_completes(bb) && !decls.deleted_names.contains(name) => {
                    if first_hook.is_some_and(|hook_at| at > hook_at) {
                        after.push(name.as_str().into());
                    }
                }
                _ => maybe.push(name.as_str().into()),
            }
        }
    }
    maybe.sort();
    maybe.dedup();
    after.sort();
    after.dedup();
    if !maybe.is_empty() {
        decls.sparse.get_or_insert_with(Box::default).maybe_unbound = maybe.into();
    }
    if !after.is_empty() {
        decls.sparse.get_or_insert_with(Box::default).after_hook = after.into();
    }
}

/// Key of [`ProjectDecls::attr_reads`], separating public [`AttrRead`] entries from class-level
/// read-hook, global read-hook, per-class blocked-write, and family-level store caches without
/// string sentinels.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) enum AttrReadKey {
    Attr(String, String, Asker),
    ClassHooks(String, Asker),
    GlobalHooks(Asker),
    ClassOwnBlocked(String),
    ClassWriteFacts(String),
    ExactWriteFacts(String),
    ModuleStarNames(String),
    StarSourcesNames(Box<[String]>),
    MergedBlocked(Box<[String]>),
}

/// Cached entry in [`ProjectDecls::attr_reads`]. Private to the resolver so public [`AttrRead`]
/// only carries fields accurately populated by [`ProjectDecls::attr_read`].
#[derive(Debug, Clone, Default)]
pub(super) struct KeptAttrRead {
    pub(super) read: AttrRead,
    pub(super) flag: bool,
    pub(super) names: Arc<[String]>,
    pub(super) blocked: Arc<[Arc<[String]>]>,
}

/// The answers [`ProjectDecls`] keeps about the instances of a class, cleared with the indexes
/// they read ([`ProjectDecls::forget_class_reads`]).
#[derive(Debug, Default)]
pub(super) struct KeptInstances {
    /// Of [`ProjectDecls::outside_instances`], by class.
    pub(super) outside: KeptAnswers<String, Option<Arc<[String]>>>,
    /// Of [`ProjectDecls::below`], by class.
    pub(super) below: KeptAnswers<(String, Asker), super::instance_tests::Below>,
    /// Of [`ProjectDecls::special_method_owner`], by class and name.
    pub(super) special_methods: KeptAnswers<(String, String), MethodOwner>,
    /// Of [`ProjectDecls::instances_share`], by class and name.
    shared: KeptAnswers<(String, String), bool>,
    /// Of [`ProjectDecls::access_runs`], by class and name.
    pub(super) runs: KeptAnswers<(String, String, AccessOn), Option<Runs>>,
}

impl ProjectDecls {
    /// Merge `names` (canonical class fqns) into one sorted, deduplicated `Arc<[String]>` cached
    /// on `self.attr_reads` so sibling families sharing the same bases reuse one merged set via
    /// `Arc::clone` instead of copying ancestor attributes per sibling.
    fn merged_blocked_attrs(&self, mut names: Vec<String>) -> Arc<[String]> {
        names.sort();
        names.dedup();
        let key = AttrReadKey::MergedBlocked(names.clone().into_boxed_slice());
        self.kept(&self.attr_reads, key, || {
            let mut merged = Vec::new();
            for c in &names {
                merged.extend(self.own_blocked_write_attrs(c).iter().cloned());
            }
            merged.sort();
            merged.dedup();
            KeptAttrRead {
                names: merged.into(),
                ..KeptAttrRead::default()
            }
        })
        .names
    }

    /// Pack blocked-attribute slices for `class` and `classes`: keeps `class`'s own blockers and
    /// every large (`> SMALL_LIMIT`) ancestor, mixin, or subclass shared directly via `Arc::clone`
    /// (never copying large sets into sibling or overlapping base families), and caches merged
    /// sets only when small ancestors or proper subclasses exceed `MERGE_THRESHOLD`. When `exact`
    /// is true, `classes` is `class`'s own MRO, so subclass enumeration is skipped to avoid
    /// recording subclass dependencies on exact instances.
    fn pack_blocked_for(
        &self,
        class: &str,
        classes: &[String],
        exact: bool,
    ) -> Arc<[Arc<[String]>]> {
        const MERGE_THRESHOLD: usize = 8;
        const SMALL_LIMIT: usize = 16;
        let own = self.own_blocked_write_attrs(class);
        let mut packed: Vec<Arc<[String]>> = Vec::new();
        if !own.is_empty() {
            packed.push(own);
        }
        let subs: FxHashSet<String> = if exact {
            FxHashSet::default()
        } else {
            self.subclasses_of(class, Asker::Tests)
                .into_iter()
                .collect()
        };
        let mut ancestor_small = Vec::new();
        let mut sub_small = Vec::new();
        for c in classes.iter().filter(|c| c.as_str() != class) {
            let s = self.own_blocked_write_attrs(c);
            if s.is_empty() {
                continue;
            }
            if s.len() > SMALL_LIMIT {
                packed.push(s);
            } else if subs.contains(c.as_str()) {
                sub_small.push((c, s));
            } else {
                ancestor_small.push((c, s));
            }
        }
        for group in [ancestor_small, sub_small] {
            if group.len() > MERGE_THRESHOLD {
                packed.push(
                    self.merged_blocked_attrs(group.into_iter().map(|(c, _)| c.clone()).collect()),
                );
            } else {
                packed.extend(group.into_iter().map(|(_, s)| s));
            }
        }
        packed.into()
    }

    /// Whether `fqn` or any project-module prefix of it strictly longer than `stop_len` (such as
    /// `pkg.backend` inside `pkg.backend.Client`) has a parent package attribute that may resolve
    /// to another object (`FromImport::Open`, a non-submodule binding, a conflicting earlier
    /// package binding, a rebound import, or a package `__getattr__` serving it).
    fn ambiguous_submodule_prefix_past(&self, fqn: &str, stop_len: usize) -> bool {
        let mut prefix = fqn;
        loop {
            if prefix.len() <= stop_len {
                return false;
            }
            if self.module(prefix).is_some()
                && prefix.rsplit_once('.').is_some_and(|(pkg, sub)| {
                    self.from_import(pkg, sub) != FromImport::Submodule
                        || self.module(pkg).is_some_and(|p| {
                            self.hook_may_serve(p, sub)
                                || self.is_multi_store(p, sub)
                                || p.rebound_imports
                                    .as_deref()
                                    .is_some_and(|r| r.contains(sub))
                        })
                })
            {
                return true;
            }
            let Some((parent, _)) = prefix.rsplit_once('.') else {
                return false;
            };
            prefix = parent;
        }
    }

    /// [`Self::ambiguous_submodule_prefix_past`] checking every project-module prefix of `fqn`.
    pub(super) fn ambiguous_submodule_prefix(&self, fqn: &str) -> bool {
        self.ambiguous_submodule_prefix_past(fqn, 0)
    }

    /// [`Self::ambiguous_submodule_prefix`] on `target` expanded with an optional dotted suffix.
    pub(super) fn ambiguous_expanded(&self, target: &str, tail: Option<&str>) -> bool {
        match tail {
            Some(t) => self.ambiguous_submodule_prefix(&super::member_fqn(target, t)),
            None => self.ambiguous_submodule_prefix(target),
        }
    }

    /// Whether `name` is recorded in `m`'s [`super::SparseDecls::maybe_unbound`] (sorted).
    pub(super) fn is_maybe_unbound(&self, m: &ModuleDecls, name: &str) -> bool {
        m.sparse.as_deref().is_some_and(|s| {
            s.maybe_unbound
                .binary_search_by(|n| n.as_ref().cmp(name))
                .is_ok()
        })
    }

    /// Whether `name` is recorded in `m`'s [`super::SparseDecls::after_hook`] (sorted).
    pub(super) fn is_after_hook(&self, m: &ModuleDecls, name: &str) -> bool {
        m.sparse.as_deref().is_some_and(|s| {
            s.after_hook
                .binary_search_by(|n| n.as_ref().cmp(name))
                .is_ok()
        })
    }

    /// Whether `name` is recorded in `m`'s [`super::SparseDecls::multi_store_aliases`] (sorted).
    pub(super) fn is_multi_store(&self, m: &ModuleDecls, name: &str) -> bool {
        m.sparse.as_deref().is_some_and(|s| {
            s.multi_store_aliases
                .binary_search_by(|a| a.as_ref().cmp(name))
                .is_ok()
        })
    }

    /// [`Self::canonical_value`] for a class construction read under `fqn` in the code `asker`
    /// names (`read` records whether the read is a bare global/local lookup inside the reader's
    /// own module, a direct `from mod import cls` import, or an attribute lookup on an imported
    /// module receiver): follows unambiguous static module aliases bound once when the module has
    /// no star import or dynamic globals, nothing statically rebinds the alias or what it reads
    /// through, the terminal target is not nested inside a class body, and no module `__getattr__`
    /// or earlier star import may supply an externally read binding.
    pub(crate) fn exact_value(&self, fqn: &str, read: ClassRead, asker: Asker) -> Option<String> {
        let check_prefix = match read {
            ClassRead::ImportedAttr => Some(0),
            ClassRead::BareAttr(stop) => Some(stop),
            ClassRead::BareGlobal | ClassRead::DirectImport => None,
        };
        if check_prefix.is_some_and(|stop| self.ambiguous_submodule_prefix_past(fqn, stop)) {
            return None;
        }
        let bare_global = matches!(read, ClassRead::BareGlobal | ClassRead::BareAttr(_));
        let found = self.follow(fqn, Chase::Exact(asker, bare_global))?;
        let (m, rest) = self.split_module(&found.name)?;
        let nested_in_class = rest
            .rsplit_once('.')
            .is_some_and(|(owner, _)| m.classes.contains_key(owner));
        let external_read = match read {
            ClassRead::BareGlobal => found.name != fqn,
            ClassRead::BareAttr(stop) => found.name != fqn || m.module_name.len() > stop,
            ClassRead::DirectImport | ClassRead::ImportedAttr => true,
        };
        let earlier_star = (self.is_maybe_unbound(m, rest) || self.is_after_hook(m, rest))
            && self.star_may_serve(m, rest);
        (!nested_in_class && !earlier_star && !(external_read && self.getattr_may_serve(m, rest)))
            .then_some(found.name)
    }

    /// Whether `read` names `made` unambiguously ([`Self::exact_value`]) and constructs it alone
    /// ([`Self::holds_class_alone`], [`Self::constructs_exactly`]).
    pub(crate) fn names_class_exactly(
        &self,
        read: &str,
        form: ClassRead,
        made: &str,
        asker: Asker,
    ) -> bool {
        self.exact_value(read, form, asker).as_deref() == Some(made)
            && self.holds_class_alone(made, asker)
            && self.constructs_exactly(made, asker)
    }

    /// Whether calling the project class `class` by name makes an instance of exactly that class
    /// (`Inferred::exact`): no project class along its MRO binds `__new__`, in its body or after
    /// it, and no metaclass is custom ([`Self::construction_is_open`]; either may return an
    /// instance of another class, a subclass picked by the arguments), and the project binds the
    /// name to no other object ([`Self::call_rebound`]). For a call in the code `asker` names.
    pub(crate) fn constructs_exactly(&self, class: &str, asker: Asker) -> bool {
        let class = self.canonical(class);
        self.kept(
            &self.new_instances,
            (NewInstance::Exact, class.clone(), asker),
            || {
                self.is_project_class(&class)
                    && !self.kept_mro(&class, Chase::Reexports).switched
                    && !self.call_rebound(&class, asker)
                    && !self.construction_is_open(&class, asker)
                    && !self.has_unproven_class_decorator(&class, asker)
            },
        )
    }

    /// Resolve an unchased module-level constructor reference `read` from a nested `__init__`
    /// allocation to its canonical project class when the binding is proven to hold that class
    /// alone, together with whether the class constructs exact instances.
    pub(crate) fn nested_instance_target(
        &self,
        read: &str,
        asker: Asker,
    ) -> Option<(Box<str>, bool)> {
        let class = self.exact_value(read, ClassRead::BareGlobal, asker)?;
        if !self.is_project_class(&class) || !self.holds_class_alone(&class, asker) {
            return None;
        }
        let exact = self.constructs_exactly(&class, asker);
        Some((class.into(), exact))
    }

    /// Whether `m`'s own or star-imported `__getattr__` may serve `name`, assuming `name` may be
    /// absent from `m.__dict__`.
    pub(super) fn hook_may_serve(&self, m: &ModuleDecls, name: &str) -> bool {
        if !m.binds("__getattr__") {
            return !matches!(self.star_binding(m, "__getattr__"), StarBinding::Unbound);
        }
        self.read(|k| {
            k.note(
                KeyKind::GrownGlobal,
                &format!("{}.__getattr__", m.module_name),
            )
        });
        if self.getattr_open.contains(&m.module_name)
            || (m.star_imports.is_some()
                && !matches!(self.stars_binding(m, "__getattr__"), StarBinding::Unbound))
        {
            return true;
        }
        !m.lazy_listing.as_deref().is_some_and(|l| {
            l.closed
                && l.served.binary_search_by(|s| s.as_str().cmp(name)).is_err()
                && l.may_serve_bound
                    .binary_search_by(|s| s.as_str().cmp(name))
                    .is_err()
        })
    }

    /// All names that the transitive star-import roots `stars` may bind (`flag = true` when an
    /// external, unread, or over-depth/over-budget star source may bind any name), keyed by
    /// `stars` so importers sharing the same star sources share one immutable `Arc<[String]>` and
    /// back-edges to an importer still include its own exports.
    fn star_sources_names(&self, stars: &[String]) -> KeptAttrRead {
        const STAR_NAME_CAP: usize = 4_096;
        let key = AttrReadKey::StarSourcesNames(stars.into());
        self.kept(&self.attr_reads, key, || {
            let mut visited: FxHashSet<String> = FxHashSet::default();
            let mut queue: VecDeque<(String, usize)> =
                stars.iter().map(|s| (s.clone(), 1)).collect();
            let mut names: Vec<String> = Vec::new();
            let mut open = false;
            while let Some((src, depth)) = queue.pop_front() {
                if !visited.insert(src.clone()) {
                    continue;
                }
                let Some(s) = self.module(&src).filter(|s| !s.unread) else {
                    open = true;
                    break;
                };
                let mut push_name = |name: &String| -> bool {
                    if names.len() >= STAR_NAME_CAP {
                        open = true;
                        return false;
                    }
                    names.push(name.clone());
                    true
                };
                if let Some(exports) = s.exports.as_deref() {
                    exports.iter().all(&mut push_name);
                } else {
                    let allow_private = s.binds("__all__");
                    let keep =
                        |n: &&String| !n.contains('.') && (allow_private || !n.starts_with('_'));
                    s.imports
                        .keys()
                        .chain(s.aliases.keys())
                        .chain(s.classes.keys())
                        .chain(s.functions.keys())
                        .chain(
                            s.unknown_globals
                                .iter()
                                .filter(|n| !s.type_checking_only.contains(*n)),
                        )
                        .filter(keep)
                        .all(&mut push_name);
                    if !open && let Some(nested) = s.star_imports.as_deref() {
                        if depth >= super::MAX_STAR_IMPORT_DEPTH {
                            open = true;
                        } else {
                            queue.extend(nested.iter().map(|n| (n.clone(), depth + 1)));
                        }
                    }
                }
                if open {
                    break;
                }
            }
            if open {
                return KeptAttrRead {
                    flag: true,
                    ..KeptAttrRead::default()
                };
            }
            names.sort();
            names.dedup();
            KeptAttrRead {
                names: names.into(),
                ..KeptAttrRead::default()
            }
        })
    }

    /// Constant-size per-module lookup into [`Self::star_sources_names`] so repeated checks on a
    /// module with many star imports never clone or hash `stars` on cache hits.
    fn module_star_names(&self, m: &ModuleDecls, stars: &[String]) -> KeptAttrRead {
        let key = AttrReadKey::ModuleStarNames(m.module_name.clone());
        self.kept(&self.attr_reads, key, || self.star_sources_names(stars))
    }

    /// Whether any star import of `m` (external or project) may supply `name`.
    fn star_may_serve(&self, m: &ModuleDecls, name: &str) -> bool {
        let Some(stars) = m.star_imports.as_deref() else {
            return false;
        };
        let indexed = self.module_star_names(m, stars);
        indexed.flag
            || (indexed
                .names
                .binary_search_by(|s| s.as_str().cmp(name))
                .is_ok()
                && !matches!(self.stars_binding(m, name), StarBinding::Unbound))
    }

    /// Whether an external read of `name` on `m` may observe a module-level `__getattr__` (own or
    /// star-imported) or an earlier star import binding: false when `name` is definitely bound
    /// before any hook or star import on every normal path of `m`'s body, or when neither
    /// `__getattr__` nor any star import on `m` (including external star imports) can supply
    /// `name`.
    pub(super) fn getattr_may_serve(&self, m: &ModuleDecls, name: &str) -> bool {
        (self.is_maybe_unbound(m, name) || self.is_after_hook(m, name))
            && (self.hook_may_serve(m, name) || self.star_may_serve(m, name))
    }

    /// Whether a `StarBinding::Bound` resolution of `name` on `m` cannot be certified exact:
    /// multiple star imports on `m` (which `sources_bind` may coalesce across differing origins),
    /// a nested star re-export, or a source module where `name` may be unbound or served by
    /// `__getattr__`.
    pub(super) fn star_target_uncertain(&self, m: &ModuleDecls, name: &str) -> bool {
        let Some([src]) = m.star_imports.as_deref() else {
            return true;
        };
        self.module(src).is_none_or(|src_m| {
            src_m.star_imports.is_some()
                || self.is_maybe_unbound(src_m, name)
                || self.getattr_may_serve(src_m, name)
        })
    }

    /// Whether any class along the canonical `class`'s MRO carries an unresolved decorator or a
    /// project decorator whose direct static binding cannot be proven to return its first
    /// parameter unchanged: rejects unresolved/conditional decorators, replacement functions,
    /// decorator factories, project methods / `@staticmethod` decorators, decorators in modules
    /// with star imports or rebound imports, competing class definitions, assignment aliases,
    /// cross-module `__getattr__` hooks or ambiguous submodule prefixes, and rebound decorators.
    /// Known external decorators (such as `@dataclass` or `@typing.final`) are allowed under R1.
    pub(super) fn has_unproven_class_decorator(&self, class: &str, asker: Asker) -> bool {
        self.mro(class).iter().any(|c| {
            let cm = self.split_module(c).map(|(cm, _)| cm);
            self.class(c).is_some_and(|decl| {
                decl.unresolved_decorator
                    || decl.decorators.iter().any(|d| {
                        d.head.is_empty()
                            || self.split_module(&d.head).is_some_and(|(m, q)| {
                                let defining_open = cm.is_some_and(|cm| {
                                    cm.star_imports.is_some()
                                        || cm.binds_unnamed
                                        || cm.rebound_by_statement.is_some()
                                        || cm.rebound_imports.is_some()
                                });
                                let cross_module =
                                    cm.is_none_or(|cm| cm.module_name != m.module_name);
                                let proven_identity = !d.called
                                    && !defining_open
                                    && m.star_imports.is_none()
                                    && !m.binds_unnamed
                                    && m.rebound_by_statement.is_none()
                                    && !m.type_checking_functions.contains(q)
                                    && !m.classes.contains_key(q)
                                    && !m.imports.contains_key(q)
                                    && !m.aliases.contains_key(q)
                                    && !m.alias_paths.contains_key(q)
                                    && !(cross_module
                                        && (m.binds("__getattr__")
                                            || self.ambiguous_submodule_prefix(&d.head)))
                                    && self.holds_definition(&d.head, asker)
                                    && m.functions.get(q).is_some_and(|f| {
                                        !f.is_method && f.returns_param == Some((0, None))
                                    });
                                !proven_identity
                            })
                    })
            })
        })
    }

    /// Whether the module-level alias `name` -> `target` (expanded with `tail`, if any) of `m` is
    /// guaranteed to hold its single static target in the code `asker` names; `check_getattr` is
    /// false for a bare global lookup inside `m`, where Python never calls `m.__getattr__`.
    pub(super) fn stable_exact_alias(
        &self,
        m: &ModuleDecls,
        name: &str,
        target: &str,
        tail: Option<&str>,
        check_getattr: bool,
        asker: Asker,
    ) -> bool {
        !m.classes.contains_key(name)
            && !m.functions.contains_key(name)
            && !self.is_maybe_unbound(m, name)
            && !self.is_multi_store(m, name)
            && m.star_imports.is_none()
            && m.rebound_by_statement.is_none()
            && !m.binds_unnamed
            && !(check_getattr && self.getattr_may_serve(m, name))
            && !self.alias_rebound(&m.module_name, name, asker)
            && !self.alias_through_param_store(m, name, asker)
            && !self.ambiguous_expanded(target, tail)
    }

    /// Sorted attribute names blocked from plain instance writes on the single canonical class
    /// `class` itself (properties and non-plain `code_attrs`), cached once per class so sibling
    /// subclasses share their ancestor's blocked-attribute set without rescanning or copying it.
    fn own_blocked_write_attrs(&self, class: &str) -> Arc<[String]> {
        let key = AttrReadKey::ClassOwnBlocked(class.to_owned());
        self.kept(&self.attr_reads, key, || {
            self.read(|k| k.note(KeyKind::ClassFact, class));
            let mut blocked: Vec<String> = self
                .class(class)
                .into_iter()
                .flat_map(|d| {
                    let plain_function = |attr: &str| {
                        self.own_method(class, attr)
                            .and_then(|k| self.function_decl(&k))
                            .is_some_and(|f| f.called_as_defined || f.is_property)
                    };
                    d.properties
                        .iter()
                        .chain(
                            d.code_attrs
                                .iter()
                                .filter(move |attr| !plain_function(attr)),
                        )
                        .cloned()
                })
                .collect();
            blocked.sort();
            blocked.dedup();
            KeptAttrRead {
                names: blocked.into(),
                ..KeptAttrRead::default()
            }
        })
        .names
    }

    /// Shared cached write-facts computation for `class` across `classes` (either `value_classes`
    /// for open receivers or `class`'s own MRO for exact receivers): `flag` records whether every
    /// class lacks `__setattr__`/`__delattr__`, custom metaclasses, unknown external bases, and
    /// model config/keywords on a catalog-stored base; `blocked` holds sorted slices packed by
    /// [`Self::pack_blocked_for`].
    fn write_facts_for(
        &self,
        key: AttrReadKey,
        class: &str,
        exact: bool,
        classes: impl FnOnce() -> Vec<String>,
        catalog_stores: impl Fn(&str) -> bool,
    ) -> KeptAttrRead {
        self.kept(&self.attr_reads, key, || {
            let classes = classes();
            let hooks = &["__setattr__", "__delattr__"];
            let decls = || classes.iter().filter_map(|c| self.class(c));
            let catalog_base = |d: &ClassDecl| {
                d.bases.iter().any(|b| {
                    let base = self.canonical(b);
                    !self.is_project_class(&base) && catalog_stores(&base)
                })
            };
            let stores_plainly = self.binds_none_among(class, &classes, hooks, &catalog_stores)
                && (!decls().any(catalog_base)
                    || decls().all(|d| !d.passes_keywords && !d.configures_model()));
            let blocked: Arc<[Arc<[String]>]> = if stores_plainly {
                self.pack_blocked_for(class, &classes, exact)
            } else {
                Arc::default()
            };
            KeptAttrRead {
                flag: stores_plainly,
                blocked,
                ..KeptAttrRead::default()
            }
        })
    }

    fn class_write_facts(
        &self,
        class: &str,
        catalog_stores: impl Fn(&str) -> bool,
    ) -> KeptAttrRead {
        self.write_facts_for(
            AttrReadKey::ClassWriteFacts(class.to_owned()),
            class,
            false,
            || self.value_classes(class),
            catalog_stores,
        )
    }

    fn exact_write_facts(
        &self,
        class: &str,
        catalog_stores: impl Fn(&str) -> bool,
    ) -> KeptAttrRead {
        self.write_facts_for(
            AttrReadKey::ExactWriteFacts(class.to_owned()),
            class,
            true,
            || {
                self.mro(class)
                    .iter()
                    .filter(|c| self.is_project_class(c))
                    .cloned()
                    .collect()
            },
            catalog_stores,
        )
    }

    fn facts_store_values(facts: &KeptAttrRead, attrs: &[&str]) -> bool {
        facts.flag
            && facts.blocked.iter().all(|set| {
                attrs
                    .iter()
                    .all(|attr| set.binary_search_by(|b| b.as_str().cmp(*attr)).is_err())
            })
    }

    /// Whether storing `stores` during `class`'s `__init__` chain writes directly into the
    /// instance: exact non-switched constructions share [`Self::exact_write_facts`] across the
    /// class's MRO, while conservative (`!exact` or switched) checks share
    /// [`Self::class_write_facts`] across extractors.
    pub(super) fn constructor_stores_plain(
        &self,
        class: &str,
        exact: bool,
        stores: &[&str],
        catalog_stores: impl Fn(&str) -> bool,
    ) -> bool {
        let class = self.canonical(class);
        let facts = if exact && !self.kept_mro(&class, Chase::Reexports).switched {
            self.exact_write_facts(&class, catalog_stores)
        } else {
            self.class_write_facts(&class, catalog_stores)
        };
        Self::facts_store_values(&facts, stores)
    }

    /// Whether the instances of the project class `class` share the container they read as `attr`:
    /// a class body binds it, and no code stores the name on an instance of a class theirs may be.
    /// A base outside the project may give each instance its own.
    pub(crate) fn instances_share(&self, class: &str, attr: &str) -> bool {
        let class = self.canonical(class);
        let own = |c: &String| {
            self.class(c).is_some_and(|d| {
                self.bound_on_instances(c, d, attr, Asker::Tests)
                    || d.rebound_attrs.contains_key(attr)
            })
        };
        let shared = |c: &String| {
            let made = (self.class(c)?.named_attrs.get(attr)?.body_call).as_deref();
            made.and_then(ContainerFamily::of)
        };
        let key = (class.clone(), attr.to_owned());
        self.kept(&self.kept_instances.shared, key, || {
            !class.contains("<locals>")
                && self.mro(&class).iter().find_map(shared).is_some()
                && self.attr_read(&class, attr).unread_bases.is_empty()
                && !self.value_classes(&class).iter().any(own)
        })
    }

    /// Those of [`Self::methods_of`] that the class `class` holds under `name` (`_C__cache` of
    /// `def __cache` in `C`), looked up by name, in the same order.
    pub fn methods_held_as(&self, class: &str, name: &str) -> Vec<FuncKey> {
        let defined = self.split_module(class);
        let Some((module, holder)) = defined.filter(|(_, rest)| !rest.starts_with(MADE)) else {
            return Vec::new();
        };
        let own_name = holder.rsplit('.').next().unwrap_or(holder);
        let private = mangling::unmangle(own_name, name);
        let written = std::iter::once(name).chain(private);
        let mut held: Vec<String> = written
            .map(|written| member_fqn(holder, written))
            .filter(|qualname| mangling::member_name(qualname) == name)
            .filter(|qualname| module.functions.contains_key(qualname))
            .collect();
        held.sort_unstable();
        (held.into_iter())
            .map(|qualname| FuncKey {
                module: module.module_name.clone(),
                qualname,
            })
            .collect()
    }

    /// The `__call__` of the project that the metaclass of the class `class` has, which a call
    /// of the class runs.
    pub(crate) fn metaclass_call(&self, class: &str) -> Option<FuncKey> {
        let meta = self.mro(class).iter().find_map(|c| {
            self.read(|k| k.note(KeyKind::ClassFact, c));
            self.class(c)?.metaclass.clone()
        })?;
        self.mro_definition(&self.canonical(&meta), "__call__", false)
    }

    /// Whether storing or deleting `attr` on a value of the class `class` changes that
    /// instance's own attribute, or raises, on every class the value may be under R2: no class
    /// along their MROs defines `__setattr__` or `__delattr__`, binds `attr` to a property or to
    /// anything that may be a descriptor (`ClassDecl::code_attrs`), or has a metaclass heki does
    /// not know, and every class outside the project is a plain base or one whose `__setattr__`
    /// the ecosystem catalog says stores on the instance (`catalog_stores`: R3,
    /// `pydantic.BaseModel`); and nothing may bind a hook on one after its body
    /// ([`Self::bound_after_body`]). A strict form of [`Self::attr_write_runs_code`]'s question,
    /// for an exact claim.
    pub fn attr_store_on_instance(
        &self,
        class: &str,
        attr: &str,
        catalog_stores: impl Fn(&str) -> bool,
    ) -> bool {
        self.binds_none_of(class, &["__setattr__", "__delattr__"], &catalog_stores)
            && !self.value_classes(class).iter().any(|c| {
                self.read(|k| k.note(KeyKind::ClassFact, c));
                self.class(c)
                    .is_some_and(|d| d.properties.contains(attr) || d.code_attrs.contains(attr))
            })
    }

    /// Whether storing or deleting each of `attrs` on a value of the project class `class` runs
    /// no code on every class it may be under R2: as [`Self::attr_store_on_instance`], except
    /// that a class body may bind the name to a function it defines that no decorator replaces
    /// (a method, which an instance's own attribute shadows) or that is a getter without a
    /// setter or deleter (`FunctionDecl::is_property`: a `property` raises, a cached property's
    /// value is the instance's own attribute).
    pub(crate) fn attr_write_runs_no_code(
        &self,
        class: &str,
        attrs: &[&str],
        catalog_stores: impl Fn(&str) -> bool,
    ) -> bool {
        let class = self.canonical(class);
        let classes = self.value_classes(&class);
        self.writes_run_no_code_among(&class, &classes, attrs, catalog_stores)
    }

    /// [`Self::attr_write_runs_no_code`] of the canonical `class`, with `classes` the classes an
    /// instance of it may be.
    fn writes_run_no_code_among(
        &self,
        class: &str,
        classes: &[String],
        attrs: &[&str],
        catalog_stores: impl Fn(&str) -> bool,
    ) -> bool {
        let plain_function = |c: &str, attr: &str| {
            self.own_method(c, attr)
                .and_then(|k| self.function_decl(&k))
                .is_some_and(|f| f.called_as_defined || f.is_property)
        };
        let hooks = &["__setattr__", "__delattr__"];
        self.binds_none_among(class, classes, hooks, &catalog_stores)
            && classes.iter().all(|c| {
                self.read(|k| k.note(KeyKind::ClassFact, c));
                self.class(c).is_some_and(|d| {
                    attrs.iter().all(|attr| {
                        !d.properties.contains(*attr)
                            && (!d.code_attrs.contains(*attr) || plain_function(c, attr))
                    })
                })
            })
    }

    /// Whether storing or deleting `attr` on an instance of the project class `class` raises
    /// instead of writing ([`Self::instance_refuses`]): when `exact` is true, only `class`'s own
    /// MRO is checked; otherwise every project subclass the code `asker` names is checked too. A
    /// base of the class that is one candidate ([`ClassDecl::candidate_bases`]) proves nothing;
    /// `object.__setattr__` gets past the class's own refusal, so this is the answer for a plain
    /// store, `setattr` and `delattr` only.
    pub fn store_raises_on(&self, class: &str, exact: bool, attr: &str, asker: Asker) -> bool {
        let class = self.canonical(class);
        self.is_project_class(&class)
            && !self.passes_candidate_base(&self.mro(&class), asker)
            && self.instance_refuses(&class, attr, asker)
            && (exact
                || (self.subclasses_of(&class, asker).iter())
                    .all(|c| self.instance_refuses(c, attr, asker)))
    }

    /// Whether storing `attr` on a value of the project class `class` binds the instance's own
    /// attribute to the value itself and runs no code of the project, on every class it may be
    /// under R2: as [`Self::attr_write_runs_no_code`], and when one of those classes derives from
    /// a base the catalog says stores on the instance (`catalog_stores`), none of them configures
    /// it: binds a model configuration ([`ClassDecl::configures_model`]) or passes class keywords
    /// (`ClassDecl::passes_keywords`). With `validate_assignment`, `pydantic.BaseModel` stores a
    /// validated conversion and runs the project's validators, which may keep the value.
    pub(crate) fn attr_write_stores_value(
        &self,
        class: &str,
        attr: &str,
        catalog_stores: impl Fn(&str) -> bool,
    ) -> bool {
        self.attr_write_stores_value_on(class, false, attr, catalog_stores)
    }

    /// [`Self::attr_write_stores_value`] for an instance of `class`: when `exact` is true, the
    /// value is an instance of `class` itself (never a subclass), so only project classes along
    /// its MRO are checked; otherwise [`Self::class_write_facts`] shares the class-wide subclass
    /// check and its dependencies across all attributes.
    pub(crate) fn attr_write_stores_value_on(
        &self,
        class: &str,
        exact: bool,
        attr: &str,
        catalog_stores: impl Fn(&str) -> bool,
    ) -> bool {
        let class = self.canonical(class);
        let facts = if exact && !self.kept_mro(&class, Chase::Reexports).switched {
            self.exact_write_facts(&class, catalog_stores)
        } else {
            self.class_write_facts(&class, catalog_stores)
        };
        Self::facts_store_values(&facts, &[attr])
    }

    /// Whether reading `attr` on a value of the class `class` finds the value an instance
    /// stores there, as [`Self::plain_attr`] decides for project classes, with the classes
    /// outside the project along the MROs of every class the value may be (R2) plain bases or
    /// ones whose `__setattr__` the catalog says stores on the instance, which install no
    /// descriptor and define no `__getattribute__` (`catalog_stores`: `pydantic.BaseModel`).
    pub fn attr_read_finds_stored(
        &self,
        class: &str,
        attr: &str,
        catalog_stores: impl Fn(&str) -> bool,
    ) -> bool {
        self.attr_read_finds_stored_on(class, false, attr, catalog_stores)
    }

    /// Whether any project store binds `__getattribute__` or `__getattr__` through a receiver
    /// that may be a class object ([`Self::bound_on_classes`]). Cached once per `asker` in
    /// `self.attr_reads` so `on_classes_built` is scanned at most once across all classes and
    /// attributes.
    fn read_hooks_bound_on_classes(&self, asker: Asker) -> bool {
        let key = AttrReadKey::GlobalHooks(asker);
        self.kept(&self.attr_reads, key, || KeptAttrRead {
            flag: self.bound_on_classes("__getattribute__", asker)
                || self.bound_on_classes("__getattr__", asker),
            ..KeptAttrRead::default()
        })
        .flag
    }

    /// Class-level post-body read hooks and non-plain external bases across `value_classes` of
    /// the canonical `class`, cached once per class independently of the attribute name.
    fn class_read_hooks(&self, class: &str, asker: Asker) -> KeptAttrRead {
        let key = AttrReadKey::ClassHooks(class.to_owned(), asker);
        self.kept(&self.attr_reads, key, || {
            let mut flag = false;
            let mut external_bases = Vec::new();
            for c in self.value_classes_for(class, asker) {
                self.read(|k| k.note(KeyKind::ClassFact, &c));
                let Some(d) = self.class(&c) else { continue };
                flag = flag
                    || self.bound_on_class(&c, "__getattribute__", asker)
                    || self.bound_on_class(&c, "__getattr__", asker);
                for b in d.bases.iter().map(|b| self.canonical(b)) {
                    if !self.is_project_class(&b)
                        && !PLAIN_BASES.contains(&b.as_str())
                        && !external_bases.contains(&b)
                    {
                        external_bases.push(b);
                    }
                }
            }
            KeptAttrRead {
                flag,
                names: external_bases.into(),
                ..KeptAttrRead::default()
            }
        })
    }

    /// Where the special method `name` that Python looks up on the class of an instance of
    /// `class` comes from, over every class the instance may be under R2 ([`Self::value_classes`]),
    /// the one that may run the most. A class of the project defines it when it binds the name
    /// or has a metaclass heki does not know (which may add it); past them, a builtin type has
    /// the interpreter's own, `object` or a plain base `object`'s (a `NamedTuple` a tuple's, a
    /// `TypedDict` a dict's, [`runtime_builtin`]), and any other class outside the project may
    /// define it, as heki does not read it. Every
    /// base outside the project of a class the instance may be counts, wherever its MRO puts it.
    /// An instance of a nominal container ABC that is no project implementer is taken to run what
    /// the family's builtins run (a `Mapping` a `dict`'s), as R2 takes a `dict` that is a
    /// `defaultdict`; whether the family is closed is the caller's question
    /// ([`Self::established_abc`]). Every operation on a value asks, and an answer walks the
    /// subclasses of the class: it is kept.
    pub(crate) fn special_method_owner(&self, class: &str, name: &str) -> MethodOwner {
        let class = self.canonical(class);
        let key = (class.clone(), name.to_owned());
        self.kept(&self.kept_instances.special_methods, key, || {
            self.find_special_method_owner(&class, name)
        })
    }

    /// [`Self::special_method_owner`] of the canonical `class`.
    fn find_special_method_owner(&self, class: &str, name: &str) -> MethodOwner {
        let outside = |c: &str| {
            if matches!(c, "object" | "builtins.object")
                || PLAIN_BASES.contains(&c) && runtime_builtin(c).is_none()
            {
                MethodOwner::Object
            } else if c.starts_with("builtins.") || runtime_builtin(c).is_some() {
                MethodOwner::Builtin
            } else {
                MethodOwner::Library(c.to_owned())
            }
        };
        let mut owner = if self.is_project_class(class) {
            MethodOwner::Object
        } else if ContainerFamily::nominal_abc(class).is_some() {
            MethodOwner::Builtin
        } else {
            outside(class)
        };
        for c in self.value_classes(class) {
            self.read(|k| k.note(KeyKind::ClassFact, &c));
            let Some(d) = self.class(&c) else { continue };
            if d.custom_metaclass || d.members.contains(name) {
                return MethodOwner::Project;
            }
            for base in d.bases.iter().map(|b| self.canonical(b)) {
                if !self.is_project_class(&base) {
                    owner = owner.max(outside(&base));
                }
            }
        }
        owner
    }

    /// [`Self::attr_read_finds_stored`] for an instance of `class`: when `exact` is true, the
    /// value is an instance of `class` itself (never a subclass), so only its MRO is checked
    /// without reading subclasses.
    pub fn attr_read_finds_stored_on(
        &self,
        class: &str,
        exact: bool,
        attr: &str,
        catalog_stores: impl Fn(&str) -> bool,
    ) -> bool {
        let class = self.canonical(class);
        if !self.is_project_class(&class) || self.read_hooks_bound_on_classes(EVERY_STORE) {
            return false;
        }
        if exact && !self.kept_mro(&class, Chase::Reexports).switched {
            let mut declared = false;
            for c in self.mro(&class).iter() {
                self.read(|k| k.note(KeyKind::ClassFact, c));
                let Some(d) = self.class(c) else {
                    if !PLAIN_BASES.contains(&c.as_str()) && !catalog_stores(c) {
                        return false;
                    }
                    continue;
                };
                declared |= d.members.contains(attr);
                if d.custom_metaclass
                    || d.members.contains("__getattribute__")
                    || d.members.contains("__getattr__")
                    || d.code_attrs.contains(attr)
                    || self.bound_on_class(c, "__getattribute__", EVERY_STORE)
                    || self.bound_on_class(c, "__getattr__", EVERY_STORE)
                {
                    return false;
                }
            }
            return declared;
        }
        let read = self.attr_read(&class, attr);
        if !read.declared || read.runs_hook(true) || !read.code_binders.is_empty() {
            return false;
        }
        let hooks = self.class_read_hooks(&class, EVERY_STORE);
        !hooks.flag && hooks.names.iter().all(|b| catalog_stores(b))
    }

    /// [`Self::attr_read`] over the classes a value may be in the code `asker` names
    /// ([`Self::value_classes_for`]).
    pub(super) fn attr_read_for(&self, class: &str, attr: &str, asker: Asker) -> AttrRead {
        let class = self.canonical(class);
        let key = AttrReadKey::Attr(class.clone(), attr.to_owned(), asker);
        self.kept(&self.attr_reads, key, || KeptAttrRead {
            read: self.read_attr(&class, attr, asker),
            ..KeptAttrRead::default()
        })
        .read
    }

    /// [`Self::attr_read`] of the canonical `class`.
    pub(super) fn read_attr(&self, class: &str, attr: &str, asker: Asker) -> AttrRead {
        let mut read = AttrRead {
            bases_known: true,
            ..AttrRead::default()
        };
        for c in self.mro(class).iter() {
            self.read(|k| k.note(KeyKind::ClassFact, c));
            match self.class(c) {
                Some(d) => read.declared |= d.members.contains(attr),
                None => read.bases_known &= PLAIN_BASES.contains(&c.as_str()),
            }
        }
        for c in self.value_classes_for(class, asker) {
            self.read(|k| k.note(KeyKind::ClassFact, &c));
            let Some(d) = self.class(&c) else { continue };
            read.custom_metaclass |= d.custom_metaclass;
            for b in d.bases.iter().map(|b| self.canonical(b)) {
                if b != class
                    && !self.is_project_class(&b)
                    && unread_base(&b)
                    && !read.unread_bases.contains(&b)
                {
                    read.unread_bases.push(b);
                }
            }
            read.getattribute |= d.members.contains("__getattribute__");
            read.getattr |= d.members.contains("__getattr__");
            if d.members.contains(attr) {
                read.binders.push(c.clone());
            }
            if d.class_stores.contains_key(attr) {
                read.stored_on.push(c.clone());
            }
            if d.code_attrs.contains(attr) {
                read.code_binders.push(c);
            }
        }
        read
    }
}

#[cfg(test)]
mod tests {
    use super::super::{ClassDecl, ModuleDecls, ProjectDecls};
    use crate::FuncKey;
    use heki_semantic::mangling;
    use std::sync::Arc;

    /// The lookup by name finds what reading every method of the class finds.
    #[test]
    fn methods_held_as_a_name_are_those_of_the_class_under_it() {
        let mut module = ModuleDecls {
            module_name: "m".to_owned(),
            ..ModuleDecls::default()
        };
        let direct = ["__init__", "run", "__run", "_C__run", "_C__once", "_c__run"];
        let nested = ["run.<locals>.step", "Inner.run"];
        // `_` sorts between the capitals and the small letters.
        let classes = ["C", "C2", "_C", "c", "_", "Outer.C", "f.<locals>.c"];
        for class in classes {
            for method in direct.into_iter().chain(nested) {
                let qualname = format!("{class}.{method}");
                module.functions.insert(qualname, Box::default());
            }
        }
        let project = ProjectDecls::new([module]);
        for class in classes.map(|class| format!("m.{class}")) {
            let all = project.methods_of(&class);
            assert_eq!(all.len(), direct.len(), "{class}");
            for name in direct.into_iter().chain(["_C2__run", "step", "Inner.run"]) {
                let under = |key: &&FuncKey| mangling::member_name(&key.qualname) == name;
                let expected: Vec<FuncKey> = all.iter().filter(under).cloned().collect();
                let found = project.methods_held_as(&class, name);
                assert_eq!(found, expected, "{class} {name}");
            }
        }
        assert!(project.methods_held_as("other.C", "run").is_empty());
    }

    #[test]
    fn pack_blocked_for_shares_large_mro_bases_and_merges_subclasses() {
        let mut module = ModuleDecls {
            module_name: "m".to_owned(),
            ..ModuleDecls::default()
        };
        for b in 0..8 {
            let mut decl = ClassDecl::default();
            for i in 0..140 {
                decl.properties.insert(format!("b{b}_{i}"));
            }
            module.classes.insert(format!("Large{b}"), Box::new(decl));
        }
        for m in 0..2 {
            let mut decl = ClassDecl::default();
            for i in 0..129 {
                decl.properties.insert(format!("m{m}_{i}"));
            }
            module.classes.insert(format!("Mix{m}"), Box::new(decl));
        }
        for s in 0..9 {
            let mut decl = ClassDecl::default();
            decl.properties.insert(format!("s{s}"));
            module.classes.insert(format!("Small{s}"), Box::new(decl));
        }
        let mut sib_a_decl = ClassDecl {
            bases: (0..8)
                .map(|b| format!("m.Large{b}"))
                .chain((0..9).map(|s| format!("m.Small{s}")))
                .chain(["m.Mix0".to_owned()])
                .collect(),
            ..ClassDecl::default()
        };
        sib_a_decl.properties.insert("own_a".to_owned());
        module
            .classes
            .insert("SibA".to_owned(), Box::new(sib_a_decl));
        let mut sib_b_decl = ClassDecl {
            bases: (0..8)
                .map(|b| format!("m.Large{b}"))
                .chain((0..9).map(|s| format!("m.Small{s}")))
                .chain(["m.Mix1".to_owned()])
                .collect(),
            ..ClassDecl::default()
        };
        sib_b_decl.properties.insert("own_b".to_owned());
        module
            .classes
            .insert("SibB".to_owned(), Box::new(sib_b_decl));
        for k in 0..9 {
            let mut sub = ClassDecl {
                bases: vec!["m.Large0".to_owned()],
                ..ClassDecl::default()
            };
            sub.properties.insert(format!("sub_{k}"));
            module.classes.insert(format!("Sub{k}"), Box::new(sub));
        }
        module.classes.insert("Empty".to_owned(), Box::default());
        let mut ext_decl = ClassDecl {
            bases: vec!["ext.UnknownBase".to_owned()],
            ..ClassDecl::default()
        };
        ext_decl.members.insert("items".to_owned());
        module.classes.insert("Ext".to_owned(), Box::new(ext_decl));
        let project = ProjectDecls::new([module]);
        assert!(!project.attr_read_finds_stored_on("m.Ext", true, "items", |_| false));

        // Eight large MRO bases + distinct 129-attr mixins keep every large base shared by
        // `Arc::clone`, while the 9 shared small MRO mixins merge once and share across siblings.
        let mut classes_a = vec![
            "m.SibA".to_owned(),
            "m.Mix0".to_owned(),
            "m.Empty".to_owned(),
        ];
        classes_a.extend((0..8).map(|b| format!("m.Large{b}")));
        classes_a.extend((0..9).map(|s| format!("m.Small{s}")));
        let mut classes_b = vec!["m.SibB".to_owned(), "m.Mix1".to_owned()];
        classes_b.extend((0..8).map(|b| format!("m.Large{b}")));
        classes_b.extend((0..9).map(|s| format!("m.Small{s}")));
        let packed_a = project.pack_blocked_for("m.SibA", &classes_a, false);
        let packed_b = project.pack_blocked_for("m.SibB", &classes_b, false);
        let packed_exact = project.pack_blocked_for("m.SibA", &classes_a, true);
        assert_eq!(packed_a.len(), 11);
        assert_eq!(packed_b.len(), 11);
        assert_eq!(packed_exact.len(), 11);
        assert!(Arc::ptr_eq(&packed_a[2], &packed_b[2]));
        assert!(Arc::ptr_eq(&packed_a[10], &packed_b[10]));

        // Proper subclasses (> 8) of `Large0` merge into one cached sorted slice, a shared large
        // subclass stays shared via `Arc::clone`, and a leaf subclass with 8 shared large mixins
        // keeps every shared mixin by `Arc::clone`.
        let mut base_family = vec!["m.Large0".to_owned()];
        base_family.extend((0..9).map(|k| format!("m.Sub{k}")));
        let base_packed = project.pack_blocked_for("m.Large0", &base_family, false);
        assert_eq!(base_packed.len(), 2);
        assert_eq!(base_packed[1].len(), 9);

        let mut leaf_base = vec!["m.Mix0".to_owned(), "m.SibA".to_owned()];
        leaf_base.extend((0..8).map(|b| format!("m.Large{b}")));
        let leaf_packed = project.pack_blocked_for("m.Mix0", &leaf_base, false);
        assert_eq!(leaf_packed.len(), 10);
        assert!(Arc::ptr_eq(&leaf_packed[1], &packed_a[2]));

        let mut with_big_sub = vec!["m.Mix0".to_owned(), "m.Large1".to_owned()];
        with_big_sub.extend((0..9).map(|k| format!("m.Sub{k}")));
        let big_sub_packed = project.pack_blocked_for("m.Mix0", &with_big_sub, false);
        assert_eq!(big_sub_packed.len(), 3);
        assert!(Arc::ptr_eq(&big_sub_packed[1], &packed_a[3]));

        // Exact write facts stay on the canonical MRO and record no subclass dependencies.
        let (_, exact_reads) = project.record(|| project.exact_write_facts("m.Large0", |_| false));
        let (_, open_reads) = project.record(|| project.class_write_facts("m.Large0", |_| false));
        let sub_key = super::super::DeclKeys::hash_of(super::KeyKind::Subclasses, "m.Large0");
        let child_key = super::super::DeclKeys::hash_of(super::KeyKind::ClassFact, "m.Sub0");
        assert!(!exact_reads.hashes().contains(&sub_key));
        assert!(!exact_reads.hashes().contains(&child_key));
        assert!(open_reads.hashes().contains(&sub_key));
        assert!(open_reads.hashes().contains(&child_key));
    }

    #[test]
    fn star_sources_names_shares_storage_and_handles_cycles_unread_depth_and_cap() {
        let mut mods = vec![
            // Explicit `__all__` export list + cycle back to importer carrying its own export.
            ModuleDecls {
                module_name: "exp_src".to_owned(),
                exports: Some(Box::new(["ONLY".to_owned()])),
                ..ModuleDecls::default()
            },
            ModuleDecls {
                module_name: "cyc_a".to_owned(),
                exports: Some(Box::new(["ROOT_ONLY".to_owned()])),
                star_imports: Some(Box::new(["cyc_b".to_owned(), "exp_src".to_owned()])),
                ..ModuleDecls::default()
            },
            ModuleDecls {
                module_name: "cyc_b".to_owned(),
                star_imports: Some(Box::new(["cyc_a".to_owned()])),
                ..ModuleDecls::default()
            },
            // Unread star source marks the index open.
            ModuleDecls {
                module_name: "unread_src".to_owned(),
                unread: true,
                ..ModuleDecls::default()
            },
            ModuleDecls {
                module_name: "unread_imp".to_owned(),
                star_imports: Some(Box::new(["unread_src".to_owned()])),
                ..ModuleDecls::default()
            },
        ];
        // Star chain exceeding `MAX_STAR_IMPORT_DEPTH` marks the index open.
        let depth_len = super::super::MAX_STAR_IMPORT_DEPTH + 2;
        for i in 0..depth_len {
            mods.push(ModuleDecls {
                module_name: format!("d{i}"),
                star_imports: (i + 1 < depth_len)
                    .then(|| Box::new([format!("d{}", i + 1)]) as Box<[String]>),
                ..ModuleDecls::default()
            });
        }
        // Star source exceeding `STAR_NAME_CAP` marks the index open without retaining all names.
        let mut big = ModuleDecls {
            module_name: "big_src".to_owned(),
            ..ModuleDecls::default()
        };
        for i in 0..4_200 {
            big.unknown_globals.insert(format!("G{i}"));
        }
        mods.push(big);
        mods.push(ModuleDecls {
            module_name: "big_imp".to_owned(),
            star_imports: Some(Box::new(["big_src".to_owned()])),
            ..ModuleDecls::default()
        });
        let project = ProjectDecls::new(mods);

        let cyc_stars = project
            .module("cyc_a")
            .unwrap()
            .star_imports
            .as_deref()
            .unwrap();
        let cyc_idx = project.star_sources_names(cyc_stars);
        assert!(!cyc_idx.flag);
        assert_eq!(
            cyc_idx.names.as_ref(),
            &["ONLY".to_owned(), "ROOT_ONLY".to_owned()]
        );
        // Distinct callers sharing the same star-source list reuse one `Arc<[String]>`.
        let shared_a = project.star_sources_names(&["exp_src".to_owned()]);
        let shared_b = project.star_sources_names(&["exp_src".to_owned()]);
        assert!(Arc::ptr_eq(&shared_a.names, &shared_b.names));

        assert!(project.star_sources_names(&["unread_src".to_owned()]).flag);
        assert!(project.star_sources_names(&["d1".to_owned()]).flag);
        assert!(project.star_sources_names(&["big_src".to_owned()]).flag);
    }
}
