//! The files a change of other files affects, found by comparing what they read of those files.

use super::*;
use heki_effect::raises::MayRaise;

/// Per function of one file: its project call sites without positions, and the cached
/// properties it invalidates ([`Workspace::callee_files`]).
type CallerView = BTreeMap<FuncKey, CallerFacts>;

type CallerFacts = (Vec<CallSite>, BTreeSet<String>);

/// Per function of one file: what it calls and accesses outside the project code, without
/// positions ([`Workspace::affected_by`]).
type EcosystemView = BTreeMap<FuncKey, EcosystemFacts>;

/// What one function calls and accesses outside the project code, without positions.
#[derive(Debug, Default, PartialEq, Eq)]
struct EcosystemFacts {
    /// Its ecosystem (Layer 2) call sites, and the calls an effect boundary follows where no
    /// summary holds what they run ([`ProjectIndex::run_at`]).
    calls: Vec<CallSite>,
    /// Its accesses outside the project that a contract names.
    accesses: Vec<heki_effect::ExternalAccess>,
    /// What it changes and calls that a boundary reading it reports ([`ContractReach::outside`]).
    outside: Option<heki_effect::OutsideFacts>,
}

/// What the reports of other files read of one file.
pub(super) struct Views {
    callers: CallerView,
    chains: ChainFacts,
    ecosystem: EcosystemView,
    accessors: AccessorWrites,
    /// What the file's `__main__` blocks may raise, when `EFF121` is selected.
    main_blocks: Option<MayRaise>,
}

impl Views {
    /// The declaration keys of the accessors that write otherwise in `after`.
    pub(super) fn changed_accessors(&self, after: &Self) -> DeclKeys {
        self.accessors.changes(&after.accessors)
    }
}

/// A function of a changed file whose facts in a view of the file changed.
struct Differs<'v, T> {
    func: &'v FuncKey,
    before: Option<&'v T>,
    after: Option<&'v T>,
}

impl<'v> Differs<'v, CallerFacts> {
    /// The call sites the function had before and has after.
    fn sites(&self) -> impl Iterator<Item = &'v CallSite> + use<'v> {
        (self.before.into_iter().chain(self.after)).flat_map(|(sites, _)| sites)
    }
}

/// The functions whose facts in the view `of` each file differ before and after.
fn differing<'v, T: PartialEq>(
    views: &'v [(Views, Views)],
    of: impl Fn(&'v Views) -> &'v BTreeMap<FuncKey, T>,
) -> Vec<Differs<'v, T>> {
    let mut out = Vec::new();
    for (before, after) in views {
        let (before, after) = (of(before), of(after));
        let appeared = after.keys().filter(|func| !before.contains_key(*func));
        for func in before.keys().chain(appeared) {
            let (before, after) = (before.get(func), after.get(func));
            if before != after {
                out.push(Differs {
                    func,
                    before,
                    after,
                });
            }
        }
    }
    out
}

impl Workspace {
    /// The [`Views`] of the file at `path` in the current state.
    pub(super) fn views(&self, path: &Path) -> Views {
        Views {
            callers: self.caller_view(path),
            chains: chain_facts(&self.index, path),
            ecosystem: self.ecosystem_view(path),
            accessors: AccessorWrites::of(self.index.files.get(path)),
            main_blocks: (self.selection.is_enabled("EFF121"))
                .then(|| heki_rules::main_blocks_raise(&self.index, path))
                .flatten(),
        }
    }

    /// What the callees of `path`'s functions see of them: per function, its project call
    /// sites and constructions of project classes, and its references handing one on (without
    /// positions), and the cached properties it invalidates.
    fn caller_view(&self, path: &Path) -> CallerView {
        let mut out = CallerView::new();
        let Some(file) = self.index.files.get(path) else {
            return out;
        };
        for site in file
            .call_sites
            .iter()
            .filter(|s| !s.project_callees().is_empty() || s.constructs.is_some())
            .chain(&file.reference_sites)
        {
            out.entry(site.caller.clone())
                .or_default()
                .0
                .push(site.unplaced());
        }
        for (key, (_, invalidated)) in &mut out {
            *invalidated = self
                .index
                .summary(key)
                .map(|s| s.invalidates_cached.iter().cloned().collect())
                .unwrap_or_default();
        }
        out
    }

