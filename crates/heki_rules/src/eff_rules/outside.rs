//! What a search finds of the state and the libraries around the code it reaches: the changes of
//! state that was there before the call (`global-state`), the calls of library functions the
//! catalog says nothing of (`unknown`), and the methods no project class implements.

use super::lattice::{CatalogToken, Fact};
use super::{Boundary, Found, Listed, ListedWhat, Place, Reach, chain_to, count_fact, note_listed};
use crate::CheckContext;
use crate::mut_rules::SiteId;
use heki_ast::Span;
use heki_effect::{
    AccessKind, Asker, Blind, CallHop, CallSite, ChangedObject, EffectSummary, FuncKey, SharedState,
};
use std::collections::BTreeMap;
use std::path::Path;

/// What a method no project class implements is called in a report.
pub(super) const UNIMPLEMENTED: &str = "a method no project class implements";

/// What a search found of [`Fact::GlobalState`] and [`Fact::Unknown`].
#[derive(Default)]
pub(super) struct Outside {
    /// The first change of global state, what it changes, and the site of each.
    state: BTreeMap<(), (Found, String)>,
    /// The calls the catalog says nothing of, by library.
    unknown: BTreeMap<String, Found>,
}

/// A report of what a search found, before the boundary's own words.
pub(super) struct OutsideReport<'r> {
    pub fact: Fact,
    pub found: &'r Found,
    pub target: String,
    pub message: String,
    pub help: Option<String>,
}

impl Outside {
    pub(super) fn is_empty(&self) -> bool {
        self.state.is_empty() && self.unknown.is_empty()
    }

    /// One report for the changes of global state, and one for each library.
    pub(super) fn worded(&self, cx: &CheckContext<'_>, scope: &str) -> Vec<OutsideReport<'_>> {
        let via = |found: &Found, hops: usize| match found.chain.as_slice() {
            [first, ..] if found.chain.len() > hops => format!(" via `{}`", first.callee),
            _ => String::new(),
        };
        let state = self.state.values().map(|(found, what)| {
            // A call changing it ends the chain, and names itself.
            let named = found
                .chain
                .last()
                .is_some_and(|h| *what == format!("`{}`", h.callee));
            let via = via(found, usize::from(named));
            OutsideReport {
                fact: Fact::GlobalState,
                found,
                target: "global-state".to_owned(),
                message: format!("`{scope}` changes global state ({what}{via})"),
                help: None,
            }
        });
        let unknown = self.unknown.iter().map(|(library, found)| {
            let symbol = found.chain.last().map_or("", |h| h.callee.as_str());
            let via = via(found, 1);
            OutsideReport {
                fact: Fact::Unknown,
                found,
                target: format!("unknown:{library}"),
                message: format!(
                    "`{scope}` reaches a call of `{library}` whose effects the ecosystem catalog \
                     does not give (`{symbol}`{via})"
                ),
                help: Some(unknown_help(cx, library)),
            }
        });
        state.chain(unknown).collect()
    }
}

/// How to say what the functions of `library` do. Allowing all of them also allows those the
/// catalog says do I/O, so it is offered for a library without one.
fn unknown_help(cx: &CheckContext<'_>, library: &str) -> String {
    let say = "say what it does in `[[tool.heki.ecosystem]]` (`effects = []` for nothing)";
    let below = format!("{library}.");
    let does_io = (cx.kb.entries.range(below.clone()..))
        .take_while(|(symbol, _)| symbol.starts_with(&below))
        .flat_map(|(_, e)| {
            (e.effects.iter()).chain(e.cases.iter().flat_map(|c| c.effects.iter().flatten()))
        })
        .any(|e| e.is_category());
    if does_io {
        say.to_owned()
    } else {
        format!("{say}, or allow the library with `allow-calls = [\"{library}.*\"]`")
    }
}

/// Whether `func` is an abstract method that no project class implements: a call of it runs code
/// heki does not see.
pub(super) fn unimplemented(cx: &CheckContext<'_>, func: &FuncKey) -> bool {
    let Some(summary) = cx.index.summary(func).filter(|s| s.is_abstract()) else {
        return false;
    };
    let Some(owner) = &summary.owner_class_qualname else {
        return false;
    };
    let class = format!("{}.{owner}", func.module);
    let method = func.qualname.rsplit('.').next().unwrap_or(&func.qualname);
    !(cx.decls.subclasses_of(&class, Asker::Tests).iter())
        .filter_map(|sub| cx.decls.mro_method(sub, method))
        .any(|k| !cx.index.summary(&k).is_some_and(EffectSummary::is_abstract))
}

impl<'a> Reach<'a> {
    /// What node `i`'s own body changes and calls outside the project's code, of the facts the
    /// boundary forbids.
    pub(super) fn collect_outside(
        &mut self,
        cx: &CheckContext<'_>,
        b: &Boundary,
        (i, func): (usize, &FuncKey),
        own: &[(&'a Path, &'a CallSite)],
    ) {
        // A process has its own copy of the state.
        if b.forbidden.fact(Fact::GlobalState).is_some() && self.place[i] != Place::Process {
            let calls: Vec<&CallSite> = own.iter().map(|(_, site)| *site).collect();
            self.collect_state(cx, b, (i, func), &calls);
            self.collect_objects(cx, b, (i, func), &calls);
            self.collect_process_state(cx, b, i, func);
        }
        if b.forbidden.fact(Fact::Unknown).is_some() {
            self.collect_unknown(cx, b, i, func);
        }
    }

