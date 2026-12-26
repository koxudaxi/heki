//! The file system paths of a function (`EFF125`): which values name the same path, the
//! handles that hold a path open, and the calls that rename, replace or delete one.
//!
//! - **Same path** ([`PathTerm`]): a value names a path by its base and the literal parts below
//!   it. The base is a name the function reaches the value by across calls (a parameter or its
//!   attribute, a module global, a variable of the function its closures capture: [`ObjRef`]),
//!   a value of the function, or
//!   the path a handle holds by itself (`name` of a `tempfile.NamedTemporaryFile`). Copies,
//!   `str()`, `os.fspath()`, `pathlib.Path()`, a handle's `name` and its `fileno()` keep the path;
//!   `/`, `joinpath` and `os.path.join` with literal parts go below it. A literal is no base: two
//!   literals spelling one name are two paths, which a change of the working directory between
//!   them can tell apart.
//! - **Held** ([`HandleSteps`]): a `with` over a call the catalog marks `holds_path` holds its
//!   path until the `with` exits, unless the handle is closed first or handed to a call, which
//!   may close it, or the name the path is reached by is bound again.
//! - **Changed** ([`PathCx::changed_paths`]): a call the catalog marks `changes_paths`, unless no run
//!   on Windows reaches it (a test of `sys.platform` or `os.name`, [`PathCx::windows_blocks`]),
//!   or a retry loop around it takes `PermissionError` ([`PathCx::retried`]). A function's own
//!   changes, and those of the calls it makes whenever it returns, under its own names, are its
//!   [`PathChanges`], propagated to callers.

use crate::attempts::{self, AttemptKind};
use crate::consumption::resolve_inst;
use crate::exc_classes::mro_takes;
use crate::handlers::{Takes, clause_takes};
use crate::held::{Acquisitions, Change};
use crate::locks::{self, ObjRef};
use crate::order_flow::PATH_KEEPING;
use crate::ownership::Live;
use crate::resolver::{BoundArg, Callee, TypeCtx, Val, bound_arg, const_literal};
use crate::{CallHop, FuncKey, SharedChain, SharedHop};
use heki_ast::Span;
use heki_ir::small::SmallMap;
use heki_ir::walk::{Answer, Budget, FnShape, Use};
use heki_ir::{
    BinOpKind, BlockId, BuiltinKind, CompareOpKind, ConstLiteral, Inst, InstKind, PhiNode,
    Terminator, UnaryOpKind, VarId,
};
use heki_kb::{ArgSlot, ChangesPaths, HoldsPath, ProcessStateWrite};
use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::path::Path;

/// The most derivation steps followed from a value to its base: past them it names no path heki
/// knows.
const MAX_DERIVATION: usize = 32;

/// The most paths a function's facts keep ([`PathChanges`]): a chain of helpers each changing
/// a path of its own would otherwise give each function every path below it.
const MAX_PATH_CHANGES: usize = 16;

/// The most calls a propagated change goes through ([`must_changes_through_calls`]).
const MAX_CHANGE_HOPS: usize = 16;

/// The classes of `pathlib` whose `/` and `joinpath` go below the path.
const PATH_CLASSES: &[&str] = &[
    "pathlib.Path",
    "pathlib.PosixPath",
    "pathlib.WindowsPath",
    "pathlib.PurePath",
    "pathlib.PurePosixPath",
    "pathlib.PureWindowsPath",
];

/// What a clause must take for a retry to run a change again after Windows refused it: the MRO
/// of `PermissionError`, with the names `OSError` has in `builtins`.
const PERMISSION_ERROR: &[&str] = &[
    "builtins.PermissionError",
    "builtins.OSError",
    "builtins.IOError",
    "builtins.EnvironmentError",
    "builtins.WindowsError",
    "builtins.Exception",
    "builtins.BaseException",
];

/// What a value names as a path, before the literal parts below it ([`PathTerm`]).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum PathBase {
    /// A name the function reaches the value by across calls.
    Obj(ObjRef),
    /// A value of the function, by the root of its copies.
    Value(VarId),
    /// The path the handle made by this call holds by itself (`NamedTemporaryFile().name`).
    Handle(VarId),
}

/// The path a value names: its base, then the literal parts below it, outermost first.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PathTerm {
    pub base: PathBase,
    pub below: Vec<String>,
}

impl PathTerm {
    /// Whether renaming or deleting `self` takes `held` away: the same path, or a directory
    /// above it.
    pub fn at_or_above(&self, held: &PathTerm) -> bool {
        self.base == held.base && held.below.starts_with(&self.below)
    }
}

/// How a call changes a path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangeKind {
    /// Renames it away or deletes it, with what is below it (`changes_paths.removes`).
    Removes,
    /// Takes its place (`changes_paths.replaces`).
    Replaces,
}

impl ChangeKind {
    /// Whether a change of `changed` this way fails on Windows while `held` is held.
    pub fn takes(self, changed: &PathTerm, held: &PathTerm) -> bool {
        match self {
            Self::Removes => changed.at_or_above(held),
            Self::Replaces => changed == held,
        }
    }
}

/// A path a function changes, in its own names ([`PathChanges`]).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct PathName {
    pub obj: ObjRef,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub below: Vec<String>,
    pub kind: ChangeKind,
}

impl PathName {
    /// The path term of this name in the function naming it.
    pub fn term(&self) -> PathTerm {
        PathTerm {
            base: PathBase::Obj(self.obj.clone()),
            below: self.below.clone(),
        }
    }
}

/// How a function changes a path whenever it returns normally.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PathChange {
    /// The catalog call making the change (`os.replace`).
    pub symbol: String,
    /// The calls from the function to the change, then the change itself.
    pub chain: SharedChain,
}

/// A function's `EFF125` facts (`EffectSummary::path_changes`; computed only while the rule
/// runs, `OptInFacts::path_changes`): the paths it renames, replaces or deletes whenever it
/// returns normally, itself or through the calls it makes whenever it returns, in its own names.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PathChanges(pub SmallMap<PathName, PathChange>);

