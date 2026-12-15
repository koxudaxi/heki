//! The path facts of a function (`heki_ir::Paths`) as the effect lane reads them, with what the
//! catalog and the project's declarations know beyond the IR.

use crate::resolver::{Callee, Symbol, TypeCtx, Val};
use heki_ir::walk::{Answer, Budget};
use heki_ir::{FnIndex, InstKind, IrFunction, PathReader, Paths, VarId};
use rustc_hash::FxHashMap;

/// Run `read` on the path facts of `f`, charged to `owner`'s budget. The reader knows the
/// module's bindings, which members modules have (a catalog entry, or a project declaration),
/// which methods a value's class has (likewise), and which context managers never suppress an
/// exception: an instance of a class (of each class of a union) whose catalog entry says
/// `exit_suppresses = false` and that no project subclass it may be gives an exit of its own, or
/// the result of a call whose entry says so (`types` are the inferred values of `f`).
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
    let paths = Paths::new(&ix, &reader, &budget);
    read(&paths, &ix)
}
