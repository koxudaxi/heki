//! What a search finds of the state and the libraries around the code it reaches: the changes of
//! state that was there before the call (`global-state`), the calls of library functions the
//! catalog says nothing of (`unknown`), and the methods no project class implements.

use super::lattice::Fact;
use super::param_changes::{ParamChange, param_changes};
use super::{
    Boundary, Found, Handed, Listed, ListedWhat, Reach, Unjudged, chain_to, count_fact,
    note_listed, write_hits,
};
use crate::allowance_uses::{EntryMarks, marks_made};
use crate::mut_rules::{ContractTarget, SiteId};
use crate::{CheckContext, SharedSites};

use heki_ast::Span;
use heki_effect::{
    AccessKind, Asker, Blind, BlindCall, BoundCallee, CallHop, CallSite, CallTarget, EffectSummary,
    ExternalAccess, Facts, FuncKey, NewArg, SharedState, TypedFieldReadSite, TypedFieldWriteSite,
    WriteKind,
};
use heki_kb::{EcosystemEntry, EnvironmentWrite, ProcessStateWrite};
use std::collections::{BTreeMap, BTreeSet};

/// What a method no project class implements is called in a report.
pub(super) const UNIMPLEMENTED: &str = "a method no project class implements";

/// What an access of an attribute that runs code no call follows is called in a report.
pub(super) const ACCESS: &str = "an attribute that runs code heki does not follow";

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

    /// The calls of which heki does not know what they do.
    pub(super) fn unknown(&self) -> impl Iterator<Item = &Found> {
        self.unknown.values()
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
/// heki does not see. For the code of `caller`, a class of a test module is none.
pub(super) fn unimplemented(cx: &CheckContext<'_>, caller: &FuncKey, func: &FuncKey) -> bool {
    let summary = cx.index.summary(func).filter(|s| s.is_abstract());
    let Some(owner) = summary.and_then(|s| s.owner_class_qualname.as_ref()) else {
        return false;
    };
    let class = format!("{}.{owner}", func.module);
    let method = func.qualname.rsplit('.').next().unwrap_or(&func.qualname);
    let asker = Asker::of((cx.decls.module(&caller.module)).is_some_and(|m| m.test_module));
    !(cx.decls.subclasses_of(&class, asker).iter())
        .filter_map(|sub| cx.decls.mro_method(sub, method))
        .any(|k| !cx.index.summary(&k).is_some_and(EffectSummary::is_abstract))
}

/// Whether an entry of `allowances` `names` the access, marking each that does as used.
fn allows(
    allowances: &[ContractTarget],
    marks: &EntryMarks,
    names: impl Fn(&ContractTarget) -> bool,
) -> bool {
    let naming = (allowances.iter().enumerate()).filter(|(_, t)| names(t));
    naming.fold(false, |_, (position, _)| {
        marks.set(position);
        true
    })
}

/// What [`Reach::reads_new`] says of an access.
pub(super) type ReadsNew = Option<[bool; 2]>;

impl Boundary {
    /// Whether the accessors of the property `property`, whose facts share one summary, only
    /// read and store attributes of their object, the stores in the setter or the deleter: the
    /// assignment is the change of the object, and a read makes none. `read` as
    /// [`Reach::reads_new`] gives it.
    pub(super) fn keeps_to_its_object(
        &self,
        cx: &CheckContext<'_>,
        sites: &SharedSites<'_>,
        (property, read): (&FuncKey, ReadsNew),
    ) -> bool {
        let asked = (property.clone(), read);
        if let Some(known) = self.keep_to_object.borrow().get(&asked) {
            return *known;
        }
        let quiet = |(_, site): &(_, &CallSite)| {
            matches!(&site.target, CallTarget::Layer2 { effects, .. }
                if effects.iter().all(|e| self.forbidden.effect(*e).is_none()))
        };
        let marked = marks_made();
        let keeps =
            sites.followed(property).iter().all(quiet) && self.only_stores(cx, property, read);
        // An allowance deciding it is used by every function that reads the property.
        if marks_made() == marked {
            (self.keep_to_object.borrow_mut()).insert(asked, keeps);
        }
        keeps
    }

    /// [`Self::keeps_to_its_object`] of a property whose accessors make no call the boundary
    /// follows, by the facts its own tokens and lists read: a summary also holds those another
    /// boundary asks for.
    fn only_stores(&self, cx: &CheckContext<'_>, property: &FuncKey, read: ReadsNew) -> bool {
        let of_object = |state: &SharedState| matches!(state, SharedState::Param { param: 0, .. });
        let keeps_state = |s: &EffectSummary| {
            let stores: BTreeSet<Span> = (s.typed_field_write_sites.own.iter())
                .filter(|w| w.accessor.is_some() && w.kind.rebinds() && w.obj_params & 1 != 0)
                .map(|w| w.place.span)
                .collect();
            let own =
                |c: &ParamChange| c.param == 0 && c.places.iter().all(|at| stores.contains(at));
            param_changes(cx, property, s.body_facts()).iter().all(own)
                && s.outer_state().is_none_or(|o| {
                    o.changed.iter().all(|(state, _)| of_object(state))
                        && o.gives.iter().all(|g| of_object(&g.state))
                })
        };
        cx.index.summary(property).is_some_and(|s| {
            !s.unknown_calls
                && cx.index.blind_spots_of(property).is_empty()
                && !(cx.external_accesses(property)).any(|(_, a)| self.forbids_access(cx, a))
                && (!self.forbidden.changes_handed() || keeps_state(s))
                && !read.is_some_and(|new| self.may_use_forbidden(cx, (property, new), s))
        })
    }

    /// Whether reading the property `property`, whose accessors share the summary `s`, may write or
    /// read an attribute the boundary forbids by name and does not allow. The writes of a setter
    /// or a deleter are those of the function assigning or deleting the property
    /// ([`Reach::typed_writes`]). A write or a read heki ties to no class does not count: no site of
    /// one says which of the accessors it is in. A write of an attribute of the object itself
    /// constructs it where it is `new`.
    fn may_use_forbidden(
        &self,
        cx: &CheckContext<'_>,
        (property, new): (&FuncKey, [bool; 2]),
        s: &EffectSummary,
    ) -> bool {
        let asker = cx.decls.asker_of(property);
        let fresh = |w: &TypedFieldWriteSite| match &w.construction {
            NewArg::Param { param: 0, cond } => {
                cond.is_empty() && new[usize::from(!w.kind.rebinds())]
            }
            object => self.allow_fresh && object.is_new(),
        };
        let (allowed, marks) = (&self.allowances, &self.marks);
        let writes = |w: &TypedFieldWriteSite| {
            w.accessor.is_none()
                && !fresh(w)
                && !(write_hits(cx, property, &self.forbid_writes, w).1).is_empty()
                && !allows(&allowed.allow_writes, &marks.writes, |t| t.matches_write(w))
                && !self.allows_change(cx, property, w.place.span)
        };
        let reads = |r: &TypedFieldReadSite| {
            let names = |t: &ContractTarget| t.matches_read(cx.decls, asker, r);
            r.counts_for_contracts()
                && self.forbid_reads.iter().any(names)
                && !allows(&allowed.allow_reads, &marks.reads, names)
        };
        s.typed_field_write_sites.own.iter().any(writes)
            || s.typed_field_read_sites.iter().any(reads)
    }

    /// Whether a token or a list of the boundary forbids `access`.
    pub(super) fn forbids_access(&self, cx: &CheckContext<'_>, access: &ExternalAccess) -> bool {
        (access.kind == AccessKind::Call && self.calls)
            .then(|| self.forbid_calls.calling_external(access))
            .is_some_and(|calls| !calls.is_empty())
            || self.forbids_environment(cx, access).is_some()
            || self.forbids_environment_write(cx, access).is_some()
            || self.forbids_nondeterminism(cx, access).is_some()
            || (self.forbidden.fact(Fact::GlobalState).is_some() && changes_state(cx, access))
            || self.forbids_name(access).is_some()
    }
}

/// Whether `access` is a call that changes the state of this process.
fn changes_state(cx: &CheckContext<'_>, access: &ExternalAccess) -> bool {
    access.kind == AccessKind::Call
        && !access.leaves_state
        && (cx.kb.lookup(&access.name)).is_some_and(changes_process)
}

/// Whether a call of the library function `entry` changes the state of the process.
pub(crate) fn changes_process(entry: &EcosystemEntry) -> bool {
    entry
        .process_state()
        .is_some_and(ProcessStateWrite::by_call)
        || entry.environment_write() == Some(EnvironmentWrite::Call)
}

/// How a report names `state`, which the body of `func` changes or hands on, when it is state
/// outside its call. The variables of enclosing functions are not, nor what a module body binds
/// and fills under the names of its module.
pub(super) fn global_state(
    cx: &CheckContext<'_>,
    func: &FuncKey,
    state: &SharedState,
) -> Option<String> {
    let elsewhere = "an object it neither makes nor is passed";
    match state {
        SharedState::Global(name) if name.is_empty() => Some("a module global".to_owned()),
        SharedState::Global(name) => {
            let imported = cx.decls.module(&func.module)?.fixed_import(name).is_some();
            let defines = func.qualname == "<module>" && !imported && !name.contains('.');
            (!defines).then(|| format!("`{name}`"))
        }
        SharedState::Class(class) => {
            Some(format!("`{}`", class.rsplit('.').next().unwrap_or(class)))
        }
        SharedState::Elsewhere(_) => {
            (cx.index.whose(func, state, false).held).then(|| elsewhere.to_owned())
        }
        SharedState::Cell(_) | SharedState::Param { .. } => None,
    }
}

impl<'a> Reach<'a> {
    /// What node `i`'s own body changes and calls outside the project's code, of the facts the
    /// boundary forbids.
    pub(super) fn collect_outside(
        &mut self,
        cx: &CheckContext<'_>,
        b: &Boundary,
        (i, func): (usize, &FuncKey),
    ) {
        // A process has its own copy of the state.
        if b.forbidden.fact(Fact::GlobalState).is_some() && !self.place[i].changes_copies() {
            self.collect_state(cx, b, (i, func));
            self.collect_process_state(cx, b, i, func);
        }
        if b.forbidden.fact(Fact::Unknown).is_some() {
            self.collect_unknown(cx, b, i, func);
        }
    }

    /// Record the change of `what` at `span` of node `i`'s body, made by the call of `callee`
    /// when it is one, and reached by the calls `way` gives.
    fn note_state(
        &mut self,
        cx: &CheckContext<'_>,
        (i, func): (usize, &FuncKey),
        (what, span): (String, Span),
        callee: Option<String>,
        way: impl FnOnce(&Self) -> Vec<CallHop>,
    ) {
        if self.outside_root(i, span) {
            return;
        }
        count_fact();
        let site = (func.fqn(), span);
        if let Some((found, _)) = self.outside.state.get_mut(&()) {
            found.sites.insert(site);
            return;
        }
        let mut chain = way(self);
        chain.extend(callee.map(|callee| CallHop {
            caller: self.owner_name(i).unwrap_or(func).clone(),
            callee,
            span,
            path: cx.index.file_of(func).expect("summarized").to_path_buf(),
        }));
        let mut found = Found::at(chain, span, "");
        found.sites.insert(site);
        self.outside.state.insert((), (found, what));
    }

    /// The state outside its call that the body changes itself, but for what another token
    /// reports at the same place.
    fn collect_state(&mut self, cx: &CheckContext<'_>, b: &Boundary, (i, func): (usize, &FuncKey)) {
        let changed = cx
            .index
            .summary(func)
            .and_then(|s| s.outer_state())
            .map_or(&[][..], |o| &o.changed);
        for (state, span) in changed {
            let reported = |(_, a): (_, &ExternalAccess)| {
                a.span == *span && b.forbids_environment_write(cx, a).is_some()
            };
            if let Some(what) = global_state(cx, func, state)
                && !cx.external_accesses(func).any(reported)
            {
                self.note_state(cx, (i, func), (what, *span), None, |r| {
                    chain_to(&r.nodes, i)
                });
            }
        }
    }

    /// The state outside a call that the followed calls hand to a function whose body changes
    /// that parameter.
    pub(super) fn collect_handed_state(&mut self, cx: &CheckContext<'_>, b: &Boundary) {
        if b.forbidden.fact(Fact::GlobalState).is_none() {
            return;
        }
        // One bit per state: those past the last share it, and its name.
        let mut names: Vec<String> = Vec::new();
        let held = self.param_holds(cx, 0, false, &mut |func, state| {
            global_state(cx, func, state).map_or(0, |name| {
                let known = names.iter().position(|n| *n == name).unwrap_or(names.len());
                if known == names.len() && known < 64 {
                    names.push(name);
                }
                1 << known.min(63)
            })
        });
        for i in 0..self.nodes.len() {
            let (func, facts) = (self.nodes[i].0.clone(), self.nodes[i].1);
            for change in param_changes(cx, &func, facts) {
                let (whole, copied) = held.of(i, change.param);
                let handed = whole | if change.below { copied } else { 0 };
                for name in (0..names.len()).filter(|n| handed & 1 << n != 0) {
                    let bit = 1 << name;
                    let by = (i, Some((change.param, whole & bit == 0)));
                    for &span in &change.places {
                        let what = (names[name].clone(), span);
                        self.note_state(cx, (i, &func), what, None, |r| r.carrying(&held, by, bit));
                    }
                }
            }
        }
    }

    /// What the call at `site` hands to `bc`, another function of the scopes, which changes
    /// it: that function reports nothing its callers hand it, and the search does not enter it.
    /// It reports a change of its own parameters, not of the variables around it, or of what a
    /// comprehension, which names no parameter, iterates.
    pub(super) fn collect_state_of_scope(
        &mut self,
        cx: &CheckContext<'_>,
        b: &Boundary,
        (i, site, bc): (usize, &CallSite, &BoundCallee),
        into: Facts,
    ) {
        let callee = &bc.callee;
        let runs = (b.forbidden.changes_handed())
            .then_some(())
            .filter(|()| !self.place[i].below(cx, site, callee).changes_copies())
            .and_then(|()| b.counts(cx, site, callee, into));
        let summary = cx.index.summary(callee);
        let Some(facts) = runs.and_then(|d| summary?.facts(d.from)) else {
            return;
        };
        let func = self.nodes[i].0.clone();
        let named = (cx.decls.function_decl(callee)).map_or(0, |decl| decl.param_names.len());
        for h in cx.index.handed_to(&func, (site.span, bc)) {
            let Some(changed) = cx.index.changed_of(&func, &h, facts) else {
                continue;
            };
            if usize::from(h.0) >= named {
                let changes = ParamChange::made_at(site.span, changed);
                self.nested.extend(changes.map(|change| (i, change)));
            }
            if b.forbidden.fact(Fact::GlobalState).is_some()
                && let Some(name) = global_state(cx, &func, &h.1)
            {
                let callee = Some(callee.fqn());
                let way = |r: &Self| chain_to(&r.nodes, i);
                self.note_state(cx, (i, &func), (name, site.span), callee, way);
            }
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
            if !changes_state(cx, access) || b.forbids_environment_write(cx, access).is_some() {
                continue;
            }
            if b.allows_symbol(cx, &access.name) {
                b.mark_named(cx, &access.name, &access.name);
                continue;
            }
            let change = (format!("`{}`", access.name), access.span);
            let callee = Some(access.name.clone());
            self.note_state(cx, (i, func), change, callee, |r| chain_to(&r.nodes, i));
        }
    }

    /// Whether the object `access` of node `i` reads an attribute of is new, on every followed
    /// call, for a write rebinding one of its attributes and for a change in place of what one
    /// holds: such a write is part of constructing it. `None` where the access runs no getter.
    pub(super) fn reads_new(
        &self,
        cx: &CheckContext<'_>,
        b: &Boundary,
        (i, access): (usize, &BlindCall),
    ) -> ReadsNew {
        let object = cx.index.accessed(access);
        let new = [WriteKind::DirectAttr, WriteKind::ContainerMut].map(|kind| {
            b.allow_fresh
                && (object.clone().of_write(kind).is_new()
                    || matches!(self.handed(i, &object, kind), Some(Handed::NoWitness)))
        });
        (!access.never_read).then_some(new)
    }

    /// The access of `attr` at `span` in node `i`'s own body, which runs one of the functions
    /// `runs` ([`Blind::Access`]), unless each is `judged` or allowed.
    pub(super) fn collect_access(
        &mut self,
        cx: &CheckContext<'_>,
        b: &Boundary,
        (i, func): (usize, &FuncKey),
        (span, attr, runs): (Span, &str, &[FuncKey]),
        judged: impl Fn(&FuncKey) -> bool,
    ) {
        let open: Vec<_> = runs.iter().filter(|f| !judged(f)).collect();
        if !runs.is_empty() && open.iter().all(|f| b.allows_callee(f)) {
            open.iter().for_each(|f| b.mark_callee(f));
            return;
        }
        let path = cx.index.file_of(func).expect("summarized");
        let named = self.name_of(i, func).clone();
        let nodes = &self.nodes;
        note_listed(
            &mut self.unjudged,
            Unjudged::Calls,
            (func.fqn(), span),
            || {
                let mut chain = chain_to(nodes, i);
                chain.push(CallHop {
                    caller: named.clone(),
                    callee: attr.to_owned(),
                    span,
                    path: path.to_path_buf(),
                });
                (chain, span, ACCESS)
            },
            || Listed {
                path: path.to_path_buf(),
                span,
                function: named.fqn(),
                what: ListedWhat::Call {
                    callee: Some(attr.to_owned()),
                    reason: "attribute-access",
                    parameter: None,
                },
            },
        );
    }

    /// The calls of library functions the catalog says nothing of.
    fn collect_unknown(&mut self, cx: &CheckContext<'_>, b: &Boundary, i: usize, func: &FuncKey) {
        let path = cx.index.file_of(func).expect("summarized");
        let blind = cx.index.blind_spots_of(func);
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
