//! Declared contracts that summaries depend on: the producers of `[[tool.heki.readonly-returns]]`
//! (`MUT202`), the `[[tool.heki.invalidation]]` contracts (`MUT208`), whether any ownership
//! contract is declared, the names whose unresolved reads and calls the strict contracts count
//! (`MUT206`, `MUT207`), whether a call contract counts references as calls (`MUT204`,
//! `EFF201`), and what the effect boundaries forbid outside the project (`EFF201`).
//!
//! The rules layer implements [`Contracts`] from the configuration and hands it to
//! [`crate::analyze_project_with`]; the index keeps it for incremental updates. Facts that depend
//! on a contract are computed into the summaries, so a change of them takes part in Early Cutoff
//! and nothing is computed for contracts a project does not declare. Without a `Contracts`, only
//! the configuration-free half of `MUT202` (`@lru_cache` results) is summarized.

use crate::{ContractSharing, FuncKey, ProjectDecls};
use rustc_hash::FxHashSet;
use serde::{Deserialize, Serialize};
use std::fmt::Debug;

/// A class as the contracts match it. A pattern with a module part (`pkg.model:Model`) compares
/// the class's module and its qualname inside it, which the fqn alone does not tell apart
/// (`pkg.sub.Model` is in module `pkg.sub`, or nested in a class `sub` of `pkg`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ContractClass {
    pub fqn: String,
    /// The qualname of the project class inside its module (`Outer.Inner`), looked up when a
    /// class pattern has a module part ([`Contracts::names_class_modules`]) and for the
    /// [`Self::member`] of a class; `None` otherwise, and for a class the project does not define.
    pub qualname: Option<String>,
}

impl ContractClass {
    /// The class `fqn` as `contracts` match it.
    pub fn new(contracts: &dyn Contracts, project: &ProjectDecls, fqn: String) -> Self {
        if contracts.names_class_modules() {
            Self::with_qualname(project, fqn)
        } else {
            Self {
                fqn,
                qualname: None,
            }
        }
    }

    /// The class `fqn` with its qualname when the project defines it.
    pub fn with_qualname(project: &ProjectDecls, fqn: String) -> Self {
        let qualname = project.class_qualname(&fqn).map(str::to_owned);
        Self { fqn, qualname }
    }

    /// `class` and then its project bases, as [`Contracts::target_of`] takes them.
    pub fn lineage(contracts: &dyn Contracts, project: &ProjectDecls, class: &str) -> Vec<Self> {
        std::iter::once(class.to_owned())
            .chain(project.ancestors_of(class))
            .map(|fqn| Self::new(contracts, project, fqn))
            .collect()
    }

    /// The fqn and the qualname of attribute `attr` of the class, as
    /// [`Contracts::readonly_producer`] takes them: the fqn twice without the qualname, which
    /// then names the attribute of an external class. A project class is built
    /// [`Self::with_qualname`], so a producer may name its private attribute as written in it
    /// (`C.__items` of `_C__items`).
    pub fn member(&self, attr: &str) -> (String, String) {
        let fqn = format!("{}.{attr}", self.fqn);
        let qualname = self
            .qualname
            .as_ref()
            .map_or_else(|| fqn.clone(), |q| format!("{q}.{attr}"));
        (fqn, qualname)
    }
}

/// The bits a project function has as a method of the class family that a `Class.method`
/// entry of a contract with `include-overrides` names, told by the bases of its class in the
/// project declarations ([`Contracts::override_roles`]). Summarizing the function's file reads
/// them, so a change of the family takes part in Early Cutoff, and propagation reads them from
/// the summary without the declarations.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OverrideRoles {
    /// The bits of [`Contracts::exempt_writer`].
    pub exempt_writer: u64,
    /// The bits of [`Contracts::writer_contexts`].
    pub writer_contexts: u64,
}

/// What the declared contracts say about a name, as far as the summaries need it. Masks have
/// one bit per `invalidation` contract, in configuration order (at most 64 contracts).
pub trait Contracts: Debug + Send + Sync {
    /// Whether an ownership contract is declared (`write-owners`, `read-owners`,
    /// `effect-boundaries`, `invalidation`). Only the rules of those contracts read the facts it
    /// turns on: attributes and keys named by `Final` string constants, writes into the entries
    /// of attribute containers, whether a write constructs its object, and the writes heki
    /// cannot tie to a class.
    fn ownership(&self) -> bool;

    /// Whether an `invalidation` target's class or a `readonly-returns` producer has a module
    /// part: only then does a [`ContractClass`] carry its qualname.
    fn names_class_modules(&self) -> bool;

    /// What the result of a producer shares under each `readonly-returns` contract naming it,
    /// when one names a project function (`fqn` and its `qualname`), an attribute of a class
    /// ([`ContractClass::member`]), or an external symbol (the symbol twice).
    fn readonly_producer(&self, fqn: &str, qualname: &str) -> Option<ContractSharing>;

