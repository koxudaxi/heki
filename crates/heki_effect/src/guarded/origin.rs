//! Which object a variable certainly holds, told by where the function read it ([`Origins::of`]):
//! two variables of equal origin hold the same object in the function, between two assignments of
//! the root, which the IR's variables tell apart. `guarded-by` compares the object a lock was read
//! from with the object written (`with cache.lock:` and `cache.data.append(1)`), `invalidation`
//! the object announced with it.

use crate::resolver::{TypeCtx, Val};
use heki_ir::walk::{Budget, Def, FnShape};
use heki_ir::{InstKind, VarId};
use rustc_hash::{FxHashMap, FxHashSet};
use std::cell::OnceCell;

/// How many attributes and calls handing their argument back ([`Origins::same_objects`]) an
/// origin is read through: past it a variable has no origin.
const MAX_STEPS: usize = 16;

/// The most attributes between the root and the object (`self.app.cache.store`).
const MAX_PATH: usize = 4;

/// The object a variable holds: what is read by `path`, attribute by attribute, from `root`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Origin {
    pub(crate) root: Root,
    path: Vec<String>,
}

/// Where the function gets an object from.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum Root {
    /// A parameter, or what one instruction gives (a copy root).
    Var(VarId),
    /// One of the objects paths join with (`cache = a if first else b`).
    Joined(VarId),
    /// A module global the function does not bind, fully qualified.
    Global(String),
    /// A parameter of an enclosing function that nothing rebinds, by its name.
    Captured(String),
}

impl Origin {
    /// The parameter of the function of `shape` the object is.
    pub(crate) fn param(&self, shape: &FnShape<'_>) -> Option<u8> {
        let mut params = shape.f.params.iter().filter(|_| self.path.is_empty());
        let at = params.position(|p| self.root == Root::Var(p.var))?;
        u8::try_from(at).ok()
    }
}

/// The origins of the variables of one function.
pub struct Origins<'a, 't, 'i> {
    pub(super) tcx: &'a TypeCtx<'t>,
    pub(super) shape: &'a FnShape<'i>,
    pub(super) types: &'a FxHashMap<VarId, Val>,
    /// The argument a call hands back as itself, by its result (`typing.cast(T, cache)`).
    same_objects: &'a FxHashMap<VarId, VarId>,
    bound: &'a OnceCell<Bound<'i>>,
}

/// The attributes, and the globals, a function binds or deletes: a second read of one may give
/// another object.
pub type Bound<'i> = (FxHashSet<&'i str>, FxHashSet<&'i str>);

/// What reading an attribute gives.
enum Read<'d> {
    /// The object an attribute holds, the one read or the one a getter returns.
    Held(&'d str),
    /// What a getter returns at this read.
    Computed,
}

impl<'a, 't, 'i> Origins<'a, 't, 'i> {
    pub fn new(
        tcx: &'a TypeCtx<'t>,
        shape: &'a FnShape<'i>,
        types: &'a FxHashMap<VarId, Val>,
        same_objects: &'a FxHashMap<VarId, VarId>,
        bound: &'a OnceCell<Bound<'i>>,
    ) -> Self {
        Self {
            tcx,
            shape,
            types,
            same_objects,
            bound,
        }
    }

    fn bound(&self) -> &Bound<'i> {
        self.bound.get_or_init(|| {
            let (mut attrs, mut globals) = (FxHashSet::default(), FxHashSet::default());
            let steps = Budget::unmetered("heki_effect::guarded::origin");
            for inst in self.shape.f.blocks.iter().flat_map(|b| &b.insts) {
                steps.take(1);
                match &inst.kind {
                    InstKind::AttrStore { attr, .. } | InstKind::AttrDelete { attr, .. } => {
                        attrs.insert(attr.as_str());
                    }
                    InstKind::StoreGlobal { name, .. } | InstKind::Delete { name, .. } => {
                        globals.insert(name.as_str());
                    }
                    _ => {}
                }
            }
            (attrs, globals)
        })
    }

    /// What reading `attr` of `obj` gives. A `cached_property` keeps what its getter returned
    /// first; any other getter may return another object each time it runs, unless it returns
    /// what an attribute holds, which may be a property again.
    fn read(&self, obj: VarId, mut attr: &'a str) -> Read<'a> {
        let (project, asker) = (self.tcx.project, self.tcx.asker());
        let mut steps = 0..MAX_STEPS;
        while let Some(Val::Inst(class, _)) = self.types.get(&obj)
            && let Some((getter, handed)) = project.property_hands_out(class, attr, asker)
        {
            let mut decorators = getter.decorator_objects.iter().flatten().flatten();
            match handed.filter(|_| getter.returns_param.is_some() && steps.next().is_some()) {
                Some(handed) => attr = handed,
                None if decorators.any(|d| d.ends_with("cached_property")) => break,
                None => return Read::Computed,
            }
        }
        Read::Held(attr)
    }

    /// The object `var` holds.
    pub(crate) fn of(&self, var: VarId) -> Option<Origin> {
        let (attrs, globals) = self.bound();
        let mut path = Vec::new();
        let mut at = self.shape.copy_root(var);
        for _ in 0..MAX_STEPS {
            let root = match self.shape.inst(at).map(|i| &i.kind) {
                Some(InstKind::AttrLoad { obj, attr, .. }) => {
                    let obj = self.shape.copy_root(*obj);
                    match self.read(obj, attr) {
                        Read::Held(held) if !attrs.contains(held) && path.len() < MAX_PATH => {
                            path.push(held.to_owned());
                            at = obj;
                            continue;
                        }
                        Read::Held(_) => return None,
                        Read::Computed => Root::Var(at),
                    }
                }
                Some(InstKind::LoadGlobal { name, .. }) => {
                    if globals.contains(name.as_str()) {
                        return None;
                    }
                    Root::Global(self.tcx.global_fqn(name))
                }
                Some(InstKind::LoadDeref { name, .. }) => {
                    self.tcx.captured_param(self.shape.f, name)?;
                    Root::Captured(name.clone())
                }
                _ => match self.same_objects.get(&at) {
                    Some(arg) => {
                        at = self.shape.copy_root(*arg);
                        continue;
                    }
                    None if matches!(self.shape.def(at), Def::Phi(..)) => Root::Joined(at),
                    None => Root::Var(at),
                },
            };
            path.reverse();
            return Some(Origin { root, path });
        }
        None
    }

    /// The object whose attribute `var` holds, and that attribute (the lock `cache.lock` is of
    /// `cache`).
    pub(crate) fn attribute(&self, var: VarId) -> Option<(Origin, String)> {
        match &self.shape.inst(self.shape.copy_root(var))?.kind {
            InstKind::AttrLoad { obj, attr, .. } if !self.bound().0.contains(attr.as_str()) => {
                Some((self.of(*obj)?, attr.clone()))
            }
            _ => None,
        }
    }
}
