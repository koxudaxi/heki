//! `MUT204` call ownership (`[[tool.heki.call-owners]]`), and the call-target matcher it shares
//! with the `calls` effect boundary of `EFF201`.
//!
//! Call sites are local facts of the index (`FileSummary::call_sites`, and the references that
//! count as calls, `FileSummary::reference_sites`); a call in a private helper is reported at
//! its callers by the walk `MUT203` uses (`delegated_reports`), so no summary carries call
//! facts.

use super::{
    ANY_RECEIVER, AccessGroups, Allowance, AllowanceKeys, CallTargetText, ContractClasses,
    DelegatedReport, Delegations, FunctionMatcher, InsideAllowed, MemberPattern, MergedReports,
    Named, Overrides, References, Sites, UnresolvedMode, allows_own_receiver, attribution,
    binds_receiver, counts_references, decorated_for, delegated_reports, escaping_for,
    implemented_within, matched_name, named_protocols, owner_unresolved, placed_functions,
    project_classes, targets_call_each_other,
};
use crate::allowance_uses::AllowanceUses;
use crate::allowance_uses::par;
use crate::patterns::{ModuleIndex, PartIndex};
use crate::{
    CheckContext, DottedPattern, RuleConfigError, SitesByCaller, def_spellings, has_glob_syntax,
    last_name, module_of, split_last_dot,
};
use heki_ast::Span;
use heki_diagnostics::Diagnostic;
use heki_effect::Asker;
use heki_effect::{
    AccessKind, ArgValue, CallHop, CallSite, ContractClass, ExternalAccess, FuncKey, ProjectDecls,
    SiteRole, UnboundCall,
};
use heki_env::flags;
use heki_env::glob::AnyGlob;
use rustc_hash::{FxHashMap, FxHashSet};
use std::borrow::Cow;
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

/// One call target: a project function, a method (with its overrides in subclasses), or a class
/// (constructing it).
#[derive(PartialEq)]
pub(crate) struct CallTargetPattern {
    /// The configured text (diagnostic target and baseline key).
    pub text: String,
    /// `classes` and the method's class family: an initializer of one of them calling the
    /// target on its own `self` initializes itself. A text naming no class (`reset`) has none:
    /// its classes are those whose methods it names ([`CallTargets::calls_on`], [`Families`]).
    family: FxHashSet<String>,
    /// The last name of the text (`replace_reference` of `DataType.replace_reference`): what a
    /// call on an object of unknown class names (`MUT207`).
    pub name: MemberPattern,
    /// The argument list of the text (`(is_dict=True)`, empty without one), as configured.
    list: String,
    /// The constants the list names: a call matches only when it passes each.
    arguments: Arguments,
    /// The text is an argument list after the bare glob `*` ([`names_every_callee`]): it names
    /// every call passing the constants, whatever it calls.
    any_callee: bool,
    /// The attribute the text names on any receiver (`split` of `<any>.split("#")`,
    /// [`any_receiver_member`]): it names the calls written as calls of it, at their sites.
    any_receiver: Option<String>,
}

/// The call targets of one contract (`call-owners.targets`, `effect-boundaries.call-targets`),
/// indexed so that the targets a call matches are looked up, not tried one by one: the cost of
/// a contract grows with its call sites, whatever its number of targets.
#[derive(PartialEq)]
pub(crate) struct CallTargets {
    pub patterns: Vec<CallTargetPattern>,
    /// The functions and methods each target names, by target.
    pub(crate) functions: Arc<FunctionMatchers>,
    /// Each project class a target's whole text names, or a subclass of one: the targets
    /// constructing it calls.
    constructors: FxHashMap<String, Vec<usize>>,
    /// Each project class deriving from a class outside the project that a target names, when
    /// the targets cover subclasses: the targets a class statement naming it among its bases
    /// subclasses ([`Self::subclassed`]).
    outside_subclasses: FxHashMap<String, Vec<usize>>,
}

impl CallTargets {
    /// The targets `site` calls, as the groups to report (indices into `patterns`): each target
    /// that every candidate matches, on its own (constructing a class matches by its class
    /// only: its `__init__` runs as part of it); or, when no single target covers every
    /// candidate but each candidate is a target (`A.reset` and `B.reset` both named,
    /// `obj: Base` whose `reset` is one of the two), one group of the targets the candidates
    /// match. Only the call itself calls (`SiteRole::Call`): the other sites of the object a
    /// call returns (where it is iterated, returned, or handed on) call nothing more.
    pub(crate) fn called(&self, decls: &ProjectDecls, site: &CallSite) -> Vec<Vec<usize>> {
        if site.role != SiteRole::Call {
            return Vec::new();
        }
        let mut out = if let Some(class) = &site.constructs {
            let hits = self.constructors.get(class).map_or(&[][..], Vec::as_slice);
            let passing = hits.iter().filter(|&&i| self.passed(i, site));
            let mut out: Vec<Vec<usize>> = passing.map(|&i| vec![i]).collect();
            add_alone(&mut out, self.subclassed(decls, site));
            out
        } else {
            let mut per_callee = self.functions.judging(decls, site);
            for matching in &mut per_callee {
                matching.retain(|&i| self.passed(i, site));
            }
            groups(&per_callee)
        };
        add_alone(&mut out, self.module_members(site));
        out
    }

    /// The targets naming a class outside the project that the base `site` of a class statement
    /// subclasses ([`CallSite::is_base`]), ascending: the class it names, or a project class
    /// deriving from one ([`Self::outside_subclasses`]). A construction of such a project class
    /// calls none of them.
    fn subclassed(&self, decls: &ProjectDecls, site: &CallSite) -> Vec<usize> {
        let Some(class) = site.constructs.as_deref().filter(|_| site.is_base) else {
            return Vec::new();
        };
        let mut found = if decls.is_project_class(class) {
            (self.outside_subclasses.get(class)).map_or_else(Vec::new, Vec::clone)
        } else {
            self.functions.naming_external(class)
        };
        found.retain(|&i| self.passed(i, site));
        found
    }

    /// Whether `site` passes a value each entry of the argument list of target `i` matches (a
    /// target without one: always).
    fn passed(&self, i: usize, site: &CallSite) -> bool {
        self.passes(i, |name| site.argument(name))
    }

