//! `module-reads`: the modules an importer reaches by value and the names it reads of them,
//! judged as the imports taking them (`heki_effect::AccessKind::ModuleRead`).

use super::tier::leave_open;
use super::{ImportContract, Imported, Run, Verdict, reached_modules};
use crate::NamePart;
use crate::mut_rules::contract_places;
use crate::patterns::PartIndex;
use crate::premises::MODULE_READ;
use heki_effect::imports::{ModuleRef, Timing};
use heki_effect::{AccessKind, ExternalAccess};
use heki_env::HekiConfig;
use heki_ir::walk::Answer;

/// The `forbid-imports` entries of the import boundaries with `module-reads = "report"`, when
/// there is one. An entry that is no pattern is left out: a group names no name of a module, and a
/// bad one is a configuration error of the rule.
pub(crate) fn forbidden_names(config: &HekiConfig) -> Option<PartIndex> {
    const CONTEXT: &str = "import-boundaries.forbid-imports";
    let mut counting = (config.import_boundaries.iter())
        .filter(|b| b.module_reads.as_deref() == Some("report"))
        .peekable();
    counting.peek()?;
    let parts: Vec<NamePart> = (counting.flat_map(|b| &b.forbid_imports))
        .filter_map(|text| NamePart::new(text, text, CONTEXT).ok())
        .collect();
    PartIndex::new(parts.iter().enumerate(), CONTEXT).ok()
}

impl ImportContract<'_> {
    /// Whether the contract is about the name that `read` takes: an entry of `forbid-imports`
    /// names it, and none forbids the whole module, as `app.billing.*` does `app.billing`. The
    /// report is then the one of the module's import, not one for each name read.
    fn judges_name(&self, read: Imported<'_>) -> bool {
        let forbidden = &self.forbidden.patterns;
        let whole = Imported {
            taken: None,
            ..read
        };
        forbidden.iter().any(|p| p.names(read)) && !forbidden.iter().any(|p| p.matches(whole))
    }
}

impl<'r> Run<'r, '_, '_> {
    /// What module `m` reads by value, each with the function reading it and when, that contract
    /// `c` counts, in source order.
    fn counted_reads(&self, c: usize, m: u32) -> Vec<(&'r str, &'r ExternalAccess, Timing)> {
        let contract = &self.contracts.contracts[c];
        let importer = self.graph.name(ModuleRef::Project(m));
        let mut reads: Vec<(&str, &ExternalAccess, Timing)> = (self.graph.accesses(m))
            .filter(|(key, _)| key.module == importer)
            .filter_map(|(key, a)| match a.kind {
                AccessKind::ModuleRead(timing) => Some((key.qualname.as_str(), a, timing)),
                _ => None,
            })
            .filter(|&(_, _, timing)| contract.counts(Answer::Known(timing)))
            .collect();
        reads.sort_by_key(|&(qualname, a, _)| (a.span.start, qualname, &a.name));
        reads
    }

    /// Contract `c` on what module `m` reads by value: a module is judged as an import that names
    /// no module by its spelling, so one of `relative-imports` is allowed, and a name of a module
    /// (`module:name`) as `from module import name` takes it. A read loads nothing, so a `reach`
    /// contract judges it in its importer alone, counted by the timing an import there would have
    /// (`type-checking`, `reach = "import-time"`). Its report's target is that of the import: both
    /// in one function share one baseline entry.
    pub(super) fn module_reads(&mut self, c: usize, m: u32) {
        let (contracts, graph) = (self.contracts, self.graph);
        let contract = &contracts.contracts[c];
        let importer = graph.name(ModuleRef::Project(m));
        for (qualname, read, timing) in self.counted_reads(c, m) {
            let (name, taken) = match read.name.split_once(':') {
                Some((module, taken)) => (module, Some(taken)),
                None => (read.name.as_str(), None),
            };
            let analyzed = graph.module(name).is_some();
            let left_out = || contracts.judges_missing(c, name) && self.cx.decls.is_left_out(name);
            let module = Imported {
                analyzed,
                taken,
                ..Imported::named(name, analyzed || left_out()).by(Some(self.importer(m)))
            };
            if taken.is_some() && !contract.judges_name(module) {
                continue;
            }
            self.note_verdict((c, m), read.span, &Verdict::Fine);
            let Some(breach) = contracts.judge(c, importer, module, false, taken.is_none()) else {
                continue;
            };
            let broken = [(read.shown(), breach)];
            let how = read.kind.describe();
            let how = match timing {
                Timing::TypeChecking => format!(" {how} under `TYPE_CHECKING`"),
                _ => format!(" {how}"),
            };
            let message = format!(
                "`{qualname}` reads {}",
                contract.breaks_text(&broken, importer, &how)
            );
            let entries = contract.entry(breach).into_iter().collect();
            let help = contract.help(&broken, importer);
            if let Some(d) = self.cx.emit_in(
                self.out,
                "IMP201",
                graph.path(m),
                read.span,
                qualname,
                read.shown(),
                message,
                help,
                &[],
            ) {
                d.contracts = contract_places([contract.place()]);
                d.contract_entries = entries;
                d.reached = reached_modules([read.shown()]);
                leave_open(self.cx, d, &[&MODULE_READ]);
            }
        }
    }
}
