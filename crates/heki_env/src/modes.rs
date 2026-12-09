//! The words the contract keys that take one of a few take. The first word of each table is the
//! default: a contract that leaves the key out gets it. The check reads each key through its
//! table, and the configuration's JSON Schema lists the same words as `enum` with that default.
//! The other keys with a fixed set of words or a fixed default state them here too.

/// `unresolved` of a boundary (`effect-boundaries`, `import-boundaries`, `path-boundaries`):
/// whether what heki cannot judge is reported.
pub const UNRESOLVED: &[&str] = &["ignore", "report"];

/// `unresolved` of an ownership contract (`write-owners`, `read-owners`, `call-owners`): whether
/// writes, reads, or calls heki cannot tie to a class are reported, and with `unique`, an access
/// on an object of unknown class only under a name no project class outside the targets has.
pub const UNRESOLVED_OWNERS: &[&str] = &["ignore", "report", "unique"];

/// `fresh-objects`: whether writes that construct the object they write are a violation.
pub const FRESH_OBJECTS: &[&str] = &["allow", "report"];

/// `unlisted-dict-keys`: whether a `__dict__` key no target names counts as a target's write.
pub const UNLISTED_DICT_KEYS: &[&str] = &["ignore", "report"];

/// `unlisted-attributes`: `inventory` also counts the declarations of the class body and the
/// class's own initializers.
pub const UNLISTED_ATTRIBUTES: &[&str] = &["ignore", "report", "inventory"];

/// `import-probes`: whether `reads-environment` also forbids the imports that probe for a module.
pub const IMPORT_PROBES: &[&str] = &["allow", "report"];

/// `references`: what a call contract counts as a call of a target besides calling it.
pub const REFERENCES: &[&str] = &["ignore", "calls", "calls-and-bases", "reads"];

/// `attribution`: which function an access is judged in.
pub const ATTRIBUTION: &[&str] = &["call-graph", "lexical"];

/// `targets-call-each-other`: whether the targets of a call contract may call each other.
pub const TARGETS_CALL_EACH_OTHER: &[&str] = &["allow", "report"];

/// `own-receiver`: whether a call or write through the receiver of the method itself is judged.
pub const OWN_RECEIVER: &[&str] = &["report", "allow"];

/// `reach`: what an import boundary judges, each statement or what a module loads.
pub const REACH: &[&str] = &["statement", "import-time", "all"];

/// `type-checking`: whether imports under `TYPE_CHECKING` count.
pub const TYPE_CHECKING: &[&str] = &["ignore", "report"];

/// `module-reads`: whether a read of a loaded module counts as an import.
pub const MODULE_READS: &[&str] = &["ignore", "report"];

/// `imports.cycle-edges`: when an import runs, the classes `IMP101` follows. The names of
/// `heki_effect::imports::Timing`.
pub const TIMING: [&str; 4] = ["body", "lazy", "function", "type-checking"];

/// `imports.cycle-edges` left out: the imports that run while a module loads. An explicit empty
/// list follows none.
pub const CYCLE_EDGES: [&str; 1] = [TIMING[0]];