    /// Whether a call passing `argument` for each parameter passes a value each entry of the
    /// argument list of target `i` matches; a parameter it passes nothing for matches none.
    fn passes<'v>(&self, i: usize, argument: impl Fn(&str) -> Option<&'v ArgValue>) -> bool {
        (self.patterns[i].arguments.iter())
            .all(|(name, value)| argument(name).is_some_and(|passed| value.matches(passed)))
    }

    /// The targets `access`, a call of a function or class outside the project, calls: those
    /// naming it ([`FunctionMatchers::naming_external`]) whose constants it passes, ascending.
    pub(crate) fn calling_external(&self, access: &ExternalAccess) -> Vec<usize> {
        let mut found = self.functions.naming_external(&access.name);
        found.retain(|&i| self.passes(i, |n| access.argument(n)));
        found
    }

    /// The targets naming every callee that `call`, which heki binds to no project code,
    /// passes the constants of, and those naming the attribute it calls on any receiver whose
    /// constants it passes, ascending.
    pub(crate) fn called_unbound(&self, call: &UnboundCall) -> Vec<usize> {
        let named = |p: &CallTargetPattern| match &p.any_receiver {
            Some(member) => call.member.as_ref() == Some(member),
            None => p.any_callee && !call.binds_project,
        };
        (0..self.patterns.len())
            .filter(|&i| named(&self.patterns[i]) && self.passes(i, |n| call.arguments.get(n)))
            .collect()
    }

    /// The targets with a module part that the name `site` loads its target by names
    /// ([`CallSite::module_member`]) and whose constants it passes, ascending: such a target
    /// judges the access, whatever the name resolves to.
    fn module_members(&self, site: &CallSite) -> Vec<usize> {
        let Some(member) = site.module_member.as_deref() else {
            return Vec::new();
        };
        let mut found = self.functions.naming_module_member(member);
        found.retain(|&i| self.passed(i, site));
        found
    }

    /// What `site` calls of target `i`: the method the protocol typing the receiver declares
    /// ([`CallSite::declared`]), the name it loads from a module object that the target names
    /// ([`CallSite::module_member`]), the class it constructs, or every candidate the target
    /// names.
    pub(crate) fn called_at(&self, i: usize, site: &CallSite) -> Vec<String> {
        if let Some(declared) = site.declared() {
            return vec![declared.fqn()];
        }
        if let Some(member) = site.module_member.as_deref()
            && self.functions.matchers[i].names_def(&member.fqn(), &member.qualname)
        {
            return vec![member.fqn()];
        }
        match &site.constructs {
            Some(class) => vec![class.clone()],
            None => site
                .project_callees()
                .iter()
                .filter(|bc| self.functions.matchers[i].matches(&bc.callee))
                .map(|bc| bc.callee.fqn())
                .collect(),
        }
    }

    /// Whether calling `name` on an instance of the project class `class` may call target
    /// `i`: `class` is of the target's family, or the method `name` its MRO finds first is the
    /// target (`Model.reset` for the target `reset`).
    pub(crate) fn calls_on(
        &self,
        cx: &CheckContext<'_>,
        i: usize,
        class: &str,
        name: &str,
    ) -> bool {
        self.patterns[i].family.contains(class)
            || cx
                .decls
                .mro_method(class, name)
                .is_some_and(|k| self.functions.matchers[i].matches(&k))
    }

    /// Add to `out` the project classes defining the methods `site` calls that target `i`
    /// names.
    fn defining_classes(
        &self,
        cx: &CheckContext<'_>,
        i: usize,
        site: &CallSite,
        out: &mut Vec<String>,
    ) {
        for bc in site.project_callees() {
            if let Some((owner, _)) = bc.callee.qualname.rsplit_once('.')
                && self.functions.matchers[i].matches(&bc.callee)
            {
                let class = format!("{}.{owner}", bc.callee.module);
                if cx.decls.is_project_class(&class) {
                    out.push(class);
                }
            }
        }
    }
}

/// The class families of the groups of targets that sites call ([`CallTargets::called`]): the
/// targets' families with the classes defining the methods a site calls that they name, and
/// their subclasses (an initializer of one of them calling the method on its own `self`
/// initializes itself). Kept per group and defining classes, which many sites share, each with
/// its number among the contract's families and the answers its calls share ([`InsideAllowed`]).
#[derive(Default)]
struct Families<'k>(FxHashMap<FamilyKey, (usize, Rc<FxHashSet<String>>, InsideAllowed<'k>)>);

/// A group of targets (indices into the contract's targets) and the classes defining the
/// methods a site calls that they name, sorted.
type FamilyKey = (Vec<usize>, Vec<String>);

impl<'k> Families<'k> {
    fn at(
        &mut self,
        cx: &CheckContext<'_>,
        targets: &CallTargets,
        group: &[usize],
        site: &CallSite,
    ) -> (usize, Rc<FxHashSet<String>>, &mut InsideAllowed<'k>) {
        let mut defining = Vec::new();
        for &i in group {
            targets.defining_classes(cx, i, site, &mut defining);
        }
        defining.sort_unstable();
        defining.dedup();
        let id = self.0.len();
        let (id, family, inside) =
            self.0
                .entry((group.to_vec(), defining))
                .or_insert_with_key(|key| {
                    let mut family: FxHashSet<String> = group
                        .iter()
                        .flat_map(|&i| targets.patterns[i].family.iter().cloned())
                        .collect();
                    for class in &key.1 {
                        family.extend(cx.decls.subclasses_of(class, Asker::Tests));
                        family.insert(class.clone());
                    }
                    (id, Rc::new(family), InsideAllowed::default())
                });
        (*id, Rc::clone(family), inside)
    }
}

/// The functions a call contract judges `site` by: the method the protocol typing the
/// receiver declares ([`CallSite::declared`]), else the project functions it may call.
fn judged_callees(site: &CallSite) -> Box<dyn Iterator<Item = &FuncKey> + '_> {
    match site.declared() {
        Some(declared) => Box::new(std::iter::once(declared)),
        None => Box::new(site.project_callees().iter().map(|bc| &bc.callee)),
    }
}

/// Add to `groups` each of `targets` that none of them holds, as a group of its own.
fn add_alone(groups: &mut Vec<Vec<usize>>, targets: Vec<usize>) {
    for t in targets {
        if !groups.iter().any(|g| g.contains(&t)) {
            groups.push(vec![t]);
        }
    }
}

/// The groups of [`CallTargets::called`] from the targets each candidate of a call matches
/// (each list ascending).
fn groups(per_callee: &[Vec<usize>]) -> Vec<Vec<usize>> {
    let mut each = per_callee.iter();
    let mut every: BTreeSet<usize> = each.next().into_iter().flatten().copied().collect();
    let mut union = every.clone();
    for matching in each {
        every.retain(|i| matching.binary_search(i).is_ok());
        union.extend(matching);
    }
    if !every.is_empty() {
        return every.into_iter().map(|i| vec![i]).collect();
    }
    if !per_callee.is_empty() && per_callee.iter().all(|m| !m.is_empty()) {
        return vec![union.into_iter().collect()];
    }
    Vec::new()
}

/// The call targets of every `call-owners` contract, indexed together: the targets a call
/// matches are looked up once per call, whatever the number of contracts.
struct ContractCalls<'t> {
    functions: FunctionMatchers,
    /// `(contract, target)` of each matcher of `functions`.
    owners: Vec<(usize, usize)>,
    /// The `(contract, target)` pairs constructing each class calls.
    constructors: FxHashMap<String, Vec<(usize, usize)>>,
    /// The targets of each contract (the constants their argument lists name).
    contracts: Vec<&'t CallTargets>,
}

impl<'t> ContractCalls<'t> {
    fn new(contracts: impl Iterator<Item = &'t CallTargets>) -> Result<Self, RuleConfigError> {
        let contracts: Vec<&CallTargets> = contracts.collect();
        let mut matchers = Vec::new();
        let mut owners = Vec::new();
        let mut constructors: FxHashMap<String, Vec<(usize, usize)>> = FxHashMap::default();
        for (c, targets) in contracts.iter().enumerate() {
            for (t, m) in targets.functions.matchers.iter().enumerate() {
                matchers.push(m.clone());
                owners.push((c, t));
            }
            for (class, hits) in &targets.constructors {
                let pairs = constructors.entry(class.clone()).or_default();
                pairs.extend(hits.iter().map(|&t| (c, t)));
            }
        }
        Ok(Self {
            functions: FunctionMatchers::new(matchers, "call-owners.targets")?,
            owners,
            constructors,
            contracts,
        })
    }

    /// The `(contract, target)` pairs `access`, a call outside the project, calls
    /// ([`CallTargets::calling_external`]), ascending.
    fn naming_external(&self, access: &ExternalAccess) -> Vec<(usize, usize)> {
        let found = self.functions.naming_external(&access.name).into_iter();
        let found = found.map(|m| self.owners[m]);
        found
            .filter(|&(c, t)| self.contracts[c].passes(t, |n| access.argument(n)))
            .collect()
    }