impl PathChanges {
    /// Copy with every source location zeroed (Early Cutoff).
    pub(crate) fn without_locations(&self) -> Self {
        let mut out = self.clone();
        for change in out.0.values_mut() {
            crate::zero_hop_spans(&mut change.chain);
        }
        out
    }

    /// Add one more way to change `name`: the first one found stays, and past
    /// [`MAX_PATH_CHANGES`] paths no other is kept.
    pub(crate) fn add(&mut self, name: PathName, change: PathChange) {
        if self.0.len() < MAX_PATH_CHANGES {
            self.0.entry(name).or_insert(change);
        }
    }
}

/// A call of the catalog that returns a handle holding a path.
#[derive(Debug, Clone, Copy)]
pub struct Holder<'f, 'k> {
    /// The call's result: the handle.
    pub call: VarId,
    pub inst: &'f Inst,
    /// The catalog call (`pathlib.Path.open`).
    pub symbol: &'k str,
    pub holds: &'k HoldsPath,
}

/// One acquisition of a handle: what it holds, and the call opening it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Held {
    pub term: PathTerm,
    /// The catalog call opening it (`pathlib.Path.open`).
    pub opener: String,
    /// The span of the call opening it.
    pub opened_at: Span,
    /// Iterating the handle to its end closes it (`HoldsPath::closes_when_exhausted`).
    pub closes_when_exhausted: bool,
}

/// A change of a path at a call ([`PathCx::changed_paths`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangeAt {
    pub term: PathTerm,
    pub kind: ChangeKind,
    /// The catalog call (`os.replace`).
    pub symbol: String,
}

/// The paths of one function: what it needs to name them and to resolve its calls.
pub struct PathCx<'a, 't, 'f> {
    pub tcx: &'a TypeCtx<'t>,
    pub shape: &'a FnShape<'f>,
    pub key: &'a FuncKey,
    pub types: &'a FxHashMap<VarId, Val>,
    /// [`Self::only_tested`] by display, decided once: every test of the platform against one
    /// variable asks it of the same display.
    tested: RefCell<FxHashMap<VarId, bool>>,
}

/// The blocks a run on Windows may reach, and the truth there of the values an `and` or an
/// `or` merges ([`PathCx::windows_sweep`]).
#[derive(Default)]
struct WindowsSweep {
    reached: FxHashSet<BlockId>,
    merged: FxHashMap<VarId, Option<bool>>,
}

/// One step from a value toward its base ([`PathCx::term`]).
enum Step {
    Same(VarId),
    Below(VarId, Vec<String>),
    Base(PathBase),
    NoPath,
}

impl<'a, 't, 'f> PathCx<'a, 't, 'f> {
    pub fn new(
        tcx: &'a TypeCtx<'t>,
        shape: &'a FnShape<'f>,
        key: &'a FuncKey,
        types: &'a FxHashMap<VarId, Val>,
    ) -> Self {
        Self {
            tcx,
            shape,
            key,
            types,
            tested: RefCell::default(),
        }
    }
}

impl<'f> PathCx<'_, '_, 'f> {
    /// The path `v` names, if it names one heki can compare: `None` for a literal, and past
    /// [`MAX_DERIVATION`] steps.
    pub fn term(&self, v: VarId) -> Option<PathTerm> {
        let mut parts_rev: Vec<String> = Vec::new();
        let mut cur = self.shape.copy_root(v);
        let base = (0..MAX_DERIVATION).find_map(|_| match self.derivation(cur) {
            Step::Same(next) => {
                cur = self.shape.copy_root(next);
                None
            }
            Step::Below(next, parts) => {
                parts_rev.extend(parts.into_iter().rev());
                cur = self.shape.copy_root(next);
                None
            }
            Step::Base(base) => Some(Some(base)),
            Step::NoPath => Some(None),
        })??;
        parts_rev.reverse();
        Some(PathTerm {
            base,
            below: parts_rev,
        })
    }

    /// One step from `v` (a root of copies) toward its base.
    fn derivation(&self, v: VarId) -> Step {
        let Some(inst) = self.shape.inst(v) else {
            return self.base(v);
        };
        match &inst.kind {
            InstKind::Const { .. } => Step::NoPath,
            InstKind::BinOp {
                op: BinOpKind::Div,
                lhs,
                rhs,
                ..
            } if self.is_path(*lhs) => match self.literal_parts(*rhs) {
                Some(parts) => Step::Below(*lhs, parts),
                None => Step::Base(PathBase::Value(v)),
            },
            InstKind::Call {
                args,
                kwargs,
                star_from: None,
                ..
            } if kwargs.is_empty() => self.kept_path(v, &inst.kind, args),
            InstKind::MethodCall {
                recv,
                method,
                args,
                kwargs,
                star_from: None,
                ..
            } if kwargs.is_empty() => match method.as_str() {
                "joinpath" if self.is_path(*recv) => match self.all_literal_parts(args) {
                    Some(parts) => Step::Below(*recv, parts),
                    None => Step::Base(PathBase::Value(v)),
                },
                // An opener may open another file than the name the handle keeps.
                "fileno" if args.is_empty() => match self.opened_by(*recv) {
                    Some(holder) if self.opens_other(&holder) => Step::Base(PathBase::Value(v)),
                    _ => self.handle_path(*recv, v),
                },
                // A function read on its module (`os.path.join(base, "x")`).
                _ if matches!(self.types.get(recv), Some(Val::Ref(_))) => {
                    self.kept_path(v, &inst.kind, args)
                }
                _ => self.base(v),
            },
            InstKind::AttrLoad { obj, attr, .. } if attr == "name" => self.handle_path(*obj, v),
            _ => self.base(v),
        }
    }

    /// The path the result `v` of a call of a function of [`PATH_KEEPING`] names, the call
    /// passing `args`: its first argument's, with the literal parts a join takes below it.
    fn kept_path(&self, v: VarId, kind: &InstKind, args: &[VarId]) -> Step {
        match (self.catalog_symbol(kind).as_deref(), args) {
            (Some(symbol), [first, rest @ ..]) if PATH_KEEPING.contains(&symbol) => {
                // `str(data, "utf-8")` decodes: only a join takes parts after the first.
                let joins = symbol.starts_with("pathlib.") || symbol.ends_with(".join");
                match self.all_literal_parts(rest) {
                    Some(parts) if joins || rest.is_empty() => Step::Below(*first, parts),
                    _ => Step::Base(PathBase::Value(v)),
                }
            }
            _ => self.base(v),
        }
    }

