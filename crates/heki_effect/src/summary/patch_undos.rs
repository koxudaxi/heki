//! The calls of catalog rows that say what is undone of them (`[[patches]]` with an `undo`):
//! `monkeypatch.delitem(sys.modules, "pets", raising=False)` records nothing to undo when the
//! name is absent, `monkeypatch.syspath_prepend(path)` restores the whole `sys.path`
//! ([`crate::EffectSummary::patch_undos`]).

use super::Extractor;
use crate::PatchUndoSite;
use crate::patches::{self, Holder, ItemContainer, Name, PatchWrite};
use crate::resolver::Val;
use heki_ast::Span;
use heki_ir::{ConstLiteral, VarId};
use heki_kb::Patch;

impl Extractor<'_> {
    /// The fact of a call of `patch`'s row at `span`, when the row says what it undoes.
    pub(super) fn patch_undo_site(
        &self,
        symbol: &str,
        patch: &Patch,
        (args, kwargs): (&[VarId], &[(Option<&str>, VarId)]),
        string: impl Fn(VarId) -> Option<Option<String>>,
        span: Span,
    ) -> Option<PatchUndoSite> {
        let undo = patch.undo?;
        let named = |holder: Holder<VarId>| match holder {
            Holder::Arg(v) => self.object_name(v),
            Holder::Dotted(text) => Some(text),
            Holder::Unknown => None,
        };
        let (target, key) = match patches::patch_item(patch, args, kwargs, None) {
            Some((container, key)) => {
                let target = match container {
                    ItemContainer::Arg(v) => self.object_name(v),
                    ItemContainer::Library(dotted) => Some(dotted),
                };
                (target, self.resolved_str(key))
            }
            None => match patches::patch_writes(patch, args, kwargs, string)
                .into_iter()
                .next()
            {
                Some(PatchWrite::Attr { holder, name, .. }) => {
                    let key = match name {
                        Name::Arg(v) => self.resolved_str(v),
                        name => name.named(),
                    };
                    (named(holder), key)
                }
                _ => (patch.state.clone(), None),
            },
        };
        let raising = patches::argument_at(patch, args, kwargs, patch.raising);
        let raising_false =
            raising.is_some_and(|v| matches!(self.constant(v), Some(ConstLiteral::Bool(false))));
        Some(PatchUndoSite {
            symbol: symbol.to_owned(),
            undo,
            target,
            key,
            raising_false,
            span,
        })
    }

    /// The name of the module, class or library object `v` holds.
    fn object_name(&self, v: VarId) -> Option<String> {
        match self.val(v)? {
            Val::Ref(fqn) => Some(fqn.clone()),
            _ => None,
        }
    }
}
