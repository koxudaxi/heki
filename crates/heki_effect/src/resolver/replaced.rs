//! Whether a library method runs what a project class binds instead of what its row describes.

use super::{TypeCtx, Val};

impl TypeCtx<'_> {
    /// Whether the library method `symbol`, run on an instance of `class` (of any class the
    /// value may be, R2), may run what a project class binds instead of what its row describes
    /// ([`ProjectDecls::replaces_delegate`]): the call `super()` makes in a method of the
    /// class, and the one through the library class object with the instance passed first
    /// (`httpx.Client.get(self, url)`), which runs the same method on the same instance.
    pub(super) fn runs_replaced(&self, class: &str, symbol: &str) -> bool {
        let names = !self.kb.replaceable_names(symbol).is_empty();
        let effect_through = self.kb.effect_through(symbol).is_some();
        (names || effect_through)
            && (self.project.value_classes(class).iter()).any(|c| {
                let mro = self.project.mro(c);
                (self.project).replaces_delegate(&mro, symbol, self.kb, self.asker())
            })
    }

    /// Whether a call of the library method `symbol` through its class object, handed the instance
    /// `handed`, may ([`Self::runs_replaced`]). An instance heki does not know, or one passed by
    /// keyword, may be of any class deriving from the library's.
    pub(super) fn handed_replaces(&self, handed: Option<&Val>, symbol: &str) -> bool {
        match handed {
            Some(Val::Inst(class, _)) => self.runs_replaced(class, symbol),
            Some(Val::Union(classes)) => classes.iter().any(|c| self.runs_replaced(c, symbol)),
            _ => (symbol.rsplit_once('.'))
                .is_some_and(|(class, _)| self.runs_replaced(class, symbol)),
        }
    }
}