    /// [`CallTargets::called`] of every contract `site` calls a target of, by contract.
    fn called(&self, decls: &ProjectDecls, site: &CallSite) -> Vec<(usize, Vec<Vec<usize>>)> {
        if site.role != SiteRole::Call {
            return Vec::new();
        }
        let mut by_contract: BTreeMap<usize, Vec<Vec<usize>>> = BTreeMap::new();
        let passed = |&(c, t): &(usize, usize)| self.contracts[c].passed(t, site);
        let members = || {
            (self.contracts.iter().enumerate())
                .map(|(c, targets)| (c, targets.module_members(site)))
                .filter(|(_, found)| !found.is_empty())
        };
        if let Some(class) = &site.constructs {
            for &(c, t) in self
                .constructors
                .get(class)
                .into_iter()
                .flatten()
                .filter(|p| passed(p))
            {
                by_contract.entry(c).or_default().push(vec![t]);
            }
            if site.is_base {
                for (c, targets) in self.contracts.iter().enumerate() {
                    let found = targets.subclassed(decls, site);
                    if !found.is_empty() {
                        add_alone(by_contract.entry(c).or_default(), found);
                    }
                }
            }
            for (c, found) in members() {
                add_alone(by_contract.entry(c).or_default(), found);
            }
            return by_contract.into_iter().collect();
        }
        let judged = self.functions.judging(decls, site);
        for (k, matching) in judged.iter().enumerate() {
            for &m in matching {
                let (c, t) = self.owners[m];
                if !passed(&(c, t)) {
                    continue;
                }
                let per_callee = by_contract
                    .entry(c)
                    .or_insert_with(|| vec![Vec::new(); judged.len()]);
                per_callee[k].push(t);
            }
        }
        let mut out: BTreeMap<usize, Vec<Vec<usize>>> = by_contract
            .into_iter()
            .map(|(c, per_callee)| (c, groups(&per_callee)))
            .collect();
        for (c, found) in members() {
            add_alone(out.entry(c).or_default(), found);
        }
        out.retain(|_, g| !g.is_empty());
        out.into_iter().collect()
    }
}

/// Function patterns indexed by the names they may match ([`FunctionMatcher`]): the matchers
/// a function satisfies are found from the dotted suffixes of its names, from its module, and
/// from its class.
#[derive(Debug)]
pub(crate) struct FunctionMatchers {
    matchers: Vec<FunctionMatcher>,
    /// The whole texts without a module part, by their names.
    names: PartIndex,
    /// The texts with a module part, by their modules and qualnames.
    modules: ModuleIndex,
    /// The classes of each `Class.method` matcher's class family, and the matchers of each.
    methods: FxHashMap<String, Vec<usize>>,
    /// The `<external>.<name>` matchers, which no name of the symbols they match holds.
    outside: Vec<usize>,
}

/// The indexes are built from the matchers alone.
impl PartialEq for FunctionMatchers {
    fn eq(&self, other: &Self) -> bool {
        self.matchers == other.matchers
    }
}

impl FunctionMatchers {
    pub(crate) fn new(
        matchers: Vec<FunctionMatcher>,
        context: &'static str,
    ) -> Result<Self, RuleConfigError> {
        let outside: Vec<usize> = (0..matchers.len())
            .filter(|&i| matchers[i].names_outside_only())
            .collect();
        let wholes = || {
            (matchers.iter().map(FunctionMatcher::whole).enumerate())
                .filter(|(i, _)| outside.binary_search(i).is_err())
        };
        let names = wholes()
            .filter(|(_, w)| w.module().is_none())
            .map(|(i, w)| (i, w.name()));
        let modules = wholes().filter_map(|(i, w)| Some((i, w.module()?, w.name())));
        let mut methods: FxHashMap<String, Vec<usize>> = FxHashMap::default();
        for (i, m) in matchers.iter().enumerate() {
            for class in m.method_family().into_iter().flatten() {
                methods.entry(class.clone()).or_default().push(i);
            }
        }
        Ok(Self {
            names: PartIndex::new(names, context)?,
            modules: ModuleIndex::new(modules, context)?,
            matchers,
            methods,
            outside,
        })
    }

    /// The matchers without a module part whose whole text may name `name` or one of its
    /// dotted suffixes.
    fn naming(&self, name: &str, out: &mut Vec<usize>) {
        let suffixes =
            std::iter::once(name).chain(name.match_indices('.').map(|(i, _)| &name[i + 1..]));
        for suffix in suffixes {
            self.names.find(suffix, out);
        }
    }

    /// The matchers `key` satisfies ([`FunctionMatcher::matches`]), ascending.
    pub(crate) fn matching(&self, key: &FuncKey) -> Vec<usize> {
        let mut found = Vec::new();
        let fqn = key.fqn();
        for (fqn, qualname) in def_spellings(&fqn, &key.qualname) {
            self.naming(&fqn, &mut found);
            self.naming(&qualname, &mut found);
            self.modules.find(&key.module, &qualname, &mut found);
        }
        if let Some((owner, _)) = key.qualname.rsplit_once('.') {
            let class = format!("{}.{owner}", key.module);
            found.extend(self.methods.get(&class).into_iter().flatten());
        }
        found.sort_unstable();
        found.dedup();
        found.retain(|&i| self.matchers[i].matches(key));
        found
    }

    /// The matchers naming each function a call contract judges `site` by ([`judged_callees`]),
    /// ascending: those it satisfies, and for the method the protocol typing the receiver
    /// declares, also those of the classes implementing the protocol ([`Self::through_protocol`]).
    fn judging(&self, decls: &ProjectDecls, site: &CallSite) -> Vec<Vec<usize>> {
        let Some(declared) = site.declared() else {
            let callees = site.project_callees().iter();
            return callees.map(|bc| self.matching(&bc.callee)).collect();
        };
        let mut found = self.matching(declared);
        found.extend(self.through_protocol(decls, site));
        found.sort_unstable();
        found.dedup();
        vec![found]
    }

    /// The `Class.method` matchers a call through a value typed with a project protocol that
    /// declares the method calls: the class family holds every class implementing the protocol
    /// ([`implemented_within`]), and the matcher names every function the call runs, as a call
    /// through a base class is one of a target only when each method it may run is.
    fn through_protocol(&self, decls: &ProjectDecls, site: &CallSite) -> Vec<usize> {
        let callees = site.project_callees();
        let protocol = site.receiver_protocol();
        // A matcher naming every function the call runs names the first.
        let mut found = (callees.first())
            .map(|bc| self.matching(&bc.callee))
            .unwrap_or_default();
        found.retain(|&i| {
            let matcher = &self.matchers[i];
            (matcher.method_family().zip(protocol))
                .is_some_and(|(family, protocol)| implemented_within(decls, protocol, family))
                && callees.iter().all(|bc| matcher.matches(&bc.callee))
        });
        found
    }

    /// The matchers naming `key`, a name a project module binds ([`CallSite::module_member`]),
    /// as Python reads a dotted name: by the module and the name (`pkg.run`, a glob of it),
    /// never by a suffix (`run` names the definition the name is bound to, not the binding).
    /// Ascending.
    pub(crate) fn naming_module_member(&self, key: &FuncKey) -> Vec<usize> {
        let fqn = key.fqn();
        let mut found = Vec::new();
        self.modules.find(&key.module, &key.qualname, &mut found);
        self.names.find(&fqn, &mut found);
        found.sort_unstable();
        found.dedup();
        found.retain(|&i| self.matchers[i].names_member(&fqn, &key.qualname));
        found
    }

    /// The matchers naming `symbol`, a function, class, or module attribute outside the
    /// project ([`FunctionMatcher::names_external`]), ascending: looked up by the whole name,
    /// never by its suffixes.
    pub(crate) fn naming_external(&self, symbol: &str) -> Vec<usize> {
        // A text with a module part names project definitions only.
        let mut found = self.outside.clone();
        self.names.find(symbol, &mut found);
        found.sort_unstable();
        found.dedup();
        found.retain(|&i| self.matchers[i].names_external(symbol));
        found
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.matchers.is_empty()
    }