    /// Record the change of `what` at `span` of node `i`'s body, made by the call of `callee`
    /// when it is one.
    fn note_state(
        &mut self,
        cx: &CheckContext<'_>,
        (i, func): (usize, &FuncKey),
        (what, span): (String, Span),
        callee: Option<String>,
    ) {
        if self.outside_root(i, span) {
            return;
        }
        count_fact();
        let nodes = &self.nodes;
        let caller = self.owner_name(i).unwrap_or(func);
        let (found, _) = self.outside.state.entry(()).or_insert_with(|| {
            let mut chain = chain_to(nodes, i);
            chain.extend(callee.map(|callee| CallHop {
                caller: caller.clone(),
                callee,
                span,
                path: cx.index.file_of(func).expect("summarized").to_path_buf(),
            }));
            (Found::at(chain, span, ""), what)
        });
        found.sites.insert((func.fqn(), span));
    }

    /// The module globals the body changes, and those its calls hand to a callee that changes
    /// them.
    fn collect_state(
        &mut self,
        cx: &CheckContext<'_>,
        b: &Boundary,
        (i, func): (usize, &FuncKey),
        calls: &[&CallSite],
    ) {
        let Some(summary) = cx.index.summary(func) else {
            return;
        };
        let environ = b
            .token_place(CatalogToken::WritesEnvironmentVariables)
            .is_some();
        let module = cx.decls.module(&func.module);
        // The name a report gives the global, unless it is no change of one that counts here.
        let global = |state: &SharedState| {
            let SharedState::Global(name) = state else {
                return None;
            };
            let fqn = module.map_or_else(|| name.clone(), |m| m.global_read(name));
            // Another token reports a change of the variables, and a module body binds and
            // fills the names of its module.
            let elsewhere = environ && (fqn == "os.environ" || fqn == "os");
            let defines = func.qualname == "<module>" && fqn == format!("{}.{name}", func.module);
            (!elsewhere && !defines).then(|| match name.as_str() {
                "" => "a module global".to_owned(),
                name => format!("`{name}`"),
            })
        };
        for (state, span) in summary.changed_state() {
            if let Some(what) = global(state) {
                self.note_state(cx, (i, func), (what, *span), None);
            }
        }
        for handed in cx.index.handed_changes(func, calls) {
            let callee = &handed.callee.callee;
            let Some(what) = global(handed.state) else {
                continue;
            };
            if b.allows_callee(callee) {
                b.mark_callee(callee);
                continue;
            }
            let change = (what, handed.site.span);
            self.note_state(cx, (i, func), change, Some(callee.fqn()));
        }
    }

    /// The changes of the class objects and of the objects other functions keep.
    fn collect_objects(
        &mut self,
        cx: &CheckContext<'_>,
        b: &Boundary,
        (i, func): (usize, &FuncKey),
        calls: &[&CallSite],
    ) {
        for change in cx.index.earlier_changes(func, calls) {
            let callee = change.callee.map(|bc| &bc.callee);
            if let Some(callee) = callee.filter(|k| b.allows_callee(k)) {
                b.mark_callee(callee);
                continue;
            }
            let what = match change.object {
                ChangedObject::Class(class) => {
                    format!("`{}`", class.rsplit('.').next().unwrap_or(class))
                }
                ChangedObject::ReturnedBy(func) => format!("an object `{}` returns", func.fqn()),
            };
            let change = (what, change.span);
            self.note_state(cx, (i, func), change, callee.map(FuncKey::fqn));
        }
    }

    /// The calls that change the state of the process (`os.chdir`).
    fn collect_process_state(
        &mut self,
        cx: &CheckContext<'_>,
        b: &Boundary,
        i: usize,
        func: &FuncKey,
    ) {
        for (_, access) in cx.external_accesses(func) {
            let changes = access.kind == AccessKind::Call
                && !access.reads_state
                && (cx.kb.lookup(&access.name)).is_some_and(|e| e.process_state().is_some());
            if !changes {
                continue;
            }
            if b.allows_symbol(cx, &access.name) {
                b.mark_named(cx, &access.name, &access.name);
                continue;
            }
            let change = (format!("`{}`", access.name), access.span);
            self.note_state(cx, (i, func), change, Some(access.name.clone()));
        }
    }

    /// The calls of library functions the catalog says nothing of.
    fn collect_unknown(&mut self, cx: &CheckContext<'_>, b: &Boundary, i: usize, func: &FuncKey) {
        let path = cx.index.file_of(func).expect("summarized");
        let blind = cx.index.files[path].blind_calls_of(func);
        let named = self.name_of(i, func).clone();
        for call in self.facts(i, |m| &m.blind, blind, |c| c.span) {
            let Blind::Uncatalogued { symbol, .. } = &call.blind else {
                continue;
            };
            if b.allows_symbol(cx, symbol) {
                b.mark_named(cx, symbol, symbol);
                continue;
            }
            let library = (cx.kb.io_module_of(symbol))
                .unwrap_or_else(|| symbol.split('.').next().unwrap_or(symbol));
            let site: SiteId = (func.fqn(), call.span);
            let nodes = &self.nodes;
            note_listed(
                &mut self.outside.unknown,
                library.to_owned(),
                site,
                || {
                    let mut chain = chain_to(nodes, i);
                    chain.push(CallHop {
                        caller: named.clone(),
                        callee: symbol.clone(),
                        span: call.span,
                        path: path.to_path_buf(),
                    });
                    (chain, call.span, "")
                },
                || Listed {
                    path: path.to_path_buf(),
                    span: call.span,
                    function: named.fqn(),
                    what: ListedWhat::Call {
                        callee: Some(symbol.clone()),
                        reason: "uncatalogued",
                        parameter: None,
                    },
                },
            );
        }
    }
}
