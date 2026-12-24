//! What the `import-boundaries` contracts judge, noted as they judge it for `heki inspect
//! --contracts`.

use super::{Run, Verdict};
use crate::contract_view::sites::JudgedImports;
use heki_ast::Span;

impl Run<'_, '_, '_> {
    /// Add to what the table of contract `c` judged, in a run that counts it.
    pub(super) fn note_imports(&self, c: usize, add: impl FnOnce(&mut JudgedImports)) {
        if let Some(notes) = self.contracts.notes {
            let rule = self.contracts.contracts[c].rule;
            let table = (self.cx.config.sources).written("import-boundaries", rule);
            notes.with_imports(table, add);
        }
    }

    /// Note that contract `c` came to `verdict` on the import at `span` of the importer `m`, or on
    /// what a chain from it leads to: the import may be both judged and open.
    pub(super) fn note_verdict(&self, (c, m): (usize, u32), span: Span, verdict: &Verdict) {
        self.note_imports(c, |judged| {
            let (rule, sites) = match verdict {
                Verdict::Missing => return,
                Verdict::Open(..) => ("IMP202", &mut judged.unresolved),
                Verdict::Fine | Verdict::Breaks(_) => ("IMP201", &mut judged.checked),
            };
            let path = self.cx.rel_path(self.graph.path(m));
            if self.cx.selection.is_enabled_for(rule, &path) {
                sites.insert((m, span));
            }
        });
    }
}