    /// [`FunctionMatcher::guards`] of matcher `i`.
    pub(crate) fn guards(&self, i: usize) -> bool {
        self.matchers[i].guards()
    }

    /// The last names of the whole texts that may name a project definition, when each ends in
    /// a literal name ([`crate::NamePart::literal_last`]): a definition one of them names ends in
    /// one of these names, spelled either way.
    fn literal_lasts(&self) -> Option<Vec<&str>> {
        let project = self.matchers.iter().filter(|m| !m.names_outside_only());
        project.map(|m| m.whole().name().literal_last()).collect()
    }

    /// The matchers whose whole text names the project class `class`.
    fn naming_class(&self, class: &ContractClass) -> Vec<usize> {
        let qualname = class.qualname.as_deref().unwrap_or(&class.fqn);
        let mut found = Vec::new();
        for (fqn, qualname) in def_spellings(&class.fqn, qualname) {
            self.naming(&fqn, &mut found);
            if let Some(module) = module_of(&fqn, &qualname) {
                self.modules.find(module, &qualname, &mut found);
            }
        }
        found.sort_unstable();
        found.dedup();
        found.retain(|&i| self.matchers[i].names_def(&class.fqn, qualname));
        found
    }
}

/// The configured texts of a group of [`CallTargets::called`]: the diagnostic target
/// (`A.reset|B.reset`) and the message's name of what is called (``A.reset` or `B.reset``).
/// With the call `site`, a glob target is named by the functions or the class the site calls of
/// it ([`super::names_members`]); an `EFF201` report stands for every site of its target and
/// names the target.
pub(crate) fn group_texts(
    targets: &CallTargets,
    group: &[usize],
    site: Option<&CallSite>,
) -> (String, String) {
    let text = |i: usize| targets.patterns[i].text.as_str();
    let texts: Vec<&str> = group.iter().map(|&i| text(i)).collect();
    // In the order first named, each once.
    let mut named: Vec<String> = Vec::new();
    let mut seen: FxHashSet<String> = FxHashSet::default();
    for &i in group {
        let pattern = &targets.patterns[i];
        let names = match site {
            Some(site) if super::names_members(pattern.name_part()) => {
                let called = targets.called_at(i, site).into_iter();
                called
                    .map(|name| format!("{name}{}", pattern.list))
                    .collect()
            }
            _ => vec![text(i).to_owned()],
        };
        for name in names {
            if seen.insert(name.clone()) {
                named.push(format!("`{name}`"));
            }
        }
    }
    (texts.join("|"), named.join(" or "))
}

/// Whether a class a contract names stands for its subclasses too: a class target of
/// `call-owners` (`subclasses`), and an `allowed-protocols` pattern (`protocol-subclasses`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Subclasses {
    /// The class and its subclasses: constructing a subclass calls a class target.
    Covered,
    /// The class itself.
    Excluded,
}

impl Subclasses {
    /// The value of a `subclasses`-style key, `default` when it is unset.
    pub(crate) fn of(value: Option<bool>, default: bool) -> Self {
        if value.unwrap_or(default) {
            Self::Covered
        } else {
            Self::Excluded
        }
    }
}

impl CallTargetPattern {
    /// The text without its argument list: the name of what it calls.
    fn name_part(&self) -> &str {
        &self.text[..self.text.len() - self.list.len()]
    }

    /// The classes whose methods the text names, with their subclasses, and the classes it
    /// names.
    pub(crate) fn family(&self) -> &FxHashSet<String> {
        &self.family
    }

    /// Whether the text names every callee ([`names_every_callee`]): it names calls by their
    /// arguments, never by a name an object of unknown class is called by.
    pub(crate) fn names_every_callee(&self) -> bool {
        self.any_callee
    }

    /// Whether the text names the calls of an attribute on any receiver ([`ANY_RECEIVER`]):
    /// it names them at their sites, never by resolution.
    pub(crate) fn names_any_receiver(&self) -> bool {
        self.any_receiver.is_some()
    }
}

/// The values an argument list names, by parameter or by position ([`is_position`]).
pub(crate) type Arguments = Vec<(String, ArgPattern)>;

/// Whether `key` of [`Arguments`] is a position (`0` of `*(0="#")`, the receiver not counted),
/// which no parameter name is.
pub(crate) fn is_position(key: &str) -> bool {
    !key.is_empty() && key.bytes().all(|b| b.is_ascii_digit())
}

/// An entry of an argument list: the values a call may pass for its key.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum ArgPattern {
    /// `=value`: that constant.
    Value(ArgValue),
    /// `="pkg.backend.*"`: every string constant the glob matches whole, dots included.
    Glob(AnyGlob),
    /// `=<dynamic>`: a value heki cannot bound ([`ArgValue::Dynamic`]).
    Dynamic,
    /// `>n` (`Greater`), `<n` (`Less`), and with `or_equal` `>=n`, `<=n`: every integer
    /// constant on that side of `bound`.
    Compare {
        side: Ordering,
        or_equal: bool,
        bound: i64,
    },
    /// `!=a,b`: every constant none of these [`Self::Value`] or [`Self::Glob`] entries match.
    Except(Vec<ArgPattern>),
}

impl ArgPattern {
    fn matches(&self, passed: &ArgValue) -> bool {
        match (self, passed) {
            (Self::Dynamic, passed) => *passed == ArgValue::Dynamic,
            // A value heki cannot bound is judged by no comparison.
            (_, ArgValue::Dynamic) => false,
            (Self::Value(value), passed) => value == passed,
            (Self::Glob(glob), ArgValue::Str(text)) => glob.is_match(text),
            (
                Self::Compare {
                    side,
                    or_equal,
                    bound,
                },
                ArgValue::Int(n),
            ) => n.cmp(bound) == *side || (*or_equal && n == bound),
            (Self::Glob(_) | Self::Compare { .. }, _) => false,
            (Self::Except(excluded), passed) => !excluded.iter().any(|e| e.matches(passed)),
        }
    }
}

/// Whether the call target `text` is an argument list after the bare glob `*`
/// (`*(module="pkg.backend.*")`): it names every call passing the constants, whatever it calls,
/// a function or class of the project or outside it, or a value of unknown class.
pub(crate) fn names_every_callee(text: &str) -> bool {
    text.strip_prefix('*')
        .is_some_and(|rest| rest.starts_with('('))
}

/// The attribute the call target `name` (its text without the argument list) names on any
/// receiver (`split` of `<any>.split`); `None` for a target not naming [`ANY_RECEIVER`].
pub(crate) fn any_receiver_member<'t>(
    name: &'t str,
    context: &'static str,
) -> Result<Option<&'t str>, RuleConfigError> {
    if !name.contains(ANY_RECEIVER) {
        return Ok(None);
    }
    let member = (name.strip_prefix(ANY_RECEIVER))
        .and_then(|rest| rest.strip_prefix('.'))
        .filter(|member| is_identifier(member));
    member
        .map(Some)
        .ok_or_else(|| RuleConfigError::AnyReceiver {
            target: name.to_owned(),
            context,
        })
}