    /// The path a handle's `name` or `fileno()` (the value `v`) names: the path the handle
    /// holds; `v` itself when `handle` is no handle of the catalog.
    fn handle_path(&self, handle: VarId, v: VarId) -> Step {
        let Some(holder) = self.opened_by(handle) else {
            return self.base(v);
        };
        if holder.holds.attr.is_some() {
            return Step::Base(PathBase::Handle(holder.call));
        }
        (self.slot_value(holder.inst, &holder.holds.path))
            .map_or(Step::Base(PathBase::Value(v)), Step::Same)
    }

    /// The base `v` (a root of copies) is: a name across calls, or the value itself.
    fn base(&self, v: VarId) -> Step {
        let def = |x: VarId| self.shape.inst(x);
        let f = self.shape.f;
        match locks::obj_ref_in_scope(self.tcx, f, self.key, self.types, &def, v) {
            Some(obj) => Step::Base(PathBase::Obj(obj)),
            None => Step::Base(PathBase::Value(v)),
        }
    }

    /// Whether `v` is an instance of a `pathlib` class.
    fn is_path(&self, v: VarId) -> bool {
        matches!(self.types.get(&v), Some(Val::Inst(class, _)) if PATH_CLASSES.contains(&class.as_str()))
    }

    /// The parts of a relative literal path below its directory (`"a/b"`): `None` for any
    /// other value, an absolute path, a drive, or one going up (`..`).
    fn literal_parts(&self, v: VarId) -> Option<Vec<String>> {
        let text = self.shape.str_const(self.shape.copy_root(v))?;
        let relative = !text.starts_with(['/', '\\']) && !text.contains(['\\', ':']);
        let parts: Vec<String> = (text.split('/'))
            .filter(|p| !p.is_empty() && *p != ".")
            .map(str::to_owned)
            .collect();
        (relative && !parts.is_empty() && !parts.iter().any(|p| p == "..")).then_some(parts)
    }

    /// [`Self::literal_parts`] of every value of `vs`, in order.
    fn all_literal_parts(&self, vs: &[VarId]) -> Option<Vec<String>> {
        let mut out = Vec::new();
        for v in vs {
            out.extend(self.literal_parts(*v)?);
        }
        Some(out)
    }

    /// The catalog symbol a call or a method call of `kind` runs, when it runs one.
    fn catalog_symbol(&self, kind: &InstKind) -> Option<String> {
        match resolve_inst(self.tcx, self.types, kind) {
            Callee::External(symbol) => Some(symbol),
            _ => None,
        }
    }

    /// The handle `v` is (through copies, and the value a `with` over it binds): a call of the
    /// catalog marked `holds_path`.
    pub fn opened_by(&self, v: VarId) -> Option<Holder<'f, '_>> {
        let mut root = self.shape.copy_root(v);
        if let Some(InstKind::EnterWith { mgr, .. }) = self.shape.inst(root).map(|i| &i.kind) {
            root = self.shape.copy_root(*mgr);
        }
        let inst = self.shape.inst(root)?;
        let symbol = self.catalog_symbol(&inst.kind)?;
        let entry = self.tcx.catalog(&symbol)?;
        Some(Holder {
            call: root,
            inst,
            symbol: &entry.symbol,
            holds: entry.holds_path.as_deref()?,
        })
    }

    /// The path the handle of `holder` holds until it is closed: `None` when the call may open
    /// it later (`delay` not false) or the handle may share delete (`delete` not false), or the
    /// path is no term.
    pub fn held_term(&self, holder: &Holder<'_, '_>) -> Option<PathTerm> {
        let holds = holder.holds;
        // `delay` is false when left out, and `delete` and `delete_on_close` are true.
        let passed = |slot: &ArgSlot, default: bool| self.passed_bool(holder.inst, slot, default);
        let delayed =
            (holds.delayed_by.as_ref()).is_some_and(|delay| passed(delay, false) != Some(false));
        let given = self.opens_other(holder);
        let shares_delete = !holds.shares_delete_unless_false.is_empty()
            && !(holds.shares_delete_unless_false.iter())
                .any(|slot| passed(slot, true) == Some(false));
        if delayed || given || shares_delete {
            return None;
        }
        if holds.attr.is_some() {
            return Some(PathTerm {
                base: PathBase::Handle(holder.call),
                below: Vec::new(),
            });
        }
        self.term(self.slot_value(holder.inst, &holds.path)?)
    }

    /// Whether the call of `holder` may be given what to open in place of its path
    /// (`HoldsPath::unless_passed`: an `opener`, a `fileobj`).
    fn opens_other(&self, holder: &Holder<'_, '_>) -> bool {
        (holder.holds.unless_passed.iter()).any(|slot| self.passed_something(holder.inst, slot))
    }

    /// Whether a call may pass something but `None` at `slot`.
    fn passed_something(&self, inst: &Inst, slot: &ArgSlot) -> bool {
        let none = |v: VarId| const_literal(|x| self.shape.inst(x), v) == Some(&ConstLiteral::None);
        call_operands(&inst.kind).is_some_and(|(_, args, kwargs, star_from)| {
            match bound_arg(args, kwargs, star_from, (slot.arg, slot.param.as_deref())) {
                BoundArg::Unbound => false,
                BoundArg::Var(v) => !none(v),
                BoundArg::Unpacked => true,
            }
        })
    }

    /// The boolean a call passes at `slot`, `default` when it leaves the argument out; `None`
    /// when it passes another value or unpacking may pass it.
    fn passed_bool(&self, inst: &Inst, slot: &ArgSlot, default: bool) -> Option<bool> {
        let (_, args, kwargs, star_from) = call_operands(&inst.kind)?;
        match bound_arg(args, kwargs, star_from, (slot.arg, slot.param.as_deref())) {
            BoundArg::Unbound => Some(default),
            BoundArg::Var(v) => self.shape.bool_const(self.shape.copy_root(v)),
            BoundArg::Unpacked => None,
        }
    }