    /// The number of `invalidation` contracts.
    fn invalidations(&self) -> usize;

    /// The contracts that name the function (`fqn`, and `qualname` for a project function) an
    /// invalidator: calling it announces a change of their targets.
    fn invalidator_of(&self, fqn: &str, qualname: &str) -> u64;

    /// The contracts that name the function an exempt writer: its writes need no announcement.
    fn exempt_writer(&self, fqn: &str, qualname: &str) -> u64;

    /// The bits of [`Self::invalidator_of`] that the project function `func` has as a method of
    /// the class family a `Class.method` entry of a contract with `include-overrides` names, by
    /// the bases of its class in `project`.
    fn overriding_invalidator(&self, func: &FuncKey, project: &ProjectDecls) -> u64;

    /// [`OverrideRoles`] of the project function `func`, by the bases of its class in `project`.
    fn override_roles(&self, func: &FuncKey, project: &ProjectDecls) -> OverrideRoles;

    /// How the `write-owners` contracts treat a write made inside the function: bit `2k` when
    /// contract `k` allows it (an allowed writer or an exempt method), bit `2k + 1` when the
    /// function is one of its forbidden writers. Contracts past the 32nd share the bits of
    /// contract `k % 32`: their chains are then kept apart less finely.
    fn writer_contexts(&self, func: &FuncKey) -> u64;

    /// The contracts whose targets include attribute `attr` of an object of class `classes[0]`;
    /// `classes` lists that class and then its bases (a target class covers its subclasses).
    fn target_of(&self, classes: &[ContractClass], attr: &str) -> u64;

    /// Whether a target of some contract names an attribute of class `classes[0]` or of one of
    /// its bases (`classes` as for [`Contracts::target_of`]).
    fn names_class(&self, classes: &[ContractClass]) -> bool;

    /// Whether a `read-owners` contract with `unresolved = "report"`, or an effect boundary with
    /// it judging reads, names attribute `attr`: a read of it on an object of unknown class is
    /// an unresolved access (`MUT206`, `EFF201`).
    fn unresolved_read(&self, attr: &str) -> bool;

    /// Whether a `read-owners` contract with `guarded-by` names the attribute or module name
    /// `name` among its targets: the summaries then keep the locks held at each read of it
    /// (`guarded::GuardFacts::locked_reads`).
    fn guarded_read(&self, name: &str) -> bool;

    /// Whether an effect boundary with `unresolved = "report"` judges reads: the summaries then
    /// keep the reads under a name heki cannot read (`EffectSummary::computed_reads`).
    fn computed_reads(&self) -> bool;

    /// Whether a `call-owners` contract with `unresolved = "report"` names a function, method,
    /// or class whose last name is `name`: a call of a method so named on an object of unknown
    /// class is an unresolved access (`MUT207`).
    fn unresolved_call(&self, name: &str) -> bool;

    /// Whether a `call-owners` contract, or an effect boundary forbidding `calls`, counts a
    /// reference handing one of its targets on as a call of it (`references = "calls"`): the
    /// summaries then carry `FileSummary::reference_sites`.
    fn references(&self) -> bool;

    /// Whether such a contract also counts a class statement naming one of its targets among
    /// its bases (`references = "calls-and-bases"`): the reference sites then include the bases
    /// of class statements (`CallSite::is_base`).
    fn reference_bases(&self) -> bool;

    /// Whether such a contract counts every other use of a target's value too (`references =
    /// "reads"`): the reference sites then include the reads that hand nothing on
    /// (`CallSite::is_read`).
    fn reference_reads(&self) -> bool;

    /// The parameters and positions the argument lists of call targets name
    /// (`DataType(is_dict=True)`, `builtins.str.split("#")`): the summaries then keep the
    /// constants each call passes for them (`CallSite::arguments`), looking up the parameters
    /// the call binds.
    fn marked_params(&self) -> &FxHashSet<String>;

    /// The decorators some contract's `exempt-decorators` lists (`pytest.mark.allow_fail`): the
    /// summaries keep the functions marked with one ([`crate::OptInTables::exempt_marks`]).
    fn exempt_decorators(&self) -> &FxHashSet<String>;

    /// The roles a function carrying `marks` has by them: the bits of [`Self::writer_contexts`]
    /// of the `write-owners` contracts and those of [`Self::exempt_writer`] of the
    /// `invalidation` contracts whose `exempt-decorators` exempts it.
    fn decorated_roles(&self, marks: &[crate::exempt_marks::ExemptMark]) -> OverrideRoles;

    /// The effect boundaries' lambda scopes, each with its boundary's classes of the lambdas'
    /// parameters ([`heki_env::EffectBoundaryRule::lambda_parameter_entries`]), in configuration
    /// order: the summaries type the parameters of the lambdas they select
    /// ([`crate::lambdas::lambda_param_types`]).
    fn lambda_scopes(&self) -> &[(heki_env::LambdaScope, Vec<String>)];