/// A call target's text split into the name it matches and the values its argument list
/// names (`pkg.types.DataType(is_dict=True)`; none for a text without a list). The name never
/// holds a parenthesis (no dotted name or glob does), so the list starts at the first one. An
/// entry names a parameter (`sep="#"`), a position (`0="#"`), or, as a bare constant, the
/// position after the bare constants before it (`str.split("#")`), which come first, as in a
/// call. A keyed entry may also be `key=<dynamic>`, a comparison with an integer
/// (`stacklevel>2`, `>=`, `<`, `<=`), or an exclusion (`stacklevel!=1,2`), whose constants
/// run up to the next keyed entry.
pub(crate) fn split_arguments<'t>(
    text: &'t str,
    context: &'static str,
) -> Result<(&'t str, Option<Arguments>), RuleConfigError> {
    let Some(open) = text.find('(') else {
        return Ok((text, None));
    };
    let invalid = |reason: &'static str| RuleConfigError::InvalidArguments {
        target: text.to_owned(),
        context,
        reason,
    };
    let mut rest = text[open + 1..]
        .strip_suffix(')')
        .ok_or_else(|| invalid("the list does not end the text"))?
        .trim_start();
    let constant = |value: ArgValue| match value {
        ArgValue::Str(text) if has_glob_syntax(&text) => Ok(ArgPattern::Glob(
            AnyGlob::new(&text).map_err(|_| invalid("a string glob is not valid"))?,
        )),
        value => Ok(ArgPattern::Value(value)),
    };
    let mut arguments: Arguments = Vec::new();
    let mut named = false;
    loop {
        let (name, relation, after) = match keyed_entry(rest) {
            Some((name, relation, after)) => {
                named = true;
                (name.to_owned(), relation, after.trim_start())
            }
            None if named => return Err(invalid("a bare constant follows a named entry")),
            None if equal_prefix(rest).is_some() => {
                (arguments.len().to_string(), Relation::Equal, rest)
            }
            None => return Err(invalid("an entry is not `parameter=value` or a constant")),
        };
        if arguments.iter().any(|(n, _)| *n == name) {
            return Err(invalid("a parameter or position is named twice"));
        }
        let no_constant = || invalid("a value is no constant");
        let (value, after) = match relation {
            Relation::Equal => match equal_prefix(after).ok_or_else(no_constant)? {
                (Some(value), after) => (constant(value)?, after),
                (None, after) => (ArgPattern::Dynamic, after),
            },
            Relation::Compare(side, or_equal) => match literal_prefix(after) {
                Some((ArgValue::Int(bound), after)) => (
                    ArgPattern::Compare {
                        side,
                        or_equal,
                        bound,
                    },
                    after,
                ),
                _ => return Err(invalid("a comparison is not with an integer")),
            },
            Relation::Except => {
                let (value, mut after) = literal_prefix(after).ok_or_else(no_constant)?;
                let mut excluded = vec![constant(value)?];
                // A constant after a comma, not a keyed entry, is excluded too.
                while let Some(next) = (after.trim_start().strip_prefix(','))
                    .map(str::trim_start)
                    .filter(|next| keyed_entry(next).is_none())
                {
                    let (value, rest) = literal_prefix(next).ok_or_else(no_constant)?;
                    excluded.push(constant(value)?);
                    after = rest;
                }
                (ArgPattern::Except(excluded), after)
            }
        };
        arguments.push((name, value));
        let after = after.trim_start();
        if after.is_empty() {
            return Ok((&text[..open], Some(arguments)));
        }
        rest = after
            .strip_prefix(',')
            .ok_or_else(|| invalid("entries are not separated by commas"))?
            .trim_start();
    }
}

/// How a keyed entry of an argument list relates its key to its values.
#[derive(Debug, Clone, Copy)]
enum Relation {
    /// `=`
    Equal,
    /// `!=`
    Except,
    /// `>`, `<`, and with `true` `>=`, `<=`.
    Compare(Ordering, bool),
}

/// The key and relation an entry of an argument list starts with (`stacklevel>=`, `0=`), and
/// what follows them; `None` for a bare constant.
fn keyed_entry(text: &str) -> Option<(&str, Relation, &str)> {
    let end = (text.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))).unwrap_or(text.len());
    let (key, after) = text.split_at(end);
    if !(is_identifier(key) || is_position(key)) {
        return None;
    }
    let after = after.trim_start();
    let relations = [
        ("!=", Relation::Except),
        (">=", Relation::Compare(Ordering::Greater, true)),
        ("<=", Relation::Compare(Ordering::Less, true)),
        ("=", Relation::Equal),
        (">", Relation::Compare(Ordering::Greater, false)),
        ("<", Relation::Compare(Ordering::Less, false)),
    ];
    let (rest, relation) = (relations.into_iter())
        .find_map(|(token, relation)| Some((after.strip_prefix(token)?, relation)))?;
    Some((key, relation, rest))
}

/// The value of an `=` entry at the start of `text` and what follows it: a constant
/// ([`literal_prefix`]), or `None` for `<dynamic>`.
fn equal_prefix(text: &str) -> Option<(Option<ArgValue>, &str)> {
    match text.strip_prefix("<dynamic>") {
        Some(rest) => Some((None, rest)),
        None => literal_prefix(text).map(|(value, rest)| (Some(value), rest)),
    }
}

/// Whether `name` is an identifier of ASCII letters, digits, and underscores.
fn is_identifier(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// The constant at the start of `text` and what follows it: `True`, `False`, `None`, an integer,
/// or a string in single or double quotes without a backslash.
fn literal_prefix(text: &str) -> Option<(ArgValue, &str)> {
    if let Some(quote) = text.chars().next().filter(|c| matches!(c, '"' | '\'')) {
        let (value, rest) = text[1..].split_once(quote)?;
        return (!value.contains('\\')).then(|| (ArgValue::Str(value.to_owned()), rest));
    }
    let end = text
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'))
        .unwrap_or(text.len());
    let (word, rest) = text.split_at(end);
    let value = match word {
        "True" => ArgValue::Bool(true),
        "False" => ArgValue::Bool(false),
        "None" => ArgValue::None,
        _ => ArgValue::Int(word.parse().ok()?),
    };
    Some((value, rest))
}

/// The last name of the call target `text` as a member of the classes the rest names.
fn member_name(
    text: &str,
    all_classes: &ContractClasses,
    context: &'static str,
) -> Result<MemberPattern, RuleConfigError> {
    let holder = match split_last_dot(text) {
        Some((holder, _)) => Some(DottedPattern::new(holder, context)?),
        None => None,
    };
    MemberPattern::new(last_name(text), holder.as_ref(), all_classes, context)
}

/// Parse call targets (`call-owners.targets`, `effect-boundaries.call-targets`).
pub(crate) fn parse_call_targets(
    cx: &CheckContext<'_>,
    all_classes: &ContractClasses,
    targets: &[CallTargetText],
    context: &'static str,
    subclasses: Subclasses,
) -> Result<CallTargets, RuleConfigError> {
    let mut patterns = Vec::new();
    let mut matchers = Vec::new();
    for target in targets {
        let text = &target.text;
        let (name, arguments) = split_arguments(text, context)?;
        let any_receiver = any_receiver_member(name, context)?;
        let mut functions = target.matcher(cx, all_classes, context)?;
        if names_every_callee(text) || any_receiver.is_some() {
            functions = functions.naming_calls_only();
        }
        patterns.push(CallTargetPattern {
            text: text.clone(),
            family: functions.method_family().cloned().unwrap_or_default(),
            name: member_name(name, all_classes, context)?,
            list: text[name.len()..].to_owned(),
            any_callee: names_every_callee(text),
            any_receiver: any_receiver.map(str::to_owned),
            arguments: arguments.unwrap_or_default(),
        });
        matchers.push(functions);
    }
    let functions = Arc::new(FunctionMatchers::new(matchers, context)?);
    // The classes each target names, found class by class: when every target ends in a literal
    // name, among the classes whose names end in one.
    let mut constructors: FxHashMap<String, Vec<usize>> = FxHashMap::default();
    let candidates: Box<dyn Iterator<Item = &ContractClass>> = match functions.literal_lasts() {
        Some(lasts) => Box::new(all_classes.ending_in_any(lasts)),
        None => Box::new(all_classes.iter()),
    };
    for class in candidates {
        let naming = functions.naming_class(class);
        if naming.is_empty() {
            continue;
        }
        let subclasses_of = match subclasses {
            Subclasses::Covered => cx.decls.subclasses_of(&class.fqn, Asker::Tests),
            Subclasses::Excluded => Vec::new(),
        };
        for i in naming {
            for named in std::iter::once(class.fqn.clone()).chain(subclasses_of.iter().cloned()) {
                patterns[i].family.insert(named.clone());
                constructors.entry(named).or_default().push(i);
            }
        }
    }
    // A class statement naming a project class deriving from a class outside the project
    // subclasses that class too: the project's class hierarchy names the outside bases.
    let mut outside_subclasses: FxHashMap<String, Vec<usize>> = FxHashMap::default();
    if subclasses == Subclasses::Covered {
        for outside in cx.decls.outside_bases() {
            let naming = functions.naming_external(outside);
            if naming.is_empty() {
                continue;
            }
            for sub in cx.decls.subclasses_of(outside, Asker::Tests) {
                outside_subclasses.entry(sub).or_default().extend(&naming);
            }
        }
    }
    for targets in constructors
        .values_mut()
        .chain(outside_subclasses.values_mut())
    {
        targets.sort_unstable();
        targets.dedup();
    }
    Ok(CallTargets {
        patterns,
        functions,
        constructors,
        outside_subclasses,
    })
}

/// The callee shown for `site` in a call chain: the constructed class or the first candidate.
pub(crate) fn site_callee(site: &CallSite) -> String {
    site.constructs.clone().unwrap_or_else(|| {
        site.project_callees()
            .first()
            .map(|bc| bc.callee.fqn())
            .unwrap_or_default()
    })
}

/// What a report says `site` does with its target: subclasses it (a base of a class
/// statement), reads it (a reference site using it for anything else), hands it on (another
/// reference site), constructs it, or calls it.
pub(crate) fn call_verb(site: &CallSite, reference: bool) -> &'static str {
    if site.is_base {
        "subclasses"
    } else if site.is_read {
        "reads"
    } else if reference {
        "hands on"
    } else if site.constructs.is_some() {
        "constructs"
    } else {
        "calls"
    }
}