    /// The value a call passes at `slot`: the receiver of a method call for an unset slot.
    /// `None` when unpacking may pass it, and for an unset slot of a plain call
    /// (`pathlib.Path.open(p)`), which passes the receiver among its arguments.
    fn slot_value(&self, inst: &Inst, slot: &ArgSlot) -> Option<VarId> {
        let (recv, args, kwargs, star_from) = call_operands(&inst.kind)?;
        if slot.arg.is_none() && slot.param.is_none() {
            return recv;
        }
        match bound_arg(args, kwargs, star_from, (slot.arg, slot.param.as_deref())) {
            BoundArg::Var(v) => Some(v),
            BoundArg::Unbound | BoundArg::Unpacked => None,
        }
    }

    /// Whether the call `inst` changes the working directory (`os.chdir`, `contextlib.chdir`):
    /// a relative path names another file after it.
    pub fn changes_cwd(&self, inst: &Inst) -> bool {
        let symbol = call_operands(&inst.kind).and_then(|_| self.catalog_symbol(&inst.kind));
        let entry = symbol.and_then(|symbol| self.tcx.catalog(&symbol));
        entry.and_then(|e| e.process_state()) == Some(&ProcessStateWrite::Cwd)
    }

    /// The paths the call `inst` renames, replaces or deletes, by the catalog's
    /// `changes_paths`: each argument that names a path heki can compare.
    pub fn changed_paths(&self, inst: &Inst) -> Vec<ChangeAt> {
        // Only a call changes a path: no other instruction is resolved.
        let symbol = call_operands(&inst.kind).and_then(|_| self.catalog_symbol(&inst.kind));
        let entry = symbol
            .as_deref()
            .and_then(|symbol| self.tcx.catalog(symbol));
        let Some((entry, changes)) = entry.and_then(|e| Some((e, e.changes_paths.as_deref()?)))
        else {
            return Vec::new();
        };
        let symbol = &entry.symbol;
        self.changed_terms(inst, changes)
            .into_iter()
            .map(|(term, kind)| ChangeAt {
                term,
                kind,
                symbol: symbol.clone(),
            })
            .collect()
    }

    /// The paths `changes` names at the call `inst`, with how it changes each. A call of a
    /// method on its class (`pathlib.Path.unlink(p)`) names the class as the receiver, which
    /// is no path a handle holds.
    fn changed_terms(&self, inst: &Inst, changes: &ChangesPaths) -> Vec<(PathTerm, ChangeKind)> {
        let removes = (changes.removes.iter()).map(|slot| (slot, ChangeKind::Removes));
        let replaces = (changes.replaces.iter()).map(|slot| (slot, ChangeKind::Replaces));
        removes
            .chain(replaces)
            .filter_map(|(slot, kind)| Some((self.term(self.slot_value(inst, slot)?)?, kind)))
            .collect()
    }

    /// The path `name`, which a callee bound by `bc` changes at the call `inst` of `site`, names
    /// in this function: the callee's parameter as the argument the call binds to it, with the
    /// attribute and the parts below it; a module global or a closure variable as it is. `None`
    /// for an argument unpacking may pass, the default of a parameter, and an attribute of a
    /// value that is not a parameter.
    pub fn site_change_term(
        &self,
        inst: &Inst,
        site: &crate::CallSite,
        bc: &crate::BoundCallee,
        name: &PathName,
    ) -> Option<PathTerm> {
        let ObjRef::Param { param, attr } = &name.obj else {
            return Some(name.term());
        };
        let decl = self.tcx.project.function_decl(&bc.callee)?;
        let i = usize::from(*param);
        let bound = site.binds_recv && !decl.is_staticmethod;
        let (recv, args, kwargs, star_from) = call_operands(&inst.kind)?;
        let arg = if bound && i == 0 {
            recv?
        } else {
            let at = u8::try_from(i - usize::from(bound)).ok();
            let index = at.filter(|_| i < usize::from(decl.positional_params));
            let name = (decl.param_names.get(i)).filter(|_| i >= usize::from(decl.positional_only));
            let passed = bound_arg(args, kwargs, star_from, (index, name.map(String::as_str)));
            let BoundArg::Var(v) = passed else {
                return None;
            };
            v
        };
        let passed = self.term(arg)?;
        // An attribute of the callee's parameter is one of the argument only when the argument
        // is a parameter of this function itself.
        let base = match (attr, passed.base) {
            (None, base) => Some(base),
            (Some(a), PathBase::Obj(ObjRef::Param { param, attr: None }))
                if passed.below.is_empty() =>
            {
                Some(PathBase::Obj(ObjRef::Param {
                    param,
                    attr: Some(a.clone()),
                }))
            }
            (Some(_), _) => None,
        };
        let below = [passed.below, name.below.clone()].concat();
        Some(PathTerm { base: base?, below })
    }

    /// The blocks a run on Windows may reach ([`Self::windows_sweep`]).
    pub fn windows_blocks(&self, budget: &Budget) -> Answer<FxHashSet<BlockId>> {
        self.windows_sweep(budget).map(|sweep| sweep.reached)
    }

    /// The blocks a run on Windows may reach: from the entry, taking at a test of
    /// `sys.platform`, `os.name` or `platform.system()` only the way it goes on Windows, and the
    /// exception edges. One sweep in reverse postorder, so that the value an `and` or an `or`
    /// merges (a phi) is known on Windows from the edges into it a run there takes before a
    /// branch on it: the builder places no definition after its uses but a loop's, and a phi
    /// with an edge back from a block not swept yet is unknown. Open past the function's budget.
    fn windows_sweep(&self, budget: &Budget) -> Answer<WindowsSweep> {
        let f = self.shape.f;
        let rpo = self.shape.rpo();
        // One step per block.
        let swept = budget.take(rpo.len()).then(|| {
            let mut sweep = WindowsSweep::default();
            for (at, &b) in rpo.iter().enumerate() {
                let entered = at == 0
                    || (self.shape.preds(b).iter()).any(|p| {
                        sweep.reached.contains(p) && self.windows_edge(*p, b, &sweep.merged)
                    });
                if !entered {
                    continue;
                }
                sweep.reached.insert(b);
                for phi in &f.block(b).phis {
                    let value = self.merged_on_windows(b, at, phi, &sweep);
                    sweep.merged.insert(phi.dst, value);
                }
            }
            sweep
        });
        swept.map_or(Answer::Open, Answer::Known)
    }