    /// What the functions of `path` call and access outside the project code
    /// (`EcosystemView`).
    fn ecosystem_view(&self, path: &Path) -> EcosystemView {
        let mut out = EcosystemView::new();
        let file = self.index.files.get(path);
        let unplaced = heki_ast::Span { start: 0, end: 0 };
        // What the call only makes, and something runs later, is in no summary either.
        let runs_later = |site: &CallSite, bc: &heki_effect::BoundCallee| {
            (self.index.summary(&bc.callee)).is_some_and(|callee| {
                self.index.delivery(site, callee).is_none()
                    && self.index.run_at(site, callee).is_some()
            })
        };
        let apart = |s: &&CallSite| match &s.target {
            heki_effect::CallTarget::Layer2 { .. } => true,
            heki_effect::CallTarget::Project(callees) => callees.iter().any(|bc| runs_later(s, bc)),
        };
        let sites =
            (file.into_iter()).flat_map(|f| f.call_sites.iter().filter(apart).chain(f.callbacks()));
        for site in sites {
            out.entry(site.caller.clone())
                .or_default()
                .calls
                .push(site.unplaced());
        }
        for (func, accesses) in file.into_iter().flat_map(|f| &f.external_accesses) {
            let accesses = accesses.iter().map(|a| heki_effect::ExternalAccess {
                span: unplaced,
                ..a.clone()
            });
            out.entry(func.clone())
                .or_default()
                .accesses
                .extend(accesses);
        }
        if self.reach.outside {
            for (func, facts) in file.into_iter().flat_map(FileSummary::outside_facts) {
                out.entry(func.clone()).or_default().outside = Some(facts);
            }
        }
        out
    }

