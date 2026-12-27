//! The path facts of a function (`heki_ir::Paths`) as the effect lane reads them, with what the
//! catalog and the project's declarations know beyond the IR.

use crate::resolver::{Callee, Symbol, TypeCtx, Val};
use heki_ir::walk::{Answer, Budget};
use heki_ir::{
    BlockId, FnIndex, InstKind, IrFunction, ModuleBindings, ModuleConstants, Must, PathReader,
    Paths, Progress, VarId,
};
use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};

/// Whether a caller has made a call whenever it returns normally (`heki_ir::Paths`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct OnEveryReturn {
    /// The call was made, also on a path where it raised.
    pub called: bool,
    /// The call returned.
    pub returned: bool,
    /// No path reaches the call: it is behind a branch the code decides against (`if
    /// _IS_SYNC:` with `_IS_SYNC = False`, a loop over an empty iterable). Set only where the
    /// path facts establish it, so a site they do not place counts as reached.
    pub unreached: bool,
    /// How far the call ran for an exact claim, with the constants other code binds again left
    /// open too ([`Paths::sure`]).
    pub surely: Option<Progress>,
}

impl OnEveryReturn {
    pub(crate) fn of(paths: &Paths<'_, '_>, at: (BlockId, usize), unreached: bool) -> Self {
        let every = |p: &Paths<'_, '_>, progress| {
            p.on_every_return(at, progress) == Answer::Known(Must::Every)
        };
        Self {
            called: every(paths, Progress::Called),
            returned: every(paths, Progress::Returned),
            unreached,
            surely: [Progress::Returned, Progress::Called]
                .into_iter()
                .find(|progress| paths.sure(|p| every(p, *progress))),
        }
    }

    /// These flags of a point of a class body (a call, or the `class` statement of a nested
    /// class) in the code that runs the body, from `body`, that code's flags of its `class`
    /// statement. The point has run whenever the code returns only when the body has returned
    /// too: an exception the body raised before the point may have been caught there.
    pub(crate) fn through(self, body: Self) -> Self {
        Self {
            called: self.called && body.returned,
            returned: self.returned && body.returned,
            unreached: self.unreached || body.unreached,
            surely: self.surely.filter(|_| body.surely_returned()),
        }
    }

    /// Whether the call returned for an exact claim.
    pub(crate) fn surely_returned(self) -> bool {
        self.surely == Some(Progress::Returned)
    }
}

impl TypeCtx<'_> {
    /// The module's bindings ([`ModuleBindings`]).
    fn bindings(&self) -> &ModuleBindings {
        self.bindings.get_or_init(|| ModuleBindings::of(self.ir()))
    }

    /// The constants of the module without those the code binds again through the module object
    /// (`work.OFFLINE = True`), which the module's own stores do not show; `None` without one.
    fn open_constants(&self) -> Option<&ModuleConstants> {
        let open = self.open_constants.get_or_init(|| {
            let own = &self.ir().constants;
            let kept = |name: &String| {
                let fqn = format!("{}.{name}", self.module_name());
                !(self.project).rebound_elsewhere_canonical(&fqn, self.asker())
            };
            let mut open = Box::new(own.clone());
            open.bools.retain(|name, _| kept(name));
            open.ints.retain(|name, _| kept(name));
            open.strs.retain(|name, _| kept(name));
            open.str_tuples.retain(|name, _| kept(name));
            open.displays.retain(|name, _| kept(name));
            if *open == *own {
                return None;
            }
            // A comprehension over a table has the size the table's own value gives it.
            open.comprehensions.clear();
            Some(open)
        });
        open.as_deref()
    }
}