    /// The truth on Windows of what the function returns there, when every `return` a run on
    /// Windows reaches gives a value whose truth a test of the platform decides (`return
    /// sys.platform in ("linux", "darwin")`) or a boolean literal; `None` when one does not, or
    /// none is reached ([`crate::resolver::FunctionDecl::returns`]).
    pub(crate) fn returned_on_windows(&self, budget: &Budget) -> Option<bool> {
        let sweep = self
            .windows_sweep(budget)
            .open_means(WindowsSweep::default());
        let mut truths = (self.shape.rpo().iter())
            .filter(|b| sweep.reached.contains(b))
            .filter_map(|b| match self.shape.f.block(*b).terminator {
                Terminator::Return(v) => Some(v.and_then(|v| self.on_windows(v, &sweep.merged))),
                _ => None,
            });
        let first = truths.next()??;
        truths.all(|t| t == Some(first)).then_some(first)
    }

    /// Whether a run on Windows that reaches `from` may go on to `to`: an exception edge, or a
    /// branch not decided against `to` on Windows.
    fn windows_edge(
        &self,
        from: BlockId,
        to: BlockId,
        merged: &FxHashMap<VarId, Option<bool>>,
    ) -> bool {
        let bb = self.shape.f.block(from);
        match &bb.terminator {
            Terminator::Branch {
                cond,
                then_bb,
                else_bb,
            } if bb.exc_target != Some(to) => match self.on_windows(*cond, merged) {
                Some(true) => *then_bb == to,
                Some(false) => *else_bb == to,
                None => true,
            },
            _ => true,
        }
    }

    /// The truthiness on Windows of the value `phi` (in block `b`, at position `at` of the
    /// sweep) merges: the same on every edge a run there takes into it. Along the edge a branch
    /// on the incoming value itself takes (`a` of `a and b`), the branch decides it.
    fn merged_on_windows(
        &self,
        b: BlockId,
        at: usize,
        phi: &PhiNode,
        sweep: &WindowsSweep,
    ) -> Option<bool> {
        let mut values = phi.incoming.iter().filter_map(|(from, v)| {
            // A block no path from the entry reaches brings no value, and one not swept yet
            // (an edge back into a loop) an unknown one.
            if self.shape.rpo_index(*from)? as usize >= at {
                return Some(None);
            }
            if !sweep.reached.contains(from) || !self.windows_edge(*from, b, &sweep.merged) {
                return None;
            }
            let bb = self.shape.f.block(*from);
            Some(match bb.terminator {
                Terminator::Branch {
                    cond,
                    then_bb,
                    else_bb,
                } if then_bb != else_bb
                    && bb.exc_target != Some(b)
                    && self.shape.copy_root(cond) == self.shape.copy_root(*v) =>
                {
                    Some(then_bb == b)
                }
                _ => self.on_windows(*v, &sweep.merged),
            })
        });
        let first = values.next()?;
        values.all(|v| v == first).then_some(first).flatten()
    }

    /// The value of the condition `cond` on Windows, when it tests the platform:
    /// `sys.platform` against `"win32"`, `os.name` against `"nt"`, `platform.system()` against
    /// `"Windows"` (`==`, `!=`, `in` and `not in` a display of strings), or
    /// `sys.platform.startswith(...)`, through `not`, an `and` or `or` of such tests (`merged`,
    /// [`Self::windows_sweep`]), and a call of a project function returning one
    /// ([`Self::called_on_windows`]).
    fn on_windows(&self, cond: VarId, merged: &FxHashMap<VarId, Option<bool>>) -> Option<bool> {
        let mut negated = false;
        let mut cur = self.shape.copy_root(cond);
        let on_windows = (0..MAX_DERIVATION).find_map(|_| {
            let Some(inst) = self.shape.inst(cur) else {
                return Some(merged.get(&cur).copied().flatten());
            };
            self.inst_on_windows(inst, &mut negated, &mut cur)
        });
        on_windows.flatten().map(|value| value != negated)
    }

    /// One step of [`Self::on_windows`] at `inst`: `None` to go on from `cur` (a `not`
    /// flips `negated`), else the value of the test.
    fn inst_on_windows(
        &self,
        inst: &Inst,
        negated: &mut bool,
        cur: &mut VarId,
    ) -> Option<Option<bool>> {
        match &inst.kind {
            InstKind::UnaryOp {
                op: UnaryOpKind::Not,
                operand,
                ..
            } => {
                *negated = !*negated;
                *cur = self.shape.copy_root(*operand);
                None
            }
            InstKind::Compare { op, lhs, rhs, .. } => {
                Some(self.compared_on_windows(*op, *lhs, *rhs))
            }
            InstKind::MethodCall {
                recv,
                method,
                args,
                kwargs,
                ..
            } if method == "startswith" && kwargs.is_empty() => {
                let windows = self.platform_value(*recv).filter(|w| *w == "win32");
                let prefix =
                    (args.first()).and_then(|p| self.shape.str_const(self.shape.copy_root(*p)));
                Some(
                    windows
                        .zip(prefix)
                        .filter(|_| args.len() == 1)
                        .map(|(w, p)| w.starts_with(p)),
                )
            }
            InstKind::Call { .. } | InstKind::MethodCall { .. } => {
                Some(self.called_on_windows(&inst.kind))
            }
            InstKind::Const {
                literal: ConstLiteral::Bool(value),
                ..
            } => Some(Some(*value)),
            _ => Some(None),
        }
    }