    /// Files of the functions whose callers changed what they see of them: calls gained, lost,
    /// or bound differently (a function's `MUT201` / `MUT203` reports depend on the contexts
    /// it runs in), or the cached properties a caller invalidates (`MUT101`).
    fn callee_files(&self, callers: &[Differs<'_, CallerFacts>]) -> FxHashSet<PathBuf> {
        (callers.iter().flat_map(Differs::sites))
            .flat_map(CallSite::project_callees)
            .filter_map(|bc| self.index.file_of(&bc.callee).map(Path::to_path_buf))
            .collect()
    }

    /// Files defining classes whose `MUT101` / `MUT107` / `MUT112` / `MUT113` reports read the
    /// summaries of the `changed` methods (class families span modules), or the calls of
    /// `callees` (`MUT113` follows a generator's object through its callers): those of the
    /// functions whose call sites changed, before and after the change.
    fn family_files(&self, changed: &[FuncKey], callees: &[&FuncKey]) -> Vec<PathBuf> {
        let classes = family_readers(
            &self.index,
            self.decls.completed(),
            changed,
            callees,
            self.selection.is_enabled("MUT112"),
        );
        if classes.is_empty() {
            return Vec::new();
        }
        self.index
            .files
            .values()
            .filter(|f| {
                f.decls
                    .classes
                    .keys()
                    .any(|q| classes.contains(&format!("{}.{q}", f.module_name)))
            })
            .map(|f| f.path.clone())
            .collect()
    }

    /// Files of the generators handed to the `changed` functions (`SiteRole::Through`): whether
    /// such a call runs a generator depends on the function iterating the parameter it is
    /// handed, and so do the generator's `MUT201` / `MUT203` reports (it hands them only to
    /// callers that run it).
    fn handed_over_files(&self, changed: &[FuncKey]) -> Vec<PathBuf> {
        let index = &self.index;
        let callers = |p: &FuncKey| index.reverse_call_graph.get(p).into_iter().flatten();
        // The files defining a caller of a changed function, each read once: a function called
        // from thousands of functions of one module would otherwise have that module's sites
        // read once per caller. The sites of a caller are those of the file defining it.
        let files: FxHashSet<&Path> = (changed.iter())
            .flat_map(callers)
            .filter_map(|caller| index.file_of(caller))
            .collect();
        let changed: FxHashSet<&FuncKey> = changed.iter().collect();
        let mut out = FxHashSet::default();
        for path in files {
            let sites = (index.files.get(path).into_iter())
                .flat_map(|file| &file.call_sites)
                .filter(|s| index.file_of(&s.caller) == Some(path));
            for site in sites {
                let SiteRole::Through { via, .. } = &site.role else {
                    continue;
                };
                // A site handing its value through a changed function its caller calls.
                let handed = via.iter().any(|(k, _)| {
                    let calls = |callers: &FxHashSet<FuncKey>| callers.contains(&site.caller);
                    changed.contains(k) && index.reverse_call_graph.get(k).is_some_and(calls)
                });
                if handed {
                    out.extend(
                        (site.project_callees().iter())
                            .filter_map(|bc| index.file_of(&bc.callee).map(Path::to_path_buf)),
                    );
                }
            }
        }
        out.into_iter().collect()
    }

    /// The files an update of the index affects besides the updated ones: the files of changed
    /// summaries and of their callers, readers of changed declarations, callees whose callers changed, generators
    /// handed to changed functions, class families whose members changed, the files with
    /// `MUT108` / `MUT110` reports above functions whose chain facts changed, and with an effect
    /// boundary the files above functions whose ecosystem calls changed. `views` are the
    /// [`Views`] of each updated file before and after.
    pub(super) fn affected_by(
        &self,
        update: &heki_effect::IncrementalUpdate,
        change: &DeclKeys,
        views: &[(Views, Views)],
    ) -> FxHashSet<PathBuf> {
        let callers = differing(views, |view| &view.callers);
        // The functions whose facts changed include the other members of a call cycle through
        // the file: their own reports (`MUT103` against the snapshot, ...) read them.
        let mut affected: FxHashSet<PathBuf> = (update.affected_callers.iter())
            .chain(&update.changed)
            .filter_map(|k: &FuncKey| self.index.file_of(k).map(Path::to_path_buf))
            .collect();
        affected.extend(self.check_reads.reading(change).cloned());
        affected.extend(self.callee_files(&callers));
        affected.extend(self.handed_over_files(&update.changed));
        // `EFF121` reports at the origins of an entry point's exceptions, in the files below
        // it: a function's changed fact changes the reports at the origins it lets through. One
        // it stops letting through is re-checked by its report, whose related locations hold
        // the calls on the way. Which code of a module body is an entry is no fact of it, so what
        // the `__main__` blocks raise is compared too.
        if self.selection.is_enabled("EFF121") {
            let blocks = (views.iter())
                .map(|(before, after)| [&before.main_blocks, &after.main_blocks])
                .filter(|[before, after]| before != after);
            let origins = (update.affected_callers.iter().chain(&update.changed))
                .filter_map(|k| self.index.summary(k)?.raises.as_deref())
                .chain(blocks.flatten().flatten())
                .flat_map(|may| may.classes.values())
                .flat_map(|ways| &ways.ways)
                .map(|way| way.origin.path.clone());
            affected.extend(origins);
        }
        let changed: Vec<&FuncKey> = callers.iter().map(|caller| caller.func).collect();
        let callees: Vec<&FuncKey> = (callers.iter().flat_map(Differs::sites))
            .flat_map(CallSite::project_callees)
            .map(|bc| &bc.callee)
            .collect();
        affected.extend(self.family_files(&update.changed, &callees));
        if self.reach.owners {
            affected.extend(self.below_files(&callees));
        }
        if self.reach.calls {
            affected.extend(self.above_files(&changed));
        } else if self.reach.ecosystem_calls && self.selection.is_enabled("EFF201") {
            // A boundary that skips unknown calls still judges what a helper does to an
            // object of the class a call hands it: the methods it calls on its parameter, the
            // attributes it reads or writes there, the helpers it hands the object on to, and
            // the items it stores there under a key a parameter holds, which count only beside
            // an object that may be of the class the store is typed with (a member of a union
            // annotation). Compare only calls to those helpers, so a change to an unrelated call
            // in the same function leaves its callers alone.
            let decls = self.decls.completed();
            let index = &self.index;
            let uses_class = |callee: &FuncKey| {
                decls
                    .function_decl(callee)
                    .is_some_and(|d| d.calls_members.is_some() || d.passes_params != 0)
                    || index.summary(callee).is_some_and(|s| {
                        (s.unresolved_access_sites.iter()).any(|a| a.obj_params != 0)
                            || (s.unresolved_write_sites.iter()).any(|w| w.obj_params != 0)
                            || s.typed_field_write_sites.has_param_keyed_object_write()
                    })
            };
            let hands_receiver = |site: &&CallSite| {
                (site.project_callees().iter())
                    .any(|bc| !bc.params.is_empty() && uses_class(&bc.callee))
            };
            let changed_receiver = |caller: &&Differs<'_, CallerFacts>| {
                let [before, after] = [caller.before, caller.after].map(|facts| {
                    (facts.into_iter())
                        .flat_map(|(sites, _)| sites)
                        .filter(hands_receiver)
                });
                before.ne(after)
            };
            let handing: Vec<_> = (callers.iter().filter(changed_receiver))
                .map(|caller| caller.func)
                .collect();
            affected.extend(self.above_files(&handing));
        }
        if self.reach.import_walks && update.imports_changed {
            affected.extend(self.walking_importers());
        }
        // An effect boundary reads these facts below a scope function, a contract on calls the
        // calls they hold below a private helper too: the reports above a function calling
        // differently change while no summary does.
        if self.reach.ecosystem_calls || self.reach.calls {
            let calling_differently = differing(views, |view| &view.ecosystem);
            let calling_differently: Vec<&FuncKey> = calling_differently
                .iter()
                .map(|caller| caller.func)
                .collect();
            // So do those above an access of an attribute that runs a function changed.
            let run = (update.changed.iter().chain(changed.iter().copied()))
                .chain(calling_differently.iter().copied());
            let accessing = self.index.accessing(&run.collect());
            let files = accessing.iter().filter_map(|k| self.index.file_of(k));
            affected.extend(files.map(Path::to_path_buf));
            affected.extend(self.above_files(&[calling_differently, accessing].concat()));
        }
        // A `MUT108` / `MUT110` call chain ends at the first function whose own body makes the
        // change and walks the calls of the functions before it: when a function moves the
        // change to or from a function it calls, or changes those calls, the chains of the
        // reports above it change while no summary does (and no report appears or disappears).
        let walked = differing(views, |view| &view.chains);
        let walked: Vec<&FuncKey> = walked.iter().map(|step| step.func).collect();
        if !walked.is_empty() && !self.chain_reports.is_empty() {
            let above = self.above_files(&walked);
            affected.extend(above.into_iter().filter(|f| self.chain_reports.contains(f)));
        }
        affected
    }