    /// Whether a call target with an argument list names every callee (`*(module="pkg.*")`):
    /// the calls heki binds to no project function or class then keep the constants they pass
    /// for the marked parameters and positions (`FileSummary::unbound_calls`).
    fn any_callee_arguments(&self) -> bool;

    /// Whether a call target names the attribute `name` on any receiver (`<any>.split("#")`):
    /// an attribute call of that name then keeps its constants, whatever heki binds it to
    /// (`FileSummary::unbound_calls`, [`crate::UnboundCall::member`]).
    fn any_receiver_call(&self, name: &str) -> bool;

    /// Whether a call target has a module part (`pkg:Kind`): the call and reference sites then
    /// keep the name they load a definition of another module by from a project module object
    /// (`CallSite::module_member`).
    fn module_members(&self) -> bool;

    /// Whether a contract names calling `symbol`, a function or class outside the project (a
    /// `call-owners` target or a boundary's `call-targets` entry names it, or a boundary forbids
    /// `reads-environment`, `writes-environment` or `nondeterminism` with the ecosystem
    /// catalog), or reading it (a call of a name a read target names is no read of it, which the
    /// unmatched-entries check tells): its calls are kept (`FileSummary::external_accesses`).
    fn external_call(&self, symbol: &str) -> bool;

    /// Whether some contract names reads of module attributes outside the project: without
    /// one, no read is looked at.
    fn reads_external(&self) -> bool;

    /// Whether a contract names reading `fqn`, an attribute of a module outside the project
    /// (`sys.platform`): a `read-owners` target or a boundary's `read-targets` entry.
    fn external_read(&self, fqn: &str) -> bool;

    /// Whether a contract names writing `fqn`, an attribute of a module or class outside the
    /// project (`sys.stdin`, `pathlib.Path.home`) or a value there whose entries it writes
    /// (`sys.modules`): a `write-owners` target names it, or a boundary forbids
    /// `writes-environment` and the ecosystem catalog tags it (`os.environ`).
    fn external_write(&self, fqn: &str) -> bool;

    /// Whether some `write-owners` target or `writes-environment` boundary names a name outside
    /// the project: without one, no write is looked at for it.
    fn writes_external(&self) -> bool;

    /// Whether a `read-owners` or `write-owners` target, or an effect boundary's read or write
    /// entry, has a module part naming a name of a module's namespace (`pkg.api:LIMIT`, `pkg.api:*`): without one, no import is looked at
    /// for its names.
    fn names_namespaces(&self) -> bool;

    /// Whether such a target names `name` of the project module `module`: its reads and writes
    /// are kept (`AccessKind::NamespaceRead`, `AccessKind::NamespaceWrite`).
    fn names_namespace(&self, module: &str, name: &str) -> bool;

    /// Whether an effect boundary's read entry names `name` of the project module `module`:
    /// its loads in the module's own functions are kept too (`AccessKind::OwnGlobalRead`).
    fn names_own_global(&self, module: &str, name: &str) -> bool;

    /// Whether an effect boundary reports the imports that probe whether a module is installed
    /// (`import-probes = "report"`).
    fn import_probes(&self) -> bool;

    /// Whether an `import-boundaries` contract counts the modules an importer reaches by value
    /// (`module-reads = "report"`): they are kept (`AccessKind::ModuleRead`).
    fn reads_modules(&self) -> bool;

    /// Whether a `call-owners` contract allows the calls through the receiver of the method
    /// making them (`own-receiver = "allow"`): the call sites then keep the parameters their
    /// receiver may be (`Dispatch::recv_params`).
    fn own_receiver_calls(&self) -> bool;

    /// Whether a `write-owners` contract allows the writes through a value typed with a protocol
    /// it names (`allowed-protocols`): the write sites then tell the writes through a protocol
    /// (`TypedFieldWriteSite::through_protocol`).
    fn write_protocols(&self) -> bool;

    /// Whether an effect boundary judges writes with `fresh-objects = "allow"`: a write that a
    /// function its scopes reach makes to the object a parameter holds constructs it when every
    /// call reaching the function hands it a new one, so every function with parameters tells
    /// the writes and call arguments that are its parameters' objects nothing kept yet
    /// (`Construction::Param`, `NewArg::Param`), not only the private helpers.
    fn judges_handed_objects(&self) -> bool;

    /// Whether a function table reading a source was judged with rows that name other methods
    /// in `project` now: the facts the summaries hold of it are out of date, and only making
    /// every summary again with contracts parsed again brings them up to date.
    fn rows_moved(&self, project: &ProjectDecls) -> bool;

    /// Read the rows of every source a function table reads against `project` now, as a
    /// summary reading the table would: an index restored from summaries made earlier holds
    /// facts of those rows, and [`Self::rows_moved`] compares later rows with them.
    fn read_rows(&self, project: &ProjectDecls);
}
