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
use serde::{Deserialize, Serialize};
use std::fmt::Debug;

/// A class as the contracts match it.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ContractClass {
    pub fqn: String,
    /// The qualname of the project class inside its module (`Outer.Inner`), looked up for the
    /// [`Self::member`] of a class; `None` otherwise, and for a class the project does not define.
    pub qualname: Option<String>,
}

impl ContractClass {
    /// The class `fqn` with its qualname when the project defines it.
    pub fn with_qualname(project: &ProjectDecls, fqn: String) -> Self {
        let qualname = project.class_qualname(&fqn).map(str::to_owned);
        Self { fqn, qualname }
    }

    /// `class` and then its project bases, as [`Contracts::target_of`] takes them.
    pub fn lineage(project: &ProjectDecls, class: &str) -> Vec<Self> {
        std::iter::once(class.to_owned())
            .chain(project.ancestors_of(class))
            .map(|fqn| Self {
                fqn,
                qualname: None,
            })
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

/// The bits a project function has as a method that a function table of a contract selects,
/// told by the bases of its class in the project declarations ([`Contracts::override_roles`]). Summarizing the function's file reads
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

    /// What the result of a producer shares under each `readonly-returns` contract naming it,
    /// when one names a project function (`fqn` and its `qualname`), an attribute of a class
    /// ([`ContractClass::member`]), or an external symbol (the symbol twice).
    fn readonly_producer(&self, fqn: &str, qualname: &str) -> Option<ContractSharing>;

    /// The number of `invalidation` contracts.
    fn invalidations(&self) -> usize;

    /// The contracts that name the function (`fqn`, and `qualname` for a project function) an
    /// invalidator: calling it announces a change of their targets.
    fn invalidator_of(&self, fqn: &str, qualname: &str) -> u64;

    /// The contracts every target of which a class of the hierarchy of `class` names (`class`, its
    /// bases and its subclasses in `project`): an invalidator that is a method of it and changes
    /// its own object only announces the change of its receiver.
    fn speaks_for_receiver(&self, class: &str, project: &ProjectDecls) -> u64;

    /// The contracts that name the function an exempt writer: its writes need no announcement.
    fn exempt_writer(&self, fqn: &str, qualname: &str) -> u64;

    /// The bits of [`Self::invalidator_of`] that the project function `func` has as a method a
    /// function table of a contract selects, by the bases of its class in `project`.
    fn overriding_invalidator(&self, func: &FuncKey, project: &ProjectDecls) -> u64;

    /// [`OverrideRoles`] of the project function `func`, by the bases of its class in `project`.
    fn override_roles(&self, func: &FuncKey, project: &ProjectDecls) -> OverrideRoles;

    /// How the `write-owners` contracts treat a write made inside the function: bit `2k` when
    /// contract `k` allows it (an allowed writer), bit `2k + 1` when the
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
    /// (`guarded::GuardFacts::accesses`).
    fn guarded_read(&self, name: &str) -> bool;

    /// Whether a read contract names an entry of an attribute named `attr`
    /// (`Class.attr["key"]`, or an `exclude` entry with a key): the summaries then keep the
    /// entries each read of it may read ([`crate::EntriesRead`]).
    fn keyed_read(&self, attr: &str) -> bool;

    /// Whether `guarded-by` of a `write-owners` or `read-owners` contract names the attribute
    /// `attr` of class `classes[0]` or of one of its bases (`classes` as for
    /// [`Self::target_of`]): a value read from it is a lock where heki does not know its type
    /// (`self._lock = lock or threading.Lock()`).
    fn names_lock(&self, classes: &[ContractClass], attr: &str) -> bool;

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
    /// "all"`): the reference sites then include the reads that hand nothing on
    /// (`CallSite::is_read`).
    fn reference_reads(&self) -> bool;

    /// Whether a contract judges calls of project functions (a `call-owners` contract, or an
    /// effect boundary with `forbid-calls`): the summaries then keep the calls heki knows only by
    /// the declaration of a protocol (`Dispatch::declared_call`).
    fn declared_calls(&self) -> bool;

    /// The passed-to tables of the `lambda-parameters` tables, each with its classes of the
    /// lambdas' parameters, then the effect boundaries' passed-to tables, with none, in
    /// configuration order: the summaries record what the calls pass there and type the
    /// parameters of the lambdas they select ([`crate::lambdas::lambda_param_types`]).
    fn passed_scopes(&self) -> &[(heki_env::PassedTo, Option<Vec<String>>)];

    /// Whether a call target has a module part (`pkg:Kind`): the call and reference sites then
    /// keep the name they load a definition of another module by from a project module object
    /// (`CallSite::module_member`).
    fn module_members(&self) -> bool;

    /// Whether a contract names calling `symbol`, a function or class outside the project (a
    /// `call-owners` target or a boundary's `forbid-calls` entry names it, or a boundary forbids
    /// `reads-environment`, `reads-environment-variables`, `writes-environment-variables` or
    /// `nondeterminism` with the ecosystem catalog), or reading it (a call of a name a read
    /// target names is no read of it, which the unmatched-entries check tells): its calls are
    /// kept (`FileSummary::external_accesses`).
    fn external_call(&self, symbol: &str) -> bool;

    /// Whether a boundary's `allow-calls` names `symbol`, a function outside the project: its
    /// calls that change an argument are kept beside those of [`Self::external_call`].
    fn allowed_call(&self, _symbol: &str) -> bool {
        false
    }

    /// Whether some contract names reads of module attributes outside the project: without
    /// one, no read is looked at.
    fn reads_external(&self) -> bool;

    /// Whether a contract names reading `fqn`, an attribute of a module outside the project
    /// (`sys.platform`): a `read-owners` target or a boundary's `forbid-reads` entry.
    fn external_read(&self, fqn: &str) -> bool;

    /// Whether a contract names writing `fqn`, an attribute of a module or class outside the
    /// project (`sys.stdin`, `pathlib.Path.home`) or a value there whose entries it writes
    /// (`sys.modules`): a `write-owners` target names it, or a boundary forbids
    /// `writes-environment-variables` and the ecosystem catalog tags it (`os.environ`).
    fn external_write(&self, fqn: &str) -> bool;

    /// Whether some `write-owners` target or `writes-environment-variables` boundary names a
    /// name outside the project: without one, no write is looked at for it.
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
    /// (the `forbid` token `import-probes`).
    fn import_probes(&self) -> bool;

    /// Whether a `walk-mirrors` contract is declared: the summaries then keep what each
    /// function reads of the documents its parameters hold ([`crate::walks`]).
    fn walks(&self) -> bool;

    /// Whether an `import-boundaries` contract counts the modules an importer reaches by value
    /// (`module-reads = "report"`): they are kept (`AccessKind::ModuleRead`).
    fn reads_modules(&self) -> bool;

    /// Whether an entry of `forbid-imports` of such a contract may forbid importing `name` from
    /// the project module `module`: its reads through the module are kept too.
    fn may_forbid_name(&self, module: &str, name: &str) -> bool;

    /// Whether a `call-owners` contract allows the calls through the receiver of the method
    /// making them (`own-receiver = "allow"`): the call sites then keep the parameters their
    /// receiver may be (`Dispatch::recv_params`).
    fn own_receiver_calls(&self) -> bool;

    /// Whether a `write-owners` contract allows the writes through a value typed with a protocol
    /// it names (`allowed-protocols`): the write sites then tell the writes through a protocol
    /// (`TypedFieldWriteSite::through_protocol`).
    fn write_protocols(&self) -> bool;

    /// Whether an effect boundary or a `write-owners` contract judges writes with
    /// `fresh-objects = "allow"`: a write that a function its scopes reach makes to the object a
    /// parameter holds constructs it when every call reaching the function hands it a new one,
    /// and a `write-owners` contract judges at each call the writes of a callee that the call
    /// names the entry of (`reset(order, "options")` storing `order.data[key]`), public callees
    /// included. So every function with parameters tells the writes and call arguments that are
    /// its parameters' objects nothing kept yet (`NewArg::Param`), and
    /// every function that allocates tells the call arguments that are new objects nothing kept
    /// yet (`NewArg::New`), not only the private helpers.
    fn judges_handed_objects(&self) -> bool;
}
