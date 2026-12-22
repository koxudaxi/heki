//! Which functions of a module may make, call or hand on what the field values record
//! ([`super::field_values`]), told by the names they read: only those are inferred.

use super::super::mangling::member_name;
use super::{Tracked, TypeCtx, objects_named, private_project_class, tracked_fields};
use heki_ir::walk::FnShape;
use heki_ir::{InstKind, ModuleIr, VarId};
use rustc_hash::FxHashMap;
use std::cell::RefCell;

/// The builtin whose call with a computed name may load any method (`getattr(obj, name)`).
pub(super) const GETATTR: &str = "builtins.getattr";

/// What a function may do that the field values record.
#[derive(Default)]
pub(super) struct MayRecord {
    /// Make an instance [`super::field_values`] records: it calls a name the module binds to a
    /// class with tracked fields ([`tracked_fields`]) or to a copy the catalog lists
    /// (`dataclasses.replace`), a name the module does not bind (a parameter such as `cls`, a
    /// local alias, a local import), or a `_replace` method.
    pub(super) makes: bool,
    /// Call, name or bind to a global a project function whose calls the join reads
    /// ([`super::ProjectDecls::bound_params`]), or `getattr`: a name read by its last name
    /// ([`super::ProjectDecls::may_bind_params`]) or by the objects it resolves to at module
    /// scope (an import under another name, a re-export, a module alias, `builtins.getattr`),
    /// and a call of a callee the module does not bind (a local alias, a parameter), which may
    /// be either.
    pub(super) passes: bool,
    /// Hold a private project class object [`super::Values::handed_on_classes`] reads: a load
    /// of a name or an attribute chain resolving to one at module scope, a cell, an import, a
    /// class statement of one, a class method or `__init_subclass__` (whose first parameter is a
    /// class object), or a call of `type`.
    pub(super) hands_on: bool,
}

/// What the dotted names the functions of a module read name at module scope, each decided once
/// for the module.
pub(super) struct NamesRead<'c> {
    cx: &'c TypeCtx<'c>,
    ir: &'c ModuleIr,
    /// Whether a call of the name may make an instance the field values record.
    makes: RefCell<FxHashMap<String, bool>>,
    /// Whether the name is a function whose calls the join reads, or `getattr` (`None`: the
    /// module does not bind it).
    binds: RefCell<FxHashMap<String, Option<bool>>>,
    /// Whether the name is a private project class.
    private: RefCell<FxHashMap<String, bool>>,
}

impl<'c> NamesRead<'c> {
    pub(super) fn new(cx: &'c TypeCtx<'c>, ir: &'c ModuleIr) -> Self {
        Self {
            cx,
            ir,
            makes: RefCell::default(),
            binds: RefCell::default(),
            private: RefCell::default(),
        }
    }

    pub(super) fn of(
        &self,
        shape: &FnShape<'_>,
        tracked: &mut FxHashMap<String, Tracked>,
    ) -> MayRecord {
        let f = shape.f;
        let project = self.cx.project;
        let class_method = f.owner_class_qualname.is_some()
            && (f.name == "__init_subclass__"
                || f.has_decorator(&["classmethod"], heki_ast::Branches::Any));
        let mut may = MayRecord {
            hands_on: class_method,
            ..MayRecord::default()
        };
        for inst in f.blocks.iter().flat_map(|b| &b.insts) {
            match &inst.kind {
                InstKind::Call { callee, .. } => {
                    may.makes = may.makes || self.calls_tracked(callee, tracked);
                    may.passes = may.passes || self.binds_params(callee).unwrap_or(true);
                    may.hands_on |= callee == "type";
                }
                InstKind::MethodCall { recv, method, .. } => {
                    let member = (!may.makes || !may.passes)
                        .then(|| member_text(shape, *recv, method))
                        .flatten();
                    // `C.__init__(obj, ...)` binds what a construction of `C` binds. A receiver
                    // no instruction of the function defines (a parameter) may be anything.
                    may.makes = may.makes
                        || matches!(method.as_str(), "_replace" | "__init__")
                        || match &member {
                            Some(text) => self.calls_tracked(text, tracked),
                            None => shape.inst(*recv).is_none(),
                        };
                    may.passes = may.passes || self.names_params(method, member.as_deref());
                }
                InstKind::AttrLoad { obj, attr, .. } => {
                    let member = (!may.passes || !may.hands_on)
                        .then(|| member_text(shape, *obj, attr))
                        .flatten();
                    may.passes = may.passes || self.names_params(attr, member.as_deref());
                    may.hands_on =
                        may.hands_on || member.is_some_and(|text| self.names_private(&text));
                }
                InstKind::MakeClosure {
                    func_id: Some(id), ..
                } => {
                    let made = self.ir.function(*id);
                    may.passes =
                        may.passes || project.may_bind_params(&member_name(&made.qualname));
                    may.hands_on = may.hands_on
                        || made.is_class_body && {
                            let class = format!("{}.{}", self.cx.module_name(), made.qualname);
                            private_project_class(project, &class)
                        };
                }
                InstKind::LoadGlobal { name, .. } | InstKind::LoadName { name, .. } => {
                    may.passes = may.passes || self.names_params(name, Some(name));
                    may.hands_on = may.hands_on || self.names_private(name);
                }
                InstKind::LoadDeref { name, .. } => {
                    may.passes = may.passes || self.names_params(name, Some(name));
                    may.hands_on = true;
                }
                // An import binds a module global to the function without loading it.
                InstKind::StoreGlobal { name, .. } => {
                    may.passes = may.passes || self.names_params(name, Some(name));
                }
                InstKind::Import { .. } => may.hands_on = true,
                _ => {}
            }
            if may.makes && may.passes && may.hands_on {
                break;
            }
        }
        may
    }