    /// The truth on Windows of what the call `kind` returns, when its targets are every
    /// implementation it can run ([`TypeCtx::inst_targets_complete`]: no store, `global`,
    /// import or class body binds the name again), each a project function returning a test of
    /// the platform as it is defined ([`Self::returned_on_windows`]), and they agree.
    fn called_on_windows(&self, kind: &InstKind) -> Option<bool> {
        let (keys, _) = resolve_inst(self.tcx, self.types, kind).into_project()?;
        let complete = (self.tcx)
            .inst_targets_complete(kind, (self.shape, self.types), |v| self.types.get(&v));
        let mut truths = keys.iter().map(|key| {
            let decl = self.tcx.project.function_decl(key)?;
            let defined = complete && decl.called_as_defined && !decl.is_async;
            decl.returns
                .as_ref()
                .and_then(|r| r.windows)
                .filter(|_| defined)
        });
        let first = truths.next()??;
        truths.all(|t| t == Some(first)).then_some(first)
    }

    /// The value on Windows of `lhs op rhs`, a test of a read of the platform: `==` or `!=` a
    /// string, `in` or `not in` a tuple, list or set display of strings, or a string `in` it
    /// (a part of its text).
    fn compared_on_windows(&self, op: CompareOpKind, lhs: VarId, rhs: VarId) -> Option<bool> {
        let text = |v: VarId| self.shape.str_const(self.shape.copy_root(v));
        let holds = match op {
            CompareOpKind::Eq | CompareOpKind::NotEq => match self.platform_value(lhs) {
                Some(windows) => windows == text(rhs)?,
                None => self.platform_value(rhs)? == text(lhs)?,
            },
            CompareOpKind::In | CompareOpKind::NotIn => match self.platform_value(rhs) {
                Some(windows) => windows.contains(text(lhs)?),
                None => {
                    let windows = self.platform_value(lhs)?;
                    self.strings(rhs)?.iter().any(|s| s == windows)
                }
            },
            _ => return None,
        };
        Some(holds == matches!(op, CompareOpKind::Eq | CompareOpKind::In))
    }

    /// The strings of a display of string literals: a tuple (`("linux", "darwin")`), also
    /// through a variable or as a module constant, or a list or a set nothing can change before
    /// the test: written in it, or bound to a variable only tests of membership read
    /// ([`Self::only_tested`]).
    fn strings(&self, v: VarId) -> Option<Vec<String>> {
        let root = self.shape.copy_root(v);
        match &self.shape.inst(root)?.kind {
            InstKind::AllocBuiltin { kind, elems, .. }
                if (*kind == BuiltinKind::Tuple
                    || (matches!(kind, BuiltinKind::List | BuiltinKind::Set)
                        && (root == v || self.only_tested(root))))
                    && self.shape.first_starred(root).is_none() =>
            {
                (elems.iter())
                    .map(|e| Some(self.shape.str_const(self.shape.copy_root(*e))?.to_owned()))
                    .collect()
            }
            InstKind::LoadGlobal { name, .. } => {
                let texts = self.tcx.global_str_tuple(name)?;
                Some(texts.into_iter().map(str::to_owned).collect())
            }
            _ => None,
        }
    }

    /// Whether the display `root` is read only through the variables a function binds it to
    /// (`unix = {"linux", "darwin"}`), and those only as what an `in` or `not in` tests: no
    /// call, store, other operator or nested scope gets the object, so nothing changes it. A
    /// module body's variable is a global another function may change.
    fn only_tested(&self, root: VarId) -> bool {
        if let Some(&tested) = self.tested.borrow().get(&root) {
            return tested;
        }
        let tested = self.read_only_by_tests(root);
        self.tested.borrow_mut().insert(root, tested);
        tested
    }

    /// [`Self::only_tested`], decided.
    fn read_only_by_tests(&self, root: VarId) -> bool {
        let f = self.shape.f;
        let kind = |b: BlockId, i: u32| &f.block(b).insts[i as usize].kind;
        // A phi or a terminator reading the value neither tests it nor binds it.
        let tested = |var: VarId, at: &Use| {
            matches!(*at, Use::Inst(b, i) if matches!(kind(b, i),
                InstKind::Compare { op: CompareOpKind::In | CompareOpKind::NotIn, rhs, .. }
                    if *rhs == var))
        };
        let only_tests_read = |var: VarId| {
            let captured =
                (f.var_name(var)).is_some_and(|name| f.captured_vars.iter().any(|c| c == name));
            !captured && self.shape.readers(var).iter().all(|u| tested(var, u))
        };
        let bound = |at: &Use| {
            matches!(*at, Use::Inst(b, i) if matches!(kind(b, i),
                InstKind::Copy { dst, .. } if only_tests_read(*dst)))
        };
        let readers = self.shape.readers(root);
        !f.is_module_body && !readers.is_empty() && readers.iter().all(bound)
    }

    /// What `v` reads on Windows when it reads the platform: `sys.platform`, `os.name`, or the
    /// result of `platform.system()`.
    fn platform_value(&self, v: VarId) -> Option<&'static str> {
        let v = self.shape.copy_root(v);
        match self.types.get(&v) {
            Some(Val::Ref(fqn)) if fqn == "sys.platform" => Some("win32"),
            Some(Val::Ref(fqn)) if fqn == "os.name" => Some("nt"),
            _ => {
                let symbol = self.catalog_symbol(&self.shape.inst(v)?.kind);
                (symbol.as_deref() == Some("platform.system")).then_some("Windows")
            }
        }
    }

    /// The spans of the calls among `spans` that a retry loop runs again after a clause taking
    /// `PermissionError` (or a class heki cannot tell from it) took their raise
    /// ([`attempts::attempts`]). Open past the function's budget.
    pub fn retried(&self, budget: &Budget, spans: &FxHashSet<Span>) -> Answer<FxHashSet<Span>> {
        let f = self.shape.f;
        let flow = attempts::Values::of(f, &self.tcx.ir().constants);
        let found = attempts::attempts(
            self.shape,
            budget,
            &flow,
            |span| spans.contains(&span).then_some(span),
            &|_| false,
        );
        let mro: Vec<String> = PERMISSION_ERROR.iter().map(|c| (*c).to_owned()).collect();
        found.map(|attempts| {
            (attempts.iter())
                .filter(|a| a.kind == AttemptKind::Loop)
                .filter(|a| {
                    a.clauses.last().is_some_and(|clause| {
                        let takes = clause_takes(
                            self.shape,
                            self.tcx,
                            self.tcx.project,
                            clause,
                            |_, fqn| {
                                fqn.map_or(Takes::Unknown, |fqn| {
                                    mro_takes(fqn, Some(mro.as_slice()))
                                })
                            },
                        );
                        takes != Takes::No
                    })
                })
                .map(|a| a.second.span)
                .collect()
        })
    }
}

