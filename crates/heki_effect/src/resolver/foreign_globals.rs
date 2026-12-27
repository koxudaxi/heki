//! What the code of a module does to the globals of the modules it imports.

use super::{
    CallHolder, ImportNames, KeyKind, ModuleDecls, ProjectDecls, SmallSet, attr_calls, imported_fqn,
};
use crate::ModuleInput;
use heki_ir::{FnIndex, InstKind, VarId};
use heki_kb::EffectiveEcosystemKb;
use rustc_hash::FxHashMap;
use std::collections::BTreeMap;
use std::sync::LazyLock;

pub(super) struct ForeignGlobals {
    /// `ModuleDecls::grown_globals`: the loads of an imported module's global (`cfg.QUEUE`, or
    /// `QUEUE` after `from cfg import QUEUE`) whose object a function may grow, and
    /// [`Self::rebound`] but for a test module's.
    pub grown: SmallSet<String>,
    /// `ModuleDecls::rebound_globals`: the globals it stores into or deletes on an imported
    /// module, also through a call ([`attr_calls`]).
    pub rebound: SmallSet<String>,
    /// Those of them a statement binds or deletes (`cfg.QUEUE = []`, `del cfg.QUEUE`).
    pub by_statements: SmallSet<String>,
    /// `ModuleDecls::getattr_loads`: the loads of an imported module's `__getattr__`.
    pub getattr_loads: SmallSet<String>,
    /// Every name a call binds or deletes, whatever holds it (`StoresElsewhere::unfollowed`).
    pub by_calls: SmallSet<String>,
}

/// Read off the shared `heki_ir` facts ([`FnIndex::grown_vars`]).
pub(super) fn foreign_globals(
    input: &ModuleInput<'_>,
    imports: &ImportNames<'_>,
    module: &ModuleDecls,
    kb: &EffectiveEcosystemKb,
) -> ForeignGlobals {
    let mut out = SmallSet::new();
    let mut by_calls = SmallSet::new();
    let mut rebound = SmallSet::new();
    let mut by_statements = SmallSet::new();
    let mut getattr_loads = SmallSet::new();
    for f in &input.ir.functions {
        let ix = FnIndex::new(f, &input.ir.constants);
        let mut loads: Vec<(VarId, String)> = Vec::new();
        for (holder, attr) in attr_calls(input, &ix, imports, module, kb) {
            let holder = match holder {
                CallHolder::Var(obj) => imported_fqn(&ix, imports, obj, 0),
                CallHolder::Dotted(holder) => Some(holder),
            };
            if let Some(holder) = holder {
                rebound.insert(format!("{holder}.{attr}"));
            }
            by_calls.insert(attr);
        }
        for inst in f.blocks.iter().flat_map(|b| &b.insts) {
            match &inst.kind {
                InstKind::AttrStore { obj, attr, .. } | InstKind::AttrDelete { obj, attr } => {
                    if let Some(module) = imported_fqn(&ix, imports, *obj, 0) {
                        by_statements.insert(format!("{module}.{attr}"));
                    }
                }
                InstKind::MethodCall { recv, method, .. }
                    if method == "__getattr__" || method == "register" =>
                {
                    if let Some(module) = imported_fqn(&ix, imports, *recv, 0) {
                        getattr_loads.insert(format!("{module}.{method}"));
                    }
                }
                kind => {
                    if let Some(dst) = kind.dst()
                        && matches!(
                            kind,
                            InstKind::LoadGlobal { .. }
                                | InstKind::LoadName { .. }
                                | InstKind::Import { .. }
                                | InstKind::AttrLoad { .. }
                        )
                        && let Some(fqn) = imported_fqn(&ix, imports, dst, 0)
                    {
                        if fqn.ends_with(".__getattr__") {
                            getattr_loads.insert(fqn.clone());
                        }
                        loads.push((dst, fqn));
                    }
                }
            }
        }
        if loads.is_empty() {
            continue;
        }
        let grown = ix.grown_vars();
        out.extend(
            loads
                .into_iter()
                .filter(|(v, _)| grown.contains(v))
                .map(|(_, fqn)| fqn),
        );
    }
    rebound.extend(by_statements.iter().cloned());
    // A store by the own name of the project root binds the project's object too.
    let own = |fqn: &String| input.root_package.as_ref()?.own_object(fqn);
    for names in [&mut out, &mut rebound, &mut by_statements] {
        let by_own_name: Vec<String> = names.iter().filter_map(own).collect();
        names.extend(by_own_name);
    }
    // A test's store or patch never runs in production: the display stays fixed there.
    if !input.test_module {
        out.extend(rebound.iter().cloned());
    }
    ForeignGlobals {
        grown: out,
        rebound,
        by_statements,
        getattr_loads,
        by_calls,
    }
}

/// By module, its globals a statement of any module binds or deletes through the module object,
/// each with whether code outside the tests does.
pub(super) type StatedGlobals = FxHashMap<String, BTreeMap<String, bool>>;

impl ProjectDecls {
    pub(super) fn globals_stated(&self) -> StatedGlobals {
        static NONE: LazyLock<SmallSet<String>> = LazyLock::new(SmallSet::new);
        let mut out = StatedGlobals::default();
        for in_tests in [true, false] {
            let stated = self.globals_rebound(|m| match m.sparse.as_deref() {
                Some(sparse) if m.test_module == in_tests => &sparse.stated_globals,
                _ => &NONE,
            });
            for fqn in stated {
                if let Some((owner, name)) = self.split_module(&fqn) {
                    let names = out.entry(owner.module_name.clone()).or_default();
                    names.insert(name.to_owned(), !in_tests);
                }
            }
        }
        out
    }

    /// Note in `out` the modules whose globals other statements bind than in `before`.
    pub(super) fn stated_changes(&self, before: &Self, out: &mut super::DeclKeys) {
        let (then, now) = (&before.stated_globals, &self.stated_globals);
        for module in then.keys().chain(now.keys()) {
            if then.get(module) != now.get(module) {
                out.insert(KeyKind::GrownGlobal, module);
            }
        }
    }

    /// The globals of the module `module` a statement of the project binds again or deletes
    /// through the module object (`work.OFFLINE = True`), as the code `asker` names finds them. A
    /// call that does so (`setattr`, a patch) is outside the bindings the path facts take as given.
    pub(crate) fn stated_elsewhere(
        &self,
        module: &str,
        asker: super::Asker,
    ) -> impl Iterator<Item = &str> {
        self.read(|k| k.note(KeyKind::GrownGlobal, module));
        (self.stated_globals.get(module).into_iter().flatten())
            .filter(move |(_, production)| **production || asker == super::Asker::Tests)
            .map(|(name, _)| name.as_str())
    }
}