/// Whether `site` calls, or names (`references`), a method through a value typed with a protocol
/// `allowance` allows (`allowed-protocols`) that declares it: the receiver's class is the
/// protocol, and the method is the protocol's declaration ([`CallSite::declared`]) or, for a
/// reference, which keeps none, the one the site names.
fn through_allowed_protocol(cx: &CheckContext<'_>, allowance: &Allowance, site: &CallSite) -> bool {
    let (Some(bc), Some(protocol)) = (site.project_callees().first(), site.receiver_protocol())
    else {
        return false;
    };
    let method = site.declared().unwrap_or(&bc.callee);
    let name = method
        .qualname
        .rsplit('.')
        .next()
        .unwrap_or(&method.qualname);
    allowance.allows_protocol(cx.decls, protocol, name)
}

/// Parameters of the caller the object `site` looks the called method up on may be: its
/// receiver (`self._m()`, `cls._m()`, `super()._m()`), or, for a call binding no receiver of its
/// own (`Class._m(self)`), the object every function a call contract judges it by binds as its
/// receiver. The first argument of a call of a static method or of a function is no receiver.
fn looked_up_params(cx: &CheckContext<'_>, site: &CallSite) -> u64 {
    let binds = judged_callees(site).all(|k| cx.decls.function_decl(k).is_some_and(binds_receiver));
    site.recv_params() | if binds { receiver_params(site) } else { 0 }
}

/// Parameters of the caller the receiver of `site` may be (`self.m()`: bit 0); none for a
/// construction, whose object is fresh.
fn receiver_params(site: &CallSite) -> u64 {
    if site.constructs.is_some() {
        return 0;
    }
    site.project_callees()
        .first()
        .and_then(|bc| bc.params.first())
        .map_or(0, |o| o.may_params)
}

/// A call (or a reference) of targets of a `call-owners` contract, made in `caller`, as its
/// reports name it ([`add_call_report`]).
struct CallMade<'s> {
    caller: &'s FuncKey,
    /// The file and the span of the call.
    at: (&'s Path, Span),
    /// The contract, and the first target of the group called (the rank of its reports).
    group: (usize, usize),
    /// The diagnostic target, and the message's name of what is called ([`group_texts`]).
    texts: (&'s str, &'s str),
    /// What the call does with the target ([`call_verb`]).
    verb: &'static str,
    /// What the call calls, as a call chain shows it.
    callee: &'s dyn Fn() -> String,
}

/// Add the report `r` of `call` of a target of `rule`, standing for `sites`.
fn add_call_report<'c>(
    cx: &CheckContext<'c>,
    reports: &mut MergedReports<'c, usize>,
    rule: &CallOwnerRule<'_>,
    call: &CallMade<'_>,
    r: &DelegatedReport,
    sites: Sites,
) {
    let file = r.file(cx.index, call.caller);
    let ((path, span), (contract, rank), (target, called)) = (call.at, call.group, call.texts);
    let name = Named {
        target,
        named: called,
        rank,
        contract,
    };
    let message = || {
        let via = if r.chain.is_empty() {
            String::new()
        } else {
            format!(" via `{}`", call.caller.fqn())
        };
        let place = (rule.allowance).where_text("call owners", "forbidden callers", &rule.label);
        format!("`{}` {} {called}{via} {place}", r.func.qualname, call.verb)
    };
    // A delegated report ends its chain at the call itself.
    let chain = || {
        let mut chain = r.chain.clone();
        if !chain.is_empty() {
            chain.push(CallHop {
                caller: call.caller.clone(),
                callee: (call.callee)(),
                span,
                path: path.to_path_buf(),
            });
        }
        chain
    };
    reports.add(
        file,
        &r.func,
        r.span(span),
        (contract, name),
        sites,
        rule.note,
        message,
        chain,
    );
}

pub(super) struct CallOwnerRule<'r> {
    /// How a report names the contract ([`heki_env::contract_label`]).
    pub(super) label: String,
    pub(super) targets: CallTargets,
    pub(super) allowance: Allowance,
    pub(super) note: Option<&'r str>,
    /// `unresolved`: whether calls heki cannot tie to a class are reported (`MUT207`).
    pub(super) unresolved: UnresolvedMode,
    /// The references that count as calls of a target (`references`).
    pub(super) references: References,
    /// `targets-call-each-other = "allow"` (default): a target may call the others. With
    /// `"report"`, a call is judged for the targets it calls alone ([`Self::allowance_for`]).
    targets_call_each_other: bool,
}

impl CallOwnerRule<'_> {
    /// The groups of matched targets a call is judged for: all together, or, when the targets do
    /// not call each other, each alone.
    pub(super) fn target_groups<'h>(&self, hits: &'h [usize]) -> impl Iterator<Item = &'h [usize]> {
        let size = if self.targets_call_each_other {
            hits.len().max(1)
        } else {
            1
        };
        hits.chunks(size)
    }

    /// The allowance a call of the targets `group` is judged by: the contract's own, or, when
    /// its targets do not call each other, one in which only `group` is guarded, as in a
    /// contract of just those targets.
    pub(super) fn allowance_for(&self, group: &[usize]) -> Cow<'_, Allowance> {
        if self.targets_call_each_other {
            Cow::Borrowed(&self.allowance)
        } else {
            Cow::Owned(self.allowance.guarding_only(group))
        }
    }
}