/// The receiver, the positional and the keyword arguments of a call or a method call, and
/// where unpacking starts.
type CallOperands<'k> = (
    Option<VarId>,
    &'k [VarId],
    &'k [(Option<String>, VarId)],
    Option<u8>,
);

pub(crate) fn call_operands(kind: &InstKind) -> Option<CallOperands<'_>> {
    match kind {
        InstKind::Call {
            args,
            kwargs,
            star_from,
            ..
        } => Some((None, args, kwargs, *star_from)),
        InstKind::MethodCall {
            recv,
            args,
            kwargs,
            star_from,
            ..
        } => Some((Some(*recv), args, kwargs, *star_from)),
        _ => None,
    }
}

/// The handles a function holds and what each instruction does to them.
pub struct HandleSteps {
    pub taken: Acquisitions<Held>,
    pub changes: FxHashMap<(BlockId, usize), Change>,
    /// What an edge gives back: a loop over a handle that closes itself when exhausted gives it
    /// back on the edge where the loop runs out of items, and on its exception edge, never on
    /// the way into the loop or out of it by `break`.
    pub exhausted: FxHashMap<(BlockId, BlockId), Change>,
}

impl HandleSteps {
    /// The handles `px`'s function opens with a `with` in the blocks a run reaches (`live`),
    /// and what each instruction does to them: the `with` takes one, and gives it back at its
    /// exit. Every other use of the handle that may close it gives it back too ([`Self::keeps`]),
    /// and so does an instruction binding the name its path is reached by again (`rebound`,
    /// [`locks::rebound_name`] and `ProjectIndex::site_rebinds`), and a change of the working
    /// directory, after which a relative path may name another file ([`PathCx::changes_cwd`]).
    pub fn of(
        px: &PathCx<'_, '_, '_>,
        live: &Live,
        rebound: &dyn Fn(&Inst) -> Vec<ObjRef>,
    ) -> Self {
        let f = px.shape.f;
        let mut steps = Self {
            taken: Acquisitions::default(),
            changes: FxHashMap::default(),
            exhausted: FxHashMap::default(),
        };
        // The values standing for each handle: the call making it and what its `with` binds.
        let mut handles: FxHashMap<VarId, Vec<usize>> = FxHashMap::default();
        for bb in f.blocks.iter().filter(|b| live.block(b.id)) {
            for (i, inst) in bb.insts.iter().enumerate() {
                let InstKind::EnterWith { dst, mgr, .. } = &inst.kind else {
                    continue;
                };
                let Some(holder) = px.opened_by(*mgr) else {
                    continue;
                };
                let Some(term) = px.held_term(&holder) else {
                    continue;
                };
                let held = Held {
                    term,
                    opener: holder.symbol.to_owned(),
                    opened_at: holder.inst.span,
                    closes_when_exhausted: holder.holds.closes_when_exhausted,
                };
                let k = steps.taken.add(inst.span, Some(*mgr), held);
                steps.changes.insert((bb.id, i), Change::Take(k));
                for v in [holder.call, px.shape.copy_root(*dst)] {
                    let ks = handles.entry(v).or_default();
                    if !ks.contains(&k) {
                        ks.push(k);
                    }
                }
            }
        }
        if steps.taken.is_empty() {
            return steps;
        }
        let handle_of = |v: VarId| handles.get(&px.shape.copy_root(v));
        for bb in f.blocks.iter().filter(|b| live.block(b.id)) {
            for (i, inst) in bb.insts.iter().enumerate() {
                let mut given: Vec<usize> = match &inst.kind {
                    InstKind::ExitWith { mgr, .. } => steps.taken.exited(*mgr, inst.span),
                    _ => Vec::new(),
                };
                for v in InstKind::operands(&inst.kind) {
                    if !Self::keeps(&inst.kind, v) {
                        given.extend(handle_of(v).into_iter().flatten());
                    }
                }
                let names = rebound(inst);
                if !names.is_empty() {
                    given.extend(steps.taken.released(
                        |held| matches!(&held.term.base, PathBase::Obj(obj) if names.contains(obj)),
                    ));
                }
                if px.changes_cwd(inst) {
                    // Every handle, in one step however many the function opens.
                    steps.changes.insert((bb.id, i), Change::Suspend(None));
                    continue;
                }
                if !given.is_empty() {
                    given.sort_unstable();
                    given.dedup();
                    steps.changes.insert((bb.id, i), Change::Give(given));
                }
            }
            // A `for` header branches on its `IterNext`: the iterator of a handle that closes
            // itself is exhausted where the branch leaves the loop, or where `next` raises.
            let Terminator::Branch { cond, else_bb, .. } = bb.terminator else {
                continue;
            };
            let iterated = px.shape.iterated_by(cond).and_then(handle_of);
            let mut ended: Vec<usize> = iterated.into_iter().flatten().copied().collect();
            // Named by its type: the walk check ties a method call to every method of its name
            // in the crate.
            ended.retain(|k| Acquisitions::item(&steps.taken, *k).closes_when_exhausted);
            if !ended.is_empty() {
                for to in [Some(else_bb), bb.exc_target].into_iter().flatten() {
                    steps
                        .exhausted
                        .insert((bb.id, to), Change::Give(ended.clone()));
                }
            }
        }
        steps
    }

    /// Whether `kind`, which reads the handle `v`, leaves it open: its `with` entering and
    /// leaving it, a copy, a call of one of its methods but `close`, a read of its `name`, and
    /// the start of a loop over it (its end may close it: [`Self::exhausted`]). A call it is
    /// handed to, a store, a closure capturing it, or another attribute (`buffer`, a bound
    /// `close`) may close it.
    fn keeps(kind: &InstKind, v: VarId) -> bool {
        match kind {
            InstKind::EnterWith { mgr, .. } | InstKind::ExitWith { mgr, .. } => *mgr == v,
            InstKind::Copy { .. } | InstKind::MakeIter { .. } => true,
            InstKind::MethodCall { recv, method, .. } => *recv == v && method != "close",
            InstKind::AttrLoad { attr, .. } => attr == "name",
            _ => false,
        }
    }
}