    /// The files of the modules an `import-boundaries` contract walking imports judges.
    fn walking_importers(&self) -> Vec<PathBuf> {
        let modules = (self.files.iter()).map(|(path, meta)| (meta.module_name.as_str(), path));
        heki_rules::walking_importers(&self.env.cfg, modules)
            .expect("invalid contract options fail `Workspace::load`")
            .into_iter()
            .cloned()
            .collect()
    }

    /// Files of the `callees` that functions calling them differently had before or have after,
    /// and of every function below those: the allowed-context walk of the owner contracts and the
    /// announcement walk of `invalidation` contracts read the calls of every caller above a
    /// function.
    fn below_files(&self, callees: &[&FuncKey]) -> FxHashSet<PathBuf> {
        let mut out = FxHashSet::default();
        if callees.is_empty() {
            return out;
        }
        let mut below: FxHashMap<&FuncKey, Vec<&FuncKey>> = FxHashMap::default();
        for site in self.index.files.values().flat_map(|f| &f.call_sites) {
            below
                .entry(&site.caller)
                .or_default()
                .extend(site.project_callees().iter().map(|bc| &bc.callee));
        }
        let mut queue: Vec<&FuncKey> = callees.to_vec();
        let mut seen: FxHashSet<&FuncKey> = queue.iter().copied().collect();
        while let Some(func) = queue.pop() {
            out.extend(self.index.file_of(func).map(Path::to_path_buf));
            for next in below.get(func).into_iter().flatten() {
                if seen.insert(next) {
                    queue.push(next);
                }
            }
        }
        out
    }

    /// Files of every function above the `changed` callers on the reverse call graph: their
    /// calls of `call-owners` targets are reported there when they are private helpers, and
    /// effect boundaries reach their calls and methods on their arguments from any scope above.
    pub(super) fn above_files(&self, changed: &[&FuncKey]) -> FxHashSet<PathBuf> {
        let mut queue: Vec<&FuncKey> = changed.to_vec();
        let mut seen: FxHashSet<&FuncKey> = queue.iter().copied().collect();
        let mut out = FxHashSet::default();
        while let Some(func) = queue.pop() {
            for caller in self
                .index
                .reverse_call_graph
                .get(func)
                .into_iter()
                .flatten()
            {
                if seen.insert(caller) {
                    out.extend(self.index.file_of(caller).map(Path::to_path_buf));
                    queue.push(caller);
                }
            }
        }
        out
    }
}