/// `MUT204`: calls of `call-owners` targets outside their allowed callers, reported like the
/// reads of `MUT203` (private helpers hand them to their callers; functions that only run
/// inside allowed contexts and a class's own initialization are not reported).
pub(crate) fn mut204<'c>(
    cx: &CheckContext<'c>,
    out: &mut Vec<Diagnostic>,
) -> Result<(), RuleConfigError> {
    let (calls, unresolved) = (
        cx.selection.is_enabled("MUT204"),
        cx.selection.is_enabled("MUT207"),
    );
    if !calls && !unresolved || cx.config.call_owners.is_empty() {
        return Ok(());
    }
    let all_classes = project_classes(cx);
    let mut rules = Vec::new();
    let (escaping, decorated) = (std::cell::OnceCell::new(), std::sync::OnceLock::new());
    for (index, rule) in cx.config.call_owners.iter().enumerate() {
        let unresolved = owner_unresolved(rule.unresolved.as_deref(), "call-owners", &rule.name)?;
        let context = "call-owners.targets";
        let subclasses = Subclasses::of(rule.subclasses, flags::SUBCLASSES);
        let texts = super::call_owner_targets(cx, &rule.targets, context)?;
        let targets = parse_call_targets(cx, &all_classes, &texts, context, subclasses)?;
        // The targets may call each other: a call of the guarded operation is checked where it
        // is made, so what the operation does inside is part of it.
        let guarded = Arc::clone(&targets.functions);
        rules.push(CallOwnerRule {
            label: heki_env::contract_label("call-owners", index, &rule.name),
            targets,
            allowance: Allowance::new(
                &AllowanceKeys {
                    allowed: (&rule.allowed_callers, "call-owners.allowed-callers"),
                    forbidden: (&rule.forbidden_callers, "call-owners.forbidden-callers"),
                    exempt: (&rule.exempt_methods, "call-owners.exempt-methods"),
                },
                Overrides::of(rule.include_overrides, cx, &all_classes),
            )?
            .with_targets(guarded)
            .with_attribution(attribution(
                rule.attribution.as_deref(),
                "call-owners",
                &rule.name,
            )?)
            .with_own_receiver(allows_own_receiver(
                rule.own_receiver.as_deref(),
                "call-owners",
                &rule.name,
            )?)
            .with_protocols(named_protocols(
                cx,
                &all_classes,
                (&rule.allowed_protocols, rule.protocol_subclasses),
                "call-owners.allowed-protocols",
            )?)
            .with_escaping(escaping_for(cx, unresolved.is_strict(), &escaping))
            .with_exempt_decorators(
                &rule.exempt_decorators,
                decorated_for(cx, &rule.exempt_decorators, &decorated),
            )
            .with_marks(AllowanceUses::owner(
                cx.allowance_uses,
                "call-owners",
                index,
            )),
            note: rule.message.as_deref(),
            unresolved,
            references: counts_references(rule.references.as_deref(), "call-owners", &rule.name)?,
            targets_call_each_other: targets_call_each_other(
                rule.targets_call_each_other.as_deref(),
                "call-owners",
                &rule.name,
            )?,
        });
    }
    super::unresolved::mut207(cx, &rules, out);
    if !calls {
        return Ok(());
    }
    let sites = cx.sites_by_caller();
    // Asked once per run, as `mut203` does.
    let delegations = Delegations::default();
    let references = if rules.iter().any(|r| r.references != References::Ignored) {
        cx.reference_sites_by_caller()
    } else {
        SitesByCaller::default()
    };
    let mut callers: Vec<&FuncKey> = sites.keys().chain(references.keys()).copied().collect();
    callers.sort();
    callers.dedup();
    let contracts = ContractCalls::new(rules.iter().map(|r| &r.targets))?;
    let mut reports = MergedReports::default();
    let mut families: Vec<Families> = rules.iter().map(|_| Families::default()).collect();
    // The targets each site calls are found for every caller at once (the rule is judged before
    // any check records what it reads), and the reports are then added caller by caller, in
    // order.
    let called_at: Vec<Vec<_>> = par::each(&callers, |key| {
        let calls = sites.get(key).into_iter().flatten();
        let handed = references.get(key).into_iter().flatten();
        (calls.chain(handed))
            .map(|(_, site)| contracts.called(cx.decls, site))
            .collect()
    });
    for (key, called_at) in callers.into_iter().zip(called_at) {
        let caller = key.fqn();
        let mut access_groups = AccessGroups::new();
        let calls = sites.get(key).into_iter().flatten().map(|s| (s, false));
        let handed = references.get(key).into_iter().flatten().map(|s| (s, true));
        for ((&(path, site), reference), called) in calls.chain(handed).zip(called_at) {
            let called = called.into_iter();
            for (c, groups) in
                called.filter(|(c, _)| !reference || rules[*c].references.counts(site))
            {
                let rule = &rules[c];
                if through_allowed_protocol(cx, &rule.allowance, site) {
                    continue;
                }
                for group in groups {
                    let (target, called) = group_texts(&rule.targets, &group, Some(site));
                    let (family_id, family, inside) =
                        families[c].at(cx, &rule.targets, &group, site);
                    let obj = receiver_params(site);
                    let looked_up = looked_up_params(cx, site);
                    let allowance = rule.allowance_for(&group);
                    let owner = cx.index.owner_at(key, site.span);
                    let walk = || {
                        delegated_reports(
                            cx,
                            (&sites, &delegations),
                            (&allowance, &family),
                            (owner, obj, looked_up),
                            inside,
                        )
                    };
                    let callee = || site_callee(site);
                    let call = CallMade {
                        caller: key,
                        at: (path, site.span),
                        group: (c, group[0]),
                        texts: (&target, &called),
                        verb: call_verb(site, reference),
                        callee: &callee,
                    };
                    let add =
                        |reports: &mut MergedReports<'c, usize>, r: &DelegatedReport, sites| {
                            add_call_report(cx, reports, rule, &call, r, sites);
                        };
                    let access = (
                        owner,
                        obj,
                        looked_up,
                        c,
                        family_id,
                        target.clone(),
                        called.clone(),
                    );
                    let site_id = (caller.clone(), site.span);
                    access_groups.report(&mut reports, access, site_id, walk, add);
                }
            }
        }
    }
    // A call of a symbol outside the project is judged in the function making it, as a call of
    // a project target is: it has no receiver of the caller, and no class initializes itself
    // through it. The answers are kept per target: with `targets-call-each-other = "report"`
    // each target has its own allowance.
    let mut outside: Vec<Vec<InsideAllowed>> = (rules.iter())
        .map(|r| {
            r.targets
                .patterns
                .iter()
                .map(|_| InsideAllowed::default())
                .collect()
        })
        .collect();
    let no_family = FxHashSet::default();
    for (key, _) in cx.defined_functions() {
        let mut access_groups = AccessGroups::new();
        for (path, a) in cx.external_accesses(key) {
            if a.kind != AccessKind::Call {
                continue;
            }
            for (c, t) in contracts.naming_external(a) {
                let rule = &rules[c];
                let target = rule.targets.patterns[t].text.as_str();
                let called = format!("`{}`", matched_name(target, || a.name.clone()));
                let callee = || a.name.clone();
                let call = CallMade {
                    caller: key,
                    at: (path, a.span),
                    group: (c, t),
                    texts: (target, &called),
                    verb: "calls",
                    callee: &callee,
                };
                let inside = &mut outside[c][t];
                let allowance = rule.allowance_for(&[t]);
                let owner = cx.index.owner_at(key, a.span);
                let walk = || {
                    delegated_reports(
                        cx,
                        (&sites, &delegations),
                        (&allowance, &no_family),
                        (owner, 0, 0),
                        inside,
                    )
                };
                let add = |reports: &mut MergedReports<'c, usize>, r: &DelegatedReport, sites| {
                    add_call_report(cx, reports, rule, &call, r, sites);
                };
                let site_id = (key.fqn(), a.span);
                let group = (owner, c, t, called.clone());
                access_groups.report(&mut reports, group, site_id, walk, add);
            }
        }
        // A call heki binds to no project code is a call of each target naming every callee
        // whose constants it passes, judged as a call outside the project is.
        for (path, u) in cx.unbound_calls(key) {
            for (c, rule) in rules.iter().enumerate() {
                for t in rule.targets.called_unbound(u) {
                    let target = rule.targets.patterns[t].text.as_str();
                    let called = format!("`{target}`");
                    let callee = || target.to_owned();
                    let call = CallMade {
                        caller: key,
                        at: (path, u.span),
                        group: (c, t),
                        texts: (target, &called),
                        verb: "calls",
                        callee: &callee,
                    };
                    let inside = &mut outside[c][t];
                    let allowance = rule.allowance_for(&[t]);
                    let owner = cx.index.owner_at(key, u.span);
                    let walk = || {
                        delegated_reports(
                            cx,
                            (&sites, &delegations),
                            (&allowance, &no_family),
                            (owner, 0, 0),
                            inside,
                        )
                    };
                    let add =
                        |reports: &mut MergedReports<'c, usize>, r: &DelegatedReport, sites| {
                            add_call_report(cx, reports, rule, &call, r, sites);
                        };
                    let site_id = (key.fqn(), u.span);
                    let group = (owner, c, t, called.clone());

                    access_groups.report(&mut reports, group, site_id, walk, add);
                }
            }
        }
    }
    reports.emit(cx, ("MUT204", "allowed callers"), out, |examples| {
        let allowances = rules.iter().map(|r| &r.allowance).enumerate();
        for (key, path, _, placed) in placed_functions(cx, allowances, |c| examples.wants(c)) {
            for (_, a) in cx.external_accesses(key) {
                if a.kind != AccessKind::Call {
                    continue;
                }
                for (c, t) in contracts.naming_external(a) {
                    let rule = &rules[c];
                    if placed.binary_search(&c).is_err() {
                        continue;
                    }
                    let target = rule.targets.patterns[t].text.as_str();
                    let called = format!("`{}`", matched_name(target, || a.name.clone()));
                    let name = Named {
                        target,
                        named: &called,
                        rank: t,
                        contract: c,
                    };
                    examples.add((&c, name), key, path);
                }
            }
            for &(_, site) in sites.get(key).into_iter().flatten() {
                for (c, groups) in contracts.called(cx.decls, site) {
                    let rule = &rules[c];
                    if placed.binary_search(&c).is_err() {
                        continue;
                    }
                    for group in groups {
                        let (target, called) = group_texts(&rule.targets, &group, Some(site));
                        let name = Named {
                            target: &target,
                            named: &called,
                            rank: group[0],
                            contract: c,
                        };
                        examples.add((&c, name), key, path);
                    }
                }
            }
        }
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{ArgPattern, split_arguments};
    use heki_effect::ArgValue;

    #[test]
    fn an_argument_list_names_constants_by_parameter() {
        let text = |t: &str| ArgValue::Str(t.to_owned());
        for (target, name, arguments) in [
            ("pkg.DataType", "pkg.DataType", None),
            ("pkg:*", "pkg:*", None),
            (
                "pkg.DataType(is_dict=True)",
                "pkg.DataType",
                Some(vec![("is_dict", ArgValue::Bool(true))]),
            ),
            (
                "f( a = False , b=None,c=-3, d=42 )",
                "f",
                Some(vec![
                    ("a", ArgValue::Bool(false)),
                    ("b", ArgValue::None),
                    ("c", ArgValue::Int(-3)),
                    ("d", ArgValue::Int(42)),
                ]),
            ),
            (
                r#"f(kind="a, b=(c)", other='say "x"')"#,
                "f",
                Some(vec![
                    ("kind", text("a, b=(c)")),
                    ("other", text(r#"say "x""#)),
                ]),
            ),
            (
                r#"pkg.*_flags(_kind="")"#,
                "pkg.*_flags",
                Some(vec![("_kind", text(""))]),
            ),
            // A string glob is no constant value.
            (
                r#"*(module="pkg.*", n=1)"#,
                "*",
                Some(vec![("n", ArgValue::Int(1))]),
            ),
            // A bare constant names the next position, and `0=` a position.
            (
                r##"builtins.str.split("#")"##,
                "builtins.str.split",
                Some(vec![("0", text("#"))]),
            ),
            (
                r#"f("a=b", -1, sep="c")"#,
                "f",
                Some(vec![
                    ("0", text("a=b")),
                    ("1", ArgValue::Int(-1)),
                    ("sep", text("c")),
                ]),
            ),
            (
                r##"*(0="#", 2=None)"##,
                "*",
                Some(vec![("0", text("#")), ("2", ArgValue::None)]),
            ),
        ] {
            let expected = arguments.map(|list| {
                list.into_iter()
                    .map(|(n, v)| (n.to_owned(), v))
                    .collect::<Vec<_>>()
            });
            let (split, patterns) = split_arguments(target, "call-owners.targets").unwrap();
            let values = patterns.map(|list| {
                list.into_iter()
                    .filter_map(|(n, p)| match p {
                        ArgPattern::Value(v) => Some((n, v)),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
            });
            assert_eq!((split, values), (name, expected), "{target}");
        }
        for invalid in [
            r#"f(sep="a", "b")"#,
            r#"f("a", 0="b")"#,
            "f(x)",
            r#"f(n>"a")"#,
            "f(n<=None)",
            "f(n!=<dynamic>)",
            "f(n!=1,x)",
            "f(n>1, n<5)",
            "f(n==1)",
        ] {
            assert!(
                split_arguments(invalid, "call-owners.targets").is_err(),
                "{invalid}"
            );
        }
    }

    #[test]
    fn an_entry_matches_the_values_it_names() {
        use ArgValue::{Bool, Dynamic, Int, None as NoneValue, Str};
        let values = [
            Int(1),
            Int(2),
            Int(3),
            Bool(true),
            NoneValue,
            Str("pkg.a".to_owned()),
            Dynamic,
        ];
        for (entry, matched) in [
            ("n=2", vec![Int(2)]),
            (r#"n="pkg.*""#, vec![Str("pkg.a".to_owned())]),
            ("n=<dynamic>", vec![Dynamic]),
            ("<dynamic>", vec![Dynamic]),
            ("n>2", vec![Int(3)]),
            ("n >= 2", vec![Int(2), Int(3)]),
            ("n<2", vec![Int(1)]),
            ("n<=2", vec![Int(1), Int(2)]),
            ("n>-1", vec![Int(1), Int(2), Int(3)]),
            (
                "n!=1,2",
                vec![Int(3), Bool(true), NoneValue, Str("pkg.a".to_owned())],
            ),
            (
                r#"n!="pkg.*", None"#,
                vec![Int(1), Int(2), Int(3), Bool(true)],
            ),
        ] {
            let target = format!("f({entry})");
            let (_, arguments) = split_arguments(&target, "call-owners.targets").unwrap();
            let arguments = arguments.unwrap();
            assert_eq!(arguments.len(), 1, "{target}");
            let pattern = &arguments[0].1;
            let found: Vec<_> = (values.iter())
                .filter(|v| pattern.matches(v))
                .cloned()
                .collect();
            assert_eq!(found, matched, "{target}");
        }
        // An exclusion ends at the next keyed entry.
        let (_, arguments) = split_arguments("f(n!=1, 2, m>0)", "call-owners.targets").unwrap();
        let keys: Vec<_> = arguments.unwrap().into_iter().map(|(k, _)| k).collect();
        assert_eq!(keys, ["n", "m"]);
    }
}