/// The paths `px`'s function changes itself whenever it returns normally, in its own names:
/// each change of a path reached by a name across calls at a call `every` says the function has
/// made whenever it returns, in a block a run on Windows reaches (`windows`,
/// [`PathCx::windows_blocks`]), that no retry loop runs again after a `PermissionError`. A
/// function changing the working directory names no path of its caller: a relative one may name
/// another file after the change. `path` is the function's file.
pub fn own_changes(
    px: &PathCx<'_, '_, '_>,
    live: &Live,
    windows: &FxHashSet<BlockId>,
    path: &Path,
    every: impl Fn((BlockId, usize)) -> bool,
) -> PathChanges {
    let f = px.shape.f;
    let mut found: Vec<(BlockId, Span, ObjRef, ChangeAt)> = Vec::new();
    for bb in f.blocks.iter().filter(|b| live.block(b.id)) {
        for (i, inst) in bb.insts.iter().enumerate() {
            if px.changes_cwd(inst) {
                return PathChanges::default();
            }
            if !every((bb.id, i)) {
                continue;
            }
            for change in px.changed_paths(inst) {
                if let PathBase::Obj(obj) = &change.term.base {
                    found.push((bb.id, inst.span, obj.clone(), change));
                }
            }
        }
    }
    let mut out = PathChanges::default();
    if found.is_empty() {
        return out;
    }
    let budget = Budget::of_function("heki_effect::fs_paths::own_changes", f);
    let spans: FxHashSet<Span> = found.iter().map(|(_, span, ..)| *span).collect();
    // Past the budget, a change counts as one retried.
    let retried = px.retried(&budget, &spans).open_means(spans.clone());
    for (bb, span, obj, change) in found {
        if !windows.contains(&bb) || retried.contains(&span) {
            continue;
        }
        let hop = CallHop {
            caller: px.key.clone(),
            callee: change.symbol.clone(),
            span,
            path: path.to_path_buf(),
        };
        let name = PathName {
            obj,
            below: change.term.below,
            kind: change.kind,
        };
        let change = PathChange {
            symbol: change.symbol,
            chain: vec![SharedHop::from(hop)],
        };
        out.add(name, change);
    }
    out
}

/// A path the project callees of a call site change whenever the call returns
/// ([`crate::ProjectIndex::site_path_changes`]), in the caller's names.
#[derive(Debug, Clone)]
pub struct SitePathChange<'s, K> {
    /// The path, in the caller's names.
    pub name: K,
    pub kind: ChangeKind,
    pub symbol: &'s str,
    /// Starts with the hop of this call site; ends at the change.
    pub chain: SharedChain,
}

impl crate::ProjectIndex {
    /// The paths every implementation the call at `site` (in file `path`) runs changes whenever
    /// it returns normally ([`Self::must_targets`]), under a name none of them may bind first
    /// ([`locks::may_rebind`]), each named in the caller by `in_caller` through the binding of
    /// that implementation (implementations may bind keyword arguments to other positions):
    /// those every implementation names the same, with the first one's chain.
    pub fn site_path_changes<'s, K: PartialEq>(
        &'s self,
        path: &'s Path,
        site: &'s crate::CallSite,
        in_caller: impl Fn(&crate::BoundCallee, &PathName) -> Option<K>,
    ) -> Vec<SitePathChange<'s, K>> {
        let targets = self.must_targets(path, site).unwrap_or_default();
        let changes = |t: &crate::callgraph::RunTarget<'s>| {
            (t.facts.path_changes.as_deref().into_iter())
                .flat_map(|p| &p.0)
                .filter(|(name, _)| !locks::may_rebind(t.facts, &name.obj))
                .filter_map(|(name, change)| Some((in_caller(t.bc, name)?, name.kind, change)))
                .collect::<Vec<_>>()
        };
        let Some((first, rest)) = targets.split_first() else {
            return Vec::new();
        };
        let others: Vec<_> = rest.iter().map(changes).collect();
        let every = |key: &K, kind: ChangeKind| {
            (others.iter()).all(|o| o.iter().any(|(k, c, _)| k == key && *c == kind))
        };
        changes(first)
            .into_iter()
            .filter(|(key, kind, _)| every(key, *kind))
            .map(|(name, kind, change)| SitePathChange {
                name,
                kind,
                symbol: &change.symbol,
                chain: crate::callgraph::extend_chain(&first.lead, &change.chain, first.rewrite),
            })
            .collect()
    }
}

/// Add to `s` the paths it changes through the project calls it has made whenever it returns
/// ([`crate::OnEveryReturn::returned`]), but those no run on Windows makes
/// ([`crate::CallSite::off_windows`]): each path every implementation of such a call changes
/// whenever it returns ([`crate::ProjectIndex::site_path_changes`]), in the function's names,
/// through at most [`MAX_CHANGE_HOPS`] calls. A caller asks a name bound to two definitions
/// nothing ([`crate::ProjectIndex::must_targets`]).
pub(crate) fn must_changes_through_calls(
    index: &crate::ProjectIndex,
    sites: &[(std::path::PathBuf, usize)],
    s: &mut crate::EffectSummary,
) {
    let mut found = PathChanges::default();
    for (path, i) in sites {
        let site = &index.files[path].call_sites[*i];
        let returned = site.on_every_return.returned && !site.off_windows;
        if site.project_callees().is_empty() || !returned {
            continue;
        }
        let in_caller = |bc: &crate::BoundCallee, name: &PathName| {
            Some(PathName {
                obj: name.obj.through(bc)?.into_owned(),
                below: name.below.clone(),
                kind: name.kind,
            })
        };
        let changes = index.site_path_changes(path, site, in_caller);
        for change in changes
            .into_iter()
            .filter(|c| c.chain.len() <= MAX_CHANGE_HOPS)
        {
            let symbol = change.symbol.to_owned();
            let chain = change.chain;
            found.add(change.name, PathChange { symbol, chain });
        }
    }
    if !found.0.is_empty() {
        s.absorb_path_changes(Some(Box::new(found)));
    }
}