/// Run `read` on the path facts of `f`, charged to `owner`'s budget. The reader knows the
/// module's bindings, which members modules have (a catalog entry, or a project declaration),
/// which methods a value's class has (likewise), and which context managers never suppress an
/// exception: an instance of a class (of each class of a union) whose catalog entry says
/// `exit_suppresses = false` and that no project subclass it may be gives an exit of its own, or
/// the result of a call whose entry says so (`types` are the inferred values of `f`). With the
/// constants another module binds again left open, they are in [`Paths::open`], charged to the same
/// budget: `read` asks them last.
pub fn with_paths<R>(
    cx: &TypeCtx<'_>,
    f: &IrFunction,
    types: &FxHashMap<VarId, Val>,
    owner: &'static str,
    read: impl FnOnce(&Paths<'_, '_>, &FnIndex<'_>) -> R,
) -> R {
    let ix = FnIndex::new(f, &cx.ir().constants);
    let member = |module: &str, attr: &str| {
        let fqn = format!("{module}.{attr}");
        cx.kb.lookup(&fqn).is_some() || !matches!(cx.project.symbol(&fqn), Symbol::External)
    };
    let suppresses = |mgr: VarId, is_async: bool| -> Answer<bool> {
        let catalogued = |symbol: &str| cx.kb.lookup(symbol).and_then(|e| e.exit_suppresses);
        // An instance of a project subclass (R2) runs the subclass's exit, bound in its body or
        // after it, whose return value heki does not read: `return True` there swallows the
        // exception.
        let exit = if is_async { "__aexit__" } else { "__exit__" };
        let own_exit = |class: &str| {
            let rebound =
                |c: &String| (cx.project).lookup_rebound(std::slice::from_ref(c), exit, cx.asker());
            !(cx.project).method_not_overridden_for(class, exit, false, cx.kb, cx.asker())
                || (cx.project.value_classes_for(class, cx.asker()).iter()).any(rebound)
        };
        let by_class = match types.get(&mgr) {
            Some(Val::Inst(class, reach)) => {
                catalogued(class).filter(|_| reach.is_exact() || !own_exit(class))
            }
            // An instance of one of several classes (`with Session() as s`, `Session` imported
            // with a fallback) may suppress when the exit of one of them may, also the exit of a
            // project subclass binding its own (R2).
            Some(Val::Union(classes)) => (classes.iter())
                .map(|class| catalogued(class).filter(|_| !own_exit(class)))
                .collect::<Option<Vec<bool>>>()
                .map(|each| each.contains(&true)),
            _ => None,
        };
        let by_factory = || {
            let callee = match &ix.shape.inst(mgr)?.kind {
                InstKind::Call { callee_var, .. } => {
                    cx.resolve_call(callee_var.and_then(|v| types.get(&v)))
                }
                InstKind::MethodCall { recv, method, .. } => {
                    cx.resolve_method(types.get(recv), method)
                }
                _ => return None,
            };
            match callee {
                Callee::External(symbol) => catalogued(&symbol),
                _ => None,
            }
        };
        by_class
            .or_else(by_factory)
            .map_or(Answer::Open, Answer::Known)
    };
    // A method of the value's class, by the catalog (R3) or the project's code (R2, which also
    // reads the project subclasses the value may be an instance of).
    let attribute = |obj: VarId, attr: &str| match types.get(&obj) {
        Some(Val::Inst(class, _)) => {
            cx.kb.lookup(&format!("{class}.{attr}")).is_some()
                || cx.project.method_read_runs_no_code(class, attr)
        }
        _ => false,
    };
    let reader = PathReader {
        bindings: Some(cx.bindings()),
        module_member: &member,
        attribute_found: &attribute,
        exit_suppresses: &suppresses,
    };
    let budget = Budget::of_function(owner, f);
    let open_ix = cx.open_constants().map(|c| FnIndex::new(f, c));
    let open = (open_ix.as_ref()).map(|ix| Paths::new(ix, &reader, &budget));
    let mut paths = Paths::new(&ix, &reader, &budget);
    paths.open = open.as_ref();
    read(&paths, &ix)
}

/// [`with_paths`] for a `read` that asks [`Paths::sure`] of one point after the other: it reads the
/// facts alone first, and again with [`Paths::open`], whose walks so take only what all those of
/// the facts alone left of the budget.
pub fn with_sure_paths<R>(
    cx: &TypeCtx<'_>,
    f: &IrFunction,
    types: &FxHashMap<VarId, Val>,
    owner: &'static str,
    read: impl Fn(&Paths<'_, '_>, &FnIndex<'_>) -> R,
) -> R {
    with_paths(cx, f, types, owner, |paths, ix| {
        let alone = paths.alone(|| read(paths, ix));
        paths.open.map_or(alone, |_| read(paths, ix))
    })
}
