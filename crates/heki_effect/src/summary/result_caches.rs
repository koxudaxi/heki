//! What keeps a function's results ([`crate::EffectSummary::result_cache`]).

use super::Extractor;
use crate::ModuleDecls;
use crate::cache_flow::{derived_from, hand_memo};
use crate::fresh::{computes, starts_empty};
use crate::readonly::{CachedResult, Keeper, ResultCache, annotated_kind, cache_decorator};
use crate::resolver::{Val, named_callee};
use heki_ir::walk::{Budget, Def, Use};
use heki_ir::{BuiltinKind, FunctionKind, InstKind, IrFunction, VarId};

impl Extractor<'_> {
    /// Whether a `functools` cache is a registry, or the memo the function fills and reads its
    /// results back from ([`hand_memo`]) with its exact [`CachedResult`]. A decorator that may not
    /// run the body or may hand out another object leaves the body telling nothing of a result.
    pub(super) fn find_result_cache(&mut self) {
        let f = self.f;
        if self.is_registry() == Some(true) {
            self.summary.result_cache = Some(ResultCache::Registry);
        }
        if self.summary.result_cache.is_some()
            || self.summary.decorator_may_replace()
            || self.summary.is_generator
            || f.kind != FunctionKind::Sync
            || f.is_module_body
        {
            return;
        }
        let receiver = f.owner_class_qualname.is_some()
            && !f.has_decorator(&["staticmethod"], heki_ast::Branches::Any);
        let class_of = |v: VarId| match self.types.get(&v) {
            Some(Val::Inst(class, _)) => Some(class.as_str()),
            _ => None,
        };
        let found = hand_memo(self.shape, &self.live, receiver, &self.returned, class_of);
        let Some(found) = found else {
            return;
        };
        if found.exact {
            self.summary.cached_result = memo_cached_result(f, self.cx.module);
        }
        self.summary.result_cache = Some(ResultCache::Memo(Box::new(found.memo)));
    }

    /// Whether the function's `functools` cache keeps new empty containers for its callers to fill
    /// ([`ResultCache::Registry`]): it returns one on every path, makes them from none of its
    /// arguments and only returns them (`rows.append(name)` makes `rows` a result).
    fn is_registry(&self) -> Option<bool> {
        let (f, shape, returned) = (self.f, self.shape, &self.returned);
        cache_decorator(&f.decorators, self.cx.module)?;
        self.live.returned(f)?;
        let params = f.params.iter().map(|p| p.var).collect();
        let derived = derived_from(shape, &Budget::of_function("registry", f), &params)?;
        let is_empty = |kind: &InstKind| {
            let callee = named_callee(kind, |v| self.val(v)).map(|(callee, ..)| callee.fqn());
            let standard = |c: &&str| c.starts_with("builtins.") || c.starts_with("collections.");
            starts_empty(kind, callee.as_deref().filter(standard).unwrap_or(""))
        };
        let only_returned = |u: &Use| match *u {
            Use::Inst(b, i) => (f.block(b).insts[i as usize].kind.dst())
                .is_some_and(|dst| returned.contains_key(&dst)),
            Use::Phi(b, i) => returned.contains_key(&f.block(b).phis[i as usize].dst),
            Use::Terminator(_) => true,
        };
        let is_new = |&v: &VarId| match shape.inst(v).map(|i| &i.kind) {
            Some(InstKind::Copy { .. }) => true,
            Some(InstKind::AllocBuiltin { kind, .. }) if *kind == BuiltinKind::Tuple => false,
            Some(kind) => is_empty(kind) && !computes(shape, &derived, v),
            None => matches!(shape.def(v), Def::Phi(..)),
        };
        let kept = |v: &VarId| is_new(v) && shape.readers(*v).iter().all(only_returned);
        let all_kept = (returned.iter()).all(|(v, step)| !step.from_object || kept(v));
        // A nested function reads a captured variable where no use of its value shows it.
        Some(!returned.is_empty() && f.captured_vars.is_empty() && all_kept)
    }
}

/// The [`CachedResult`] of a function whose every return hands out the object a memo it fills
/// keeps, from one container named as a cache or memo under one key
/// ([`crate::cache_flow::MemoFound::exact`]): decorated only as a cache may be, and its return
/// annotation names a container kind (R2). The value a call finding its key kept returns was
/// built by an earlier call or put there by other code, so construction establishes no kind.
fn memo_cached_result(f: &IrFunction, module: &ModuleDecls) -> Option<CachedResult> {
    let beside_cache = |d: &String| crate::decorators::is(d, module, |k| k.beside_cache);
    if !f.decorators.iter().all(beside_cache) {
        return None;
    }
    let kind = annotated_kind(f.return_annotation.as_deref()?, module)?;
    Some(CachedResult {
        keeper: Keeper::Memo,
        kind,
        built: false,
    })
}