    /// Whether a call of `text` may call a class with tracked fields or a copy the catalog
    /// lists: it resolves to one, or is a name the module does not bind.
    fn calls_tracked(&self, text: &str, tracked: &mut FxHashMap<String, Tracked>) -> bool {
        let cx = self.cx;
        once(&self.makes, text, || {
            (cx.module.resolve_dotted(text, false)).is_none_or(|fqn| {
                let fqn = cx.project.canonical(&fqn);
                !tracked_fields(cx.project, &fqn, tracked).is_empty()
                    || cx.catalog(&fqn).is_some_and(|e| e.copy_sanitizer.is_some())
            })
        })
    }

    /// Whether an object `text` stands for at module scope is a project function whose calls the
    /// join reads, or `getattr`; `None` for a name the module does not bind.
    fn binds_params(&self, text: &str) -> Option<bool> {
        let project = self.cx.project;
        once(&self.binds, text, || {
            let fqn = self.cx.module.resolve_dotted(text, false)?;
            Some(
                (objects_named(project, &fqn).iter())
                    .any(|fqn| fqn == GETATTR || project.bound_params(fqn).is_some()),
            )
        })
    }

    /// Whether the read of a name `last`, spelled `text` from a module-level name, may read such a
    /// function.
    fn names_params(&self, last: &str, text: Option<&str>) -> bool {
        self.cx.project.may_bind_params(last)
            || text.is_some_and(|text| self.binds_params(text) == Some(true))
    }

    fn names_private(&self, text: &str) -> bool {
        let project = self.cx.project;
        once(&self.private, text, || {
            (self.cx.module.resolve_dotted(text, false)).is_some_and(|fqn| {
                (objects_named(project, &fqn).iter()).any(|o| private_project_class(project, o))
            })
        })
    }
}

/// What `kept` holds for `name`, or what `compute` gives, then kept.
fn once<T: Copy>(
    kept: &RefCell<FxHashMap<String, T>>,
    name: &str,
    compute: impl FnOnce() -> T,
) -> T {
    let known = kept.borrow().get(name).copied();
    known.unwrap_or_else(|| {
        let value = compute();
        kept.borrow_mut().insert(name.to_owned(), value);
        value
    })
}

/// The dotted name `attr` of `obj` spells where `obj` is a chain of attribute reads of a name
/// (`pkg.model.attr`).
fn member_text(shape: &FnShape<'_>, obj: VarId, attr: &str) -> Option<String> {
    let mut parts: Vec<&str> = vec![attr];
    let mut at = obj;
    // Each step reads the object an earlier definition made, so the chain ends.
    loop {
        match &shape.inst(at)?.kind {
            InstKind::LoadGlobal { name, .. }
            | InstKind::LoadName { name, .. }
            | InstKind::LoadDeref { name, .. } => {
                parts.push(name);
                parts.reverse();
                return Some(parts.join("."));
            }
            InstKind::AttrLoad { obj, attr, .. } => {
                parts.push(attr);
                at = *obj;
            }
            _ => return None,
        }
    }
}
