//! The facts of functions that are kept beside their summaries, in the opt-in tables of the file
//! ([`OptInTables::fresh_returns`], [`OptInTables::relation_reads`]): only the functions that
//! have one pay for it. Each is a local fact, and a final one that propagation makes of it and
//! of the final facts of the function's callees.

use crate::fresh::{FreshReturn, FreshReturns};
use crate::relation_reads::{FinalReads, LocalReads, RelationReads, Resolved};
use crate::{CallSite, FileSummary, FuncKey, OptInTables, ProjectIndex};
use heki_ast::Span;
use rustc_hash::FxHashMap;
use std::cell::OnceCell;

/// The tables of a file that hold them.
pub type Tables = (FreshReturns, RelationReads);

/// The local facts of one function.
pub(crate) struct LocalBeside {
    pub fresh: Option<FreshReturn>,
    pub relations: Option<LocalReads>,
}

/// The final facts of one function.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Beside {
    fresh: Option<FreshReturn>,
    relations: Option<FinalReads>,
}

impl FileSummary {
    /// Files the facts of a definition of `func`, before its summary: another definition of the
    /// name may have been filed.
    pub(crate) fn file_beside(&mut self, func: &FuncKey, facts: LocalBeside, migration: bool) {
        if self.local_functions.contains_key(func) {
            if let Some(tables) = &mut self.opt_in_tables {
                tables.fresh_returns.join_definition(func, facts.fresh);
                // Which definition a call runs is open.
                tables.relation_reads.local.remove(func);
            }
            return;
        }
        if let Some(fact) = facts.fresh {
            (self.opt_in_tables_mut().fresh_returns.local).insert(func.clone(), fact);
        }
        if let Some(mut reads) = facts.relations {
            reads.migration = migration;
            (self.opt_in_tables_mut().relation_reads.local).insert(func.clone(), reads);
        }
    }
}

impl OptInTables {
    pub(crate) fn held_beside(&self, func: &FuncKey) -> Beside {
        Beside {
            fresh: self.fresh_returns.resolved.get(func).cloned(),
            relations: self.relation_reads.resolved.get(func).cloned(),
        }
    }

    /// The final facts of `func` before propagation.
    pub(crate) fn reset_beside(&mut self, func: &FuncKey) {
        self.fresh_returns.reset(func);
        self.relation_reads.resolved.remove(func);
    }

    /// [`Self::reset_beside`] of every function.
    pub(crate) fn reset_all_beside(&mut self) {
        self.fresh_returns.resolved = self.fresh_returns.local.clone();
        self.relation_reads.resolved.clear();
    }

    /// Takes the final facts of `held`, the tables of the same functions.
    pub(crate) fn take_beside(&mut self, held: Tables) {
        self.fresh_returns.resolved = held.0.resolved;
        self.relation_reads.resolved = held.1.resolved;
    }

    pub fn tables_beside(&self) -> Tables {
        (self.fresh_returns.clone(), self.relation_reads.clone())
    }
}

impl ProjectIndex {
    fn tables_of(&self, func: &FuncKey) -> Option<&OptInTables> {
        let file = self.files.get(self.defined(func)?.1)?;
        file.opt_in_tables.as_deref()
    }

    /// The final `MUT119` fact of `func` ([`FreshReturns::resolved`]), if it has one.
    pub fn fresh_return(&self, func: &FuncKey) -> Option<&FreshReturn> {
        self.tables_of(func)?.fresh_returns.resolved.get(func)
    }

    /// The final `EFF126` facts of `func` ([`RelationReads::resolved`]), if it has any.
    pub fn relation_reads(&self, func: &FuncKey) -> Option<&FinalReads> {
        self.tables_of(func)?.relation_reads.resolved.get(func)
    }

    pub(crate) fn final_beside(&self, func: &FuncKey) -> Beside {
        (self.tables_of(func)).map_or_else(Beside::default, |tables| tables.held_beside(func))
    }

    /// The final facts of `func`, from its local ones and the final ones of its callees outside
    /// the call cycle being computed (`in_scc`). It returns a new container when each project
    /// function that its local fact names returns one of the same kind on every return. `sites`:
    /// the call sites of `func`.
    pub(crate) fn resolve_beside<'s>(
        &'s self,
        func: &FuncKey,
        in_scc: &dyn Fn(&FuncKey) -> bool,
        sites: impl Fn() -> Vec<&'s CallSite>,
    ) -> Beside {
        let Some(tables) = self.tables_of(func) else {
            return Beside::default();
        };
        let fresh = tables.fresh_returns.local.get(func).and_then(|local| {
            let mut fact = FreshReturn {
                calls: Vec::new(),
                ..*local
            };
            let mut callees = local
                .calls
                .iter()
                .map(|k| self.fresh_return(k).filter(|_| !in_scc(k)));
            callees
                .all(|callee| fact.join_callee(callee))
                .then_some(fact)
        });
        let local = tables.relation_reads.local.get(func);
        let relations = local.map(|local| self.resolve_reads(func, local, in_scc, sites).facts);
        Beside { fresh, relations }
    }

    /// What `func`, of the facts `local` and the call sites `sites`, reads of the relations of its
    /// parameters and in its loops. The index has the facts of one file of a module name.
    pub fn resolve_reads<'s>(
        &'s self,
        func: &FuncKey,
        local: &LocalReads,
        in_scc: &dyn Fn(&FuncKey) -> bool,
        sites: impl Fn() -> Vec<&'s CallSite>,
    ) -> Resolved {
        let callee = |k: &FuncKey| self.relation_reads(k).filter(|_| !in_scc(k));
        let by_span = OnceCell::new();
        let kept = || {
            let mut by_span: FxHashMap<Span, Vec<_>> = FxHashMap::default();
            let mut runs = FxHashMap::default();
            for site in sites() {
                for bc in site.project_callees() {
                    by_span.entry(site.span).or_default().push((site, bc));
                    if !site.never_runs {
                        runs.entry(&bc.callee).or_insert((site, bc));
                    }
                }
            }
            (by_span, runs)
        };
        let site = |span: Span, k: &FuncKey| {
            let (by_span, runs) = by_span.get_or_init(kept);
            let here = by_span.get(&span)?.iter().find(|(_, bc)| bc.callee == *k)?;
            // Another site says where the generator or the coroutine made here runs, if it does.
            Some(*(runs.get(k).filter(|_| here.0.never_runs)).unwrap_or(here))
        };
        local.resolve(func, callee, site)
    }

    /// Stores the final facts of `func`, a propagation node, as [`crate::callgraph`] stores its
    /// summary.
    pub(crate) fn store_beside(&mut self, func: &FuncKey, facts: Beside) {
        let tables = (self.files.get_mut(&self.func_files[func]))
            .and_then(|file| file.opt_in_tables.as_mut())
            .expect("facts beside a summary come from the tables of its file");
        match facts.fresh {
            Some(fact) => tables.fresh_returns.resolved.insert(func.clone(), fact),
            None => tables.fresh_returns.resolved.remove(func),
        };
        match facts.relations {
            Some(reads) => tables.relation_reads.resolved.insert(func.clone(), reads),
            None => tables.relation_reads.resolved.remove(func),
        };
    }
}
