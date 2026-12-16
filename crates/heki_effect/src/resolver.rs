//! Module names, import maps, project declarations, and the 4-priority lightweight receiver
//! type resolution (Advisory lane only; never reports type errors).
//!
//! Priorities:
//! 1. Exact: local construction and direct imports (`LoadGlobal`, `Import`, `AttrLoad` on a
//!    module, calls of classes, `AllocBuiltin`, `Copy`).
//! 2. Typed: PEP 484 parameter / local / return annotations, `self` / `cls`.
//! 3. Typed: `self.attr` types established in `__init__` / `__post_init__` and module global
//!    types established in the module body, each the join of every store of it
//!    ([`stores`]), and annotations.
//! 4. Heuristic: CHA over project subclasses, at most `CHA_CANDIDATE_LIMIT` candidates.
//!
//! Reading a property (`obj.attr` on a project-class instance whose `attr` is a getter) runs
//! its getter, so `resolve_attr_load` resolves it like a method call.

use crate::capacity::CapacityOf;
use crate::decorators;
use crate::library_types::reader::SKIPPED_METHODS;
use crate::library_types::view::LibraryTypes;
use crate::only_read::{LiteralAnnotation, ParamAnnotation};
use crate::ownership;
use crate::patches;
use crate::readonly::{ContainerFamily, ContainerKind, FamilyLevel, FamilyRole};
use crate::types::{
    Added, Args, Elem, Excluded, Getter, Held, HeldKeywords, Obj, Ty, generic, typing_generic,
};
use crate::{FuncKey, ModuleInput};
use heki_ast::Span;
use heki_env::HekiConfig;
use heki_ir::walk::{
    Answer, Budget, FnShape, Metered, ReadLog, SharedMemo, Tallied, Use, Visit, reach,
};
use heki_ir::{
    BinOpKind, BlockId, BuiltinKind, CheckedLen, ConstLiteral, DictEntry, FnIndex, FunctionId,
    FunctionKind, GlobalStores, Inst, InstKind, IrFunction, LastBindings, ModuleIr, Must,
    PathReader, Paths, PatternShape, Progress, SmallDisplay, Terminator, VarId,
};
use heki_kb::StubLayers;
use heki_kb::sqlite::part_names_file;
use heki_kb::{
    ArgFact, CopyDepth, EcosystemEntry, EffectiveEcosystemKb, EffectiveSoundnessKb, ExecEffectKind,
    FieldItems, LiteralValue,
};
use heki_semantic::{ClassInfo, ModuleImport, ScopeKind, SemanticModel, StarImport, mangling};
use rayon::prelude::*;
use rustc_hash::{FxBuildHasher, FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::cell::{OnceCell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::hash::BuildHasher;
use std::ops::Bound;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, PoisonError, RwLock};

mod binding;
mod chained_methods;
mod decorated;
mod fields;
pub(crate) mod fixtures;
mod forwarded;
mod getattr_exports;
mod handed;
mod init_containers;
mod package_paths;
mod returns;
mod sentinels;
pub(crate) mod stores;
mod type_names;
mod workspace;

/// The tallies of the tables of [`ProjectDecls`] ([`Metered`]).
pub(crate) mod tables {
    heki_ir::tally! {
        pub(crate) Modules = "index ProjectDecls::modules";
        pub(crate) PytestModules = "index ProjectDecls::pytest_modules";
        pub(crate) Subclasses = "index ProjectDecls::subclasses";
        pub(crate) ProductionSubclasses = "index ProjectDecls::production_subclasses";
        pub(crate) PropertyNames = "index ProjectDecls::property_names";
        pub(crate) ReturningNames = "index ProjectDecls::returning_names";
        pub(crate) BindingNames = "index ProjectDecls::binding_names";
        pub(crate) AliasNames = "index ProjectDecls::alias_names";
        pub(crate) TypedDicts = "index ProjectDecls::typed_dicts";
        pub(crate) Frozen = "index ProjectDecls::frozen";
        pub(crate) Built = "index ProjectDecls::built";
        pub(crate) ProtocolClasses = "index ProjectDecls::protocol_classes";
        pub(crate) Protocols = "index ProjectDecls::protocols";
        pub(crate) GrownElsewhere = "index ProjectDecls::grown_elsewhere";
        pub(crate) ReboundElsewhere = "index ProjectDecls::rebound_elsewhere";
        pub(crate) ReboundInTests = "index ProjectDecls::rebound_in_tests";
        pub(crate) GetattrCalled = "index ProjectDecls::getattr_called";
        pub(crate) GetattrOpen = "index ProjectDecls::getattr_open";
        pub(crate) ReboundOwners = "index ProjectDecls::rebound_owners";
        pub(crate) FieldValues = "index ProjectDecls::field_values";
        pub(crate) HeldValues = "index ProjectDecls::held_values";
        pub(crate) ChangedPaths = "index ProjectDecls::changed_paths";
        pub(crate) CopyRegistered = "index ProjectDecls::copy_registered";
        pub(crate) Families = "index ProjectDecls::families";
        pub(crate) Lines = "index ProjectDecls::lines";
        pub(crate) KeptAnswerReads = "index ProjectDecls kept answers";
        pub(crate) ElsewhereGlobals = "index ProjectDecls::elsewhere.globals";
        pub(crate) ElsewhereAttrs = "index ProjectDecls::elsewhere.attrs";
        pub(crate) ElsewhereOnInstances = "index ProjectDecls::elsewhere.on_instances";
        pub(crate) ElsewhereUnnamed = "index ProjectDecls::elsewhere.unnamed";
        pub(crate) ElsewhereGlobalsInTests = "index ProjectDecls::elsewhere.globals_in_tests";
        pub(crate) ElsewhereUnnamedInTests = "index ProjectDecls::elsewhere.unnamed_in_tests";
        pub(crate) ElsewhereHandedOn = "index ProjectDecls::elsewhere.handed_on";
        pub(crate) ElsewhereHeld = "index ProjectDecls::elsewhere.held";
        pub(crate) ElsewhereUntypedAttrs = "index ProjectDecls::elsewhere.untyped_attrs";
        pub(crate) ElsewhereUntypedPastGuard = "index ProjectDecls::elsewhere.untyped_past_guard";
        pub(crate) ElsewhereUntypedDeleted = "index ProjectDecls::elsewhere.untyped_deleted";
        pub(crate) ElsewhereDeletedAttrs = "index ProjectDecls::elsewhere.deleted_attrs";
        pub(crate) ElsewhereAnyModuleGlobals = "index ProjectDecls::elsewhere.any_module_globals";
        pub(crate) ElsewhereOnClasses = "index ProjectDecls::elsewhere.on_classes";
        pub(crate) ElsewhereOnClassesBuilt = "index ProjectDecls::elsewhere.on_classes_built";
        pub(crate) ElsewhereUnnamedOnClasses = "index ProjectDecls::elsewhere.unnamed_on_classes";
        pub(crate) ElsewhereHookedClasses = "index ProjectDecls::elsewhere.hooked_classes";
        pub(crate) ElsewhereStateSetOn = "index ProjectDecls::elsewhere.state_set_on";
        pub(crate) ElsewhereHookParamClasses = "index ProjectDecls::elsewhere.hook_param_classes";
    }
}

use decorated::DecoratorScopes;
pub use decorated::{CallArguments, DecoratorUse, HandsCallOn};
pub use fields::{
    BoundObjects, Changeable, FieldDefault, FieldValues, Generated, InitField, InitFields,
};
pub use forwarded::{ForwardedReturn, ForwardingCall};
pub use handed::{CalledItem, CalledMember, HandingCall};
pub(crate) use handed::{own_params, sole_param};
pub use returns::{CallItems, NoItems, PassedArgument, PassedItems, ReturnFact, ReturnedItems};
pub use sentinels::object_sentinel_calls;
pub(crate) use type_names::type_expression_text;

/// The derived indexes of a [`ProjectDecls`] version (`ProjectDecls::index_changes`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Indexes {
    subclasses: Metered<FxHashMap<String, Vec<String>>, tables::Subclasses>,
    production_subclasses: Metered<FxHashMap<String, Vec<String>>, tables::ProductionSubclasses>,
    property_names: Metered<FxHashSet<String>, tables::PropertyNames>,
    returning_names: Metered<FxHashSet<String>, tables::ReturningNames>,
    binding_names: Metered<FxHashSet<String>, tables::BindingNames>,
    alias_names: Metered<FxHashSet<String>, tables::AliasNames>,
    frozen: Metered<FxHashSet<String>, tables::Frozen>,
    built: Metered<FxHashMap<String, Built>, tables::Built>,
    typed_dicts: Metered<FxHashSet<String>, tables::TypedDicts>,
    protocol_classes: Metered<FxHashSet<String>, tables::ProtocolClasses>,
    protocols: Metered<FxHashMap<String, ImplementedBy>, tables::Protocols>,
    grown_elsewhere: Metered<FxHashSet<String>, tables::GrownElsewhere>,
    rebound_elsewhere: Metered<FxHashSet<String>, tables::ReboundElsewhere>,
    rebound_in_tests: Metered<FxHashSet<String>, tables::ReboundInTests>,
    getattr_called: Metered<FxHashSet<String>, tables::GetattrCalled>,
    getattr_open: Metered<FxHashSet<String>, tables::GetattrOpen>,
    changed_paths: Metered<BTreeMap<String, PathChange>, tables::ChangedPaths>,
    copy_registered: Metered<FxHashSet<String>, tables::CopyRegistered>,
    families:
        Metered<FxHashMap<(ContainerKind, FamilyLevel, Asker), FamilyMembers>, tables::Families>,
    setstate_called: bool,
    pytest_modules: Metered<FxHashMap<String, Vec<String>>, tables::PytestModules>,
    rebound_owners: Metered<FxHashSet<String>, tables::ReboundOwners>,
}

/// The project classes a value of a container family's class may be at one level (R2 over the
/// family: [`ProjectDecls::implementers`]), and what may make a class outside them one.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FamilyMembers {
    /// Sorted, each once.
    pub classes: Vec<String>,
    pub open: Option<FamilyOpen>,
}

/// What lets a value of a container ABC be of a class heki does not list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum FamilyOpen {
    /// A `register` call registers a class heki cannot name with this class.
    Register(String),
    /// This class of the family binds `__subclasshook__`, which may accept any class: an ABC's
    /// subclass check asks the hooks of its subclasses.
    SubclassHook(String),
}

static NO_MEMBERS: FamilyMembers = FamilyMembers {
    classes: Vec::new(),
    open: None,
};

/// The key of the declarations' read log an answer from [`ProjectDecls::implementers`] notes:
/// the first class of the table read at the level (`builtins.list`, `typing.Sequence`), among
/// the classes whose project-wide facts were looked up.
fn family_key(kind: ContainerKind, level: FamilyLevel) -> &'static str {
    (ContainerFamily::TABLE.iter())
        .find(|r| r.kind == kind && level.role() == r.role)
        .map_or("", |r| r.class)
}

/// Names every class has, which a protocol's body defines without requiring them.
const IMPLICIT_MEMBERS: &[&str] = &[
    "__annotations__",
    "__class__",
    "__classcell__",
    "__dict__",
    "__doc__",
    "__firstlineno__",
    "__init__",
    "__module__",
    "__qualname__",
    "__slots__",
    "__static_attributes__",
];

/// The enumeration classes of the standard library.
const ENUMS: &[&str] = &[
    "enum.Enum",
    "enum.IntEnum",
    "enum.StrEnum",
    "enum.Flag",
    "enum.IntFlag",
    "enum.ReprEnum",
];

/// The data types an enumeration's members' values may be instances of, by a class along its
/// MRO that mixes it in: the builtin type itself, or a standard enumeration deriving from it.
const ENUM_MIXINS: &[(&str, &str)] = &[
    ("builtins.str", "builtins.str"),
    ("builtins.int", "builtins.int"),
    ("builtins.float", "builtins.float"),
    ("builtins.bytes", "builtins.bytes"),
    ("enum.StrEnum", "builtins.str"),
    ("enum.IntEnum", "builtins.int"),
    ("enum.IntFlag", "builtins.int"),
];

/// CHA fan-out limit: more candidates than this leave the call unresolved (`unknown_calls`).
pub const CHA_CANDIDATE_LIMIT: usize = 8;

/// Builtin classes whose instances are instances of no other class heki can name besides their
/// builtin bases (`bool` of `int`): a parameter declared with one takes no other class
/// ([`ProjectDecls::takes_declared`]).
const CONCRETE_BUILTINS: &[&str] = &[
    "builtins.bool",
    "builtins.bytearray",
    "builtins.bytes",
    "builtins.complex",
    "builtins.dict",
    "builtins.float",
    "builtins.frozenset",
    "builtins.int",
    "builtins.list",
    "builtins.set",
    "builtins.str",
    "builtins.tuple",
];

/// `(given, taken)`: an argument of the class `given` that a parameter declared with the class
/// `taken` takes, though `given` does not derive from it (the numeric promotions, `bool` as an
/// `int`, and the buffers a type checker takes as `bytes`).
const NUMERIC_PROMOTIONS: &[(&str, &str)] = &[
    ("builtins.bool", "builtins.complex"),
    ("builtins.bool", "builtins.float"),
    ("builtins.bool", "builtins.int"),
    ("builtins.bytearray", "builtins.bytes"),
    ("builtins.float", "builtins.complex"),
    ("builtins.int", "builtins.complex"),
    ("builtins.int", "builtins.float"),
    ("builtins.memoryview", "builtins.bytes"),
];

/// The container ABCs of `collections.abc` and `typing`: an instance of one may be of any
/// class, so a parameter declared with a class of [`CONCRETE_BUILTINS`] or a project class does
/// not take every instance of it.
const ABSTRACT_CONTAINERS: &[&str] = &[
    "collections.abc.Collection",
    "collections.abc.Container",
    "collections.abc.Iterable",
    "collections.abc.Iterator",
    "collections.abc.Mapping",
    "collections.abc.MutableMapping",
    "collections.abc.MutableSequence",
    "collections.abc.MutableSet",
    "collections.abc.Sequence",
    "collections.abc.Set",
    "typing.AbstractSet",
    "typing.Collection",
    "typing.Container",
    "typing.Iterable",
    "typing.Iterator",
    "typing.Mapping",
    "typing.MutableMapping",
    "typing.MutableSequence",
    "typing.MutableSet",
    "typing.Sequence",
];

/// The classes whose implementations [`ProjectDecls::instance_targets_complete`] checks at most:
/// a receiver class with more subclasses than this has no complete set of targets.
pub const DISPATCH_CLASS_LIMIT: usize = 64;

/// Upper bound on re-export alias chasing (`pkg.__init__` re-exporting `pkg.sub.Foo`).
const MAX_ALIAS_CHASE: usize = 8;

/// The most star imports nested in one another that deciding the name they bind follows
/// ([`ProjectDecls::star_binding`]): each is a level of the native stack, and past it the name
/// may be bound below, so it stays open. Packages nest a few.
const MAX_STAR_IMPORT_DEPTH: usize = 128;

/// A base heki names no class for, in [`ClassDecl::bases`]: an expression, a module variable,
/// or a value its class statement's scope binds (`def factory(Base): class Derived(Base)`). The
/// MRO keeps it as a base outside the project that heki knows nothing of, which may define
/// anything; no class derives from it. Each is a class of its own, named after its class
/// statement and its place among the bases (`<unknown pkg.mod.Left 0>`), so two unknown bases
/// never order each other in an MRO, as two distinct classes do not.
const UNKNOWN_BASE: &str = "<unknown";

/// Whether the base `base` of a [`ClassDecl`] is one heki names no class for
/// ([`UNKNOWN_BASE`]).
pub fn is_unknown_base(base: &str) -> bool {
    base.starts_with(UNKNOWN_BASE)
}

/// Upper bound on the attribute loads behind a module-level constant's value
/// (`KEY = pkg.sub.keys.OTHER`: three): a dotted name a few modules deep takes a few.
const MAX_CONSTANT_ATTRS: usize = 16;

/// The most dotted segments past the first that a module alias's object may have
/// ([`module_aliases`]).
const MAX_ALIAS_SEGMENTS: usize = 8;

const BUILTIN_TYPES: &[&str] = &[
    "list",
    "dict",
    "frozendict",
    "set",
    "frozenset",
    "tuple",
    "str",
    "bytes",
    "bytearray",
    "int",
    "float",
    "bool",
    "object",
    "memoryview",
    "range",
];

/// The exception and warning classes of `builtins` (`IOError` and `EnvironmentError`, which name
/// `OSError`, are left out): a value annotated with one, or built by calling one, is an instance
/// of a class whose methods and namespace the language fixes, as one of [`BUILTIN_TYPES`] is.
const BUILTIN_EXCEPTIONS: &[&str] = &[
    "ArithmeticError",
    "AssertionError",
    "AttributeError",
    "BaseException",
    "BaseExceptionGroup",
    "BlockingIOError",
    "BrokenPipeError",
    "BufferError",
    "BytesWarning",
    "ChildProcessError",
    "ConnectionAbortedError",
    "ConnectionError",
    "ConnectionRefusedError",
    "ConnectionResetError",
    "DeprecationWarning",
    "EOFError",
    "EncodingWarning",
    "Exception",
    "ExceptionGroup",
    "FileExistsError",
    "FileNotFoundError",
    "FloatingPointError",
    "FutureWarning",
    "GeneratorExit",
    "ImportError",
    "ImportWarning",
    "IndentationError",
    "IndexError",
    "InterruptedError",
    "IsADirectoryError",
    "KeyError",
    "KeyboardInterrupt",
    "LookupError",
    "MemoryError",
    "ModuleNotFoundError",
    "NameError",
    "NotADirectoryError",
    "NotImplementedError",
    "OSError",
    "OverflowError",
    "PendingDeprecationWarning",
    "PermissionError",
    "ProcessLookupError",
    "PythonFinalizationError",
    "RecursionError",
    "ReferenceError",
    "ResourceWarning",
    "RuntimeError",
    "RuntimeWarning",
    "StopAsyncIteration",
    "StopIteration",
    "SyntaxError",
    "SyntaxWarning",
    "SystemError",
    "SystemExit",
    "TabError",
    "TimeoutError",
    "TypeError",
    "UnboundLocalError",
    "UnicodeDecodeError",
    "UnicodeEncodeError",
    "UnicodeError",
    "UnicodeTranslateError",
    "UnicodeWarning",
    "UserWarning",
    "ValueError",
    "Warning",
    "ZeroDivisionError",
];

/// Whether `name` is a class of `builtins` whose instances heki types.
fn is_builtin_type(name: &str) -> bool {
    BUILTIN_TYPES.contains(&name) || BUILTIN_EXCEPTIONS.contains(&name)
}

// ------------------------------------------------------------------------------ module names

/// How module names derive from project-relative paths.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModuleLayout {
    /// The source roots below the project root: project-relative POSIX directories whose files
    /// are named relative to them (`src/acme/io.py` is `acme.io` under `src`).
    pub source_roots: Vec<String>,
    /// The packages of the workspace members without a source root of their own (a flat
    /// layout: `packages/b/beta/__init__.py`), each named below its member (`beta.io`) as
    /// installing the member names it. The member's other files (`main.py`, `tests/`) keep their
    /// names below the project root, where the same files of other members do not clash.
    pub member_packages: Vec<String>,
    /// The project root is a package itself (`__init__.py`, and no other source root): heki names
    /// its modules top-level, and relative imports may climb to it.
    pub root_is_package: bool,
    /// The project root holds a `setup.py`: a build script heki does not read decides which
    /// files the distribution ships besides the packages heki knows
    /// ([`crate::code_kind::code_kind`]).
    pub build_script: bool,
    /// What decides the files the project's distribution ships, as far as heki reads it.
    pub distribution: Distribution,
}

/// What decides the files the project's distribution ships, as far as heki reads it
/// ([`ModuleLayout::distribution`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Distribution {
    /// A build heki reads: setuptools (also when no backend is named), Hatch, uv or Flit,
    /// without a setting heki does not read.
    #[default]
    Read,
    /// No packaging metadata: no `pyproject.toml` with a `[build-system]` or `[project]` table,
    /// no `setup.py`, and no `setup.cfg` that configures setuptools. Nothing says the project
    /// is a distribution that ships its files.
    Undeclared,
    /// What heki does not read decides them, named here: a backend other than those, a setting
    /// of one that adds or renames files, a `setup.cfg` setuptools reads, or a `setup.py`.
    Unread(String),
}

impl Distribution {
    /// The distribution of the project at `root`, as its `pyproject.toml` describes the build
    /// (`build`), with the build files at the root (`is_file`): a `setup.py`, and a `setup.cfg`
    /// that configures setuptools ([`heki_env::setup_cfg_builds`]).
    fn detect(
        root: &Path,
        build: Option<&heki_env::Build>,
        is_file: &dyn Fn(&Path) -> bool,
    ) -> Self {
        let setup_cfg = root.join("setup.cfg");
        let configures = || {
            is_file(&setup_cfg)
                && std::fs::read_to_string(&setup_cfg)
                    .is_ok_and(|text| heki_env::setup_cfg_builds(&text))
        };
        match build.filter(|b| b.declares) {
            Some(heki_env::Build {
                unread: Some(what), ..
            }) => Self::Unread(what.clone()),
            _ if is_file(&root.join("setup.py")) => Self::Unread("`setup.py`".to_owned()),
            Some(b) if b.setuptools && configures() => Self::Unread("`setup.cfg`".to_owned()),
            Some(_) => Self::Read,
            None if configures() => Self::Unread("`setup.cfg`".to_owned()),
            None => Self::Undeclared,
        }
    }
}

impl ModuleLayout {
    /// The `pyproject.toml` of every workspace member of the project at `root`: the files that
    /// decide which packages the layout holds ([`Self::detect`]), besides the root's own.
    pub fn member_manifests(root: &Path, cfg: &HekiConfig) -> Vec<PathBuf> {
        let is_file = |p: &Path| p.is_file();
        (workspace::member_dirs(root, &cfg.workspaces, &is_file).into_iter())
            .map(|member| root.join(member).join("pyproject.toml"))
            .collect()
    }

    /// The layout of the project at `root`: the `src` setting's directories, else the ones ty
    /// detects ([`detect_source_roots`]) and those of the members of the project's uv, Hatch,
    /// and PDM workspaces (`HekiConfig::workspaces`).
    pub fn detect(root: &Path, cfg: &HekiConfig) -> Self {
        Self::detect_without(root, cfg, &|_| false)
    }

    /// [`Self::detect`] with the files `gone` names counted absent, although the disk may still
    /// list them: a deletion the editor reported (on Windows a deleted file stays listed until
    /// its last handle closes).
    pub fn detect_without(root: &Path, cfg: &HekiConfig, gone: &dyn Fn(&Path) -> bool) -> Self {
        let is_file = |p: &Path| p.is_file() && !gone(p);
        let (source_roots, member_packages) = match &cfg.src {
            Some(dirs) => (
                dirs.iter().filter(|d| !d.is_empty()).cloned().collect(),
                Vec::new(),
            ),
            None => {
                let mut roots = source_roots(root, cfg.project_name.as_deref(), &is_file);
                let members = workspace::member_layout(root, &cfg.workspaces, &is_file);
                roots.extend(members.source_roots);
                (roots, members.packages)
            }
        };
        Self {
            root_is_package: source_roots.is_empty()
                && member_packages.is_empty()
                && is_file(&root.join("__init__.py")),
            build_script: is_file(&root.join("setup.py")),
            distribution: Distribution::detect(root, cfg.build.as_ref(), &is_file),
            source_roots,
            member_packages,
        }
    }

    /// Module name of `rel` (the normalized project-relative path `rel_posix` produces) below
    /// the deepest source root or member holding it, else below the project root
    /// ([`module_name_for_path`]).
    pub fn module_name(&self, rel: &Path) -> Option<(String, bool)> {
        let below_member = self
            .member_packages
            .iter()
            .map(Path::new)
            .filter(|package| rel.starts_with(package))
            .filter_map(|package| rel.strip_prefix(package.parent()?).ok());
        let below_root = self
            .source_root_of(rel)
            .and_then(|r| rel.strip_prefix(r).ok())
            .into_iter()
            .chain(below_member)
            .min_by_key(|rest| rest.components().count())
            // pytest imports a `conftest.py` outside a package by the bare name `conftest`,
            // which the project root's and the one directly in each source root share: such a
            // file keeps its path below the project root (`src.conftest`), one module each.
            .filter(|rest| *rest != Path::new("conftest.py"));
        module_name_for_path(below_root.unwrap_or(rel))
    }

    /// The deepest source root holding `rel` (a path as for [`Self::module_name`]), `None` when
    /// none does (a member's package or the project root names it).
    pub fn source_root_of(&self, rel: &Path) -> Option<&str> {
        self.source_roots
            .iter()
            .filter_map(|r| Some((r, rel.strip_prefix(r).ok()?)))
            .min_by_key(|(_, rest)| rest.components().count())
            .map(|(r, _)| r.as_str())
    }
}

/// A directory that is not a package (no `__init__.py`, or a stub for one). As a source root it
/// holds the project's top-level packages, namespace packages, and modules (`src/` is the layout
/// packaging tools install from); a regular package is imported by its own name (`src.pkg`).
pub fn is_source_dir(dir: &Path, is_file: &dyn Fn(&Path) -> bool) -> bool {
    dir.is_dir()
        && !["__init__.py", "__init__.pyi"]
            .iter()
            .any(|f| is_file(&dir.join(f)))
}

/// The source roots ty detects without a configured one: `src`, `<project-name>` when
/// `<project-name>/<project-name>` is a directory, and `python` (maturin), each a directory that
/// is not a package and holds a Python file ([`holds_python`]). `project_name` is `project.name`
/// of the `pyproject.toml`, else the root's own name.
pub fn detect_source_roots(root: &Path, project_name: Option<&str>) -> Vec<String> {
    source_roots(root, project_name, &Path::is_file)
}

/// [`detect_source_roots`], with `is_file` telling which package markers are there.
fn source_roots(
    root: &Path,
    project_name: Option<&str>,
    is_file: &dyn Fn(&Path) -> bool,
) -> Vec<String> {
    let own_name = root.file_name().and_then(|n| n.to_str());
    let named = project_name
        .or(own_name)
        .filter(|name| root.join(name).join(name).is_dir());
    let mut roots: Vec<String> = Vec::new();
    for dir in ["src"].into_iter().chain(named).chain(["python"]) {
        let path = root.join(dir);
        if is_source_dir(&path, is_file)
            && holds_python(&path, is_file)
            && !roots.iter().any(|r| r == dir)
        {
            roots.push(dir.to_owned());
        }
    }
    roots
}

/// Whether a `.py` or `.pyi` file is below `dir`, a link to a directory not followed. ty also
/// searches the project root beside a detected `src`, so a `src/` of other sources (the Rust
/// crate of a mixed project, its Python package at the root) changes no import there, while
/// heki's src layout would make the root package development code
/// ([`crate::code_kind::code_kind`]).
fn holds_python(dir: &Path, is_file: &dyn Fn(&Path) -> bool) -> bool {
    (dir.read_dir().into_iter().flatten().flatten()).any(|entry| {
        let path = entry.path();
        match entry.file_type() {
            Ok(kind) if kind.is_dir() => holds_python(&path, is_file),
            _ => path.extension().is_some_and(|e| e == "py" || e == "pyi") && is_file(&path),
        }
    })
}

/// Module name of `rel`, a normalized path below a source root (or the project root):
/// `pkg/mod.py` -> `pkg.mod`, `pkg/__init__.py` -> `pkg` (package). Returns
/// `(module_name, is_package)`.
pub fn module_name_for_path(rel: &Path) -> Option<(String, bool)> {
    let mut parts: Vec<String> = Vec::new();
    for c in rel.components() {
        match c {
            Component::Normal(s) => parts.push(s.to_str()?.to_owned()),
            _ => return None,
        }
    }
    let file = parts.pop()?;
    let stem = file
        .strip_suffix(".py")
        .or_else(|| file.strip_suffix(".pyi"))?;
    let is_package = stem == "__init__";
    if !is_package {
        parts.push(stem.to_owned());
    }
    if parts.is_empty() {
        return None;
    }
    Some((parts.join("."), is_package))
}

/// The longest dotted prefix of `name` (itself included) that `is_module` accepts: the module a
/// dotted name resolves into, the rest of the name naming something in it.
pub fn module_prefix(name: &str, mut is_module: impl FnMut(&str) -> bool) -> Option<&str> {
    let mut end = name.len();
    loop {
        if is_module(&name[..end]) {
            return Some(&name[..end]);
        }
        end = name[..end].rfind('.')?;
    }
}

pub use heki_semantic::resolve_relative_module;

/// The module the star import `star` of the module `input` names (`from ._utils import *`).
fn star_import_module(input: &ModuleInput<'_>, star: &StarImport) -> Option<String> {
    resolve_relative_module(
        &input.module_name,
        input.is_package,
        star.level,
        star.module.as_deref(),
        input.root_is_package,
    )
}

/// Fully qualified symbol bound by one import.
fn import_target(imp: &ModuleImport, input: &ModuleInput<'_>) -> Option<String> {
    if !imp.is_from {
        // `import a.b.c` binds `a`; `import a.b.c as x` binds `a.b.c`.
        return Some(if imp.has_alias {
            imp.imported_name.clone()
        } else {
            imp.imported_name
                .split('.')
                .next()
                .unwrap_or(&imp.imported_name)
                .to_owned()
        });
    }
    let base = resolve_relative_module(
        &input.module_name,
        input.is_package,
        imp.level,
        imp.module.as_deref(),
        input.root_is_package,
    )?;
    Some(if base.is_empty() {
        imp.imported_name.clone()
    } else {
        format!("{base}.{}", imp.imported_name)
    })
}

// ------------------------------------------------------------------------------ declarations

/// What reading one attribute on a value of a class may run besides finding it
/// ([`ProjectDecls::attr_read`]), over the classes the value may be under R2.
#[derive(Debug, Default, Clone)]
pub struct AttrRead {
    /// Every class along the MRO is a project class or a plain base (`object`, `NamedTuple`,
    /// `Generic`): an external base may define anything.
    pub bases_known: bool,
    /// A project class along the MRO has the attribute as a member.
    pub declared: bool,
    /// A class has a metaclass other than `type` and `abc.ABCMeta`, which may install a
    /// descriptor.
    pub custom_metaclass: bool,
    /// A class defines `__getattribute__`, which runs on every read.
    pub getattribute: bool,
    /// A class defines `__getattr__`, which runs when the instance lacks the attribute.
    pub getattr: bool,
    /// The classes that bind the name (in the body or on `self`).
    pub binders: Vec<String>,
    /// The classes whose body binds the name to something that may run code when read on an
    /// instance (`ClassDecl::code_attrs`): a method, a property, a call.
    pub code_binders: Vec<String>,
    /// The classes outside the project, other than the one read on, that a class derives from
    /// and that may bind the name ([`unread_base`]): a mixin from a library before `dict` may
    /// replace `dict.get`, while `asyncio.Lock` is the implementation a project subclass of it
    /// inherits. Whether a standard-library one binds it is for its stubs to say
    /// ([`library_base_may_bind`]).
    pub unread_bases: Vec<String>,
}

/// What one class gives a key of a pydantic model's configuration.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ModelSetting {
    /// The class leaves the key to its bases.
    #[default]
    Unset,
    /// The class sets the key to this string.
    Literal(Box<str>),
    /// The class may set the key to a value heki does not read.
    Open,
}

impl ModelSetting {
    fn is_unset(&self) -> bool {
        *self == Self::Unset
    }
}

/// What a pydantic model's merged configuration gives one key ([`ProjectDecls::model_setting`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MergedSetting<'a> {
    /// No class along the MRO is one of the model bases: the class is no pydantic model.
    NotAModel,
    /// The value of the nearest class along the MRO that sets the key, `None` when none does
    /// (the library default).
    Set(Option<&'a str>),
    /// A class before the deciding one may set the key to a value heki does not read, or is a
    /// library class other than the model bases (`builtins.object` and `typing.Generic` set
    /// nothing).
    Open,
}

impl ClassDecl {
    /// Whether the body binds `model_config` or `Config`: a model's configuration, which may ask
    /// it to validate its fields' defaults (`validate_default`) or the values written to them
    /// (`validate_assignment`).
    fn configures_model(&self) -> bool {
        self.members.contains("model_config") || self.members.contains("Config")
    }

    /// Whether the class body binds `name` to any value (`ClassDecl::body_attrs`): reading the
    /// name on an instance finds this binding before any of a class later along the MRO.
    pub fn body_binds(&self, name: &str) -> bool {
        self.body_attrs
            .binary_search_by(|a| (**a).cmp(name))
            .is_ok()
    }

    /// A value the class body always binds (a mixin's `is_searchable = True`) prevents a later
    /// definition in the instance's MRO from running.
    pub fn binds_value(&self, name: &str) -> bool {
        self.value_attrs
            .binary_search_by(|a| (**a).cmp(name))
            .is_ok()
    }

    /// A live assignment or deletion can hide a method even in the class defining it.
    pub fn may_replace_method(&self, name: &str) -> bool {
        self.possible_replacements
            .binary_search_by(|a| (**a).cmp(name))
            .is_ok()
    }

    /// The methods the class body defines more than once, whose summary joins the facts of every
    /// definition: a fact of one that a later definition replaces describes no method an
    /// instance runs. A definition followed in its block by another one of the name (a
    /// `typing.overload` signature by the implementation, a property getter by its setter) is
    /// replaced on every path, unless a handler of the block can finish the body before the
    /// later one binds.
    pub fn names_defined_more_than_once(&self) -> impl Iterator<Item = &str> {
        self.bound_definitions.iter().map(|(name, _)| &**name)
    }

    /// [`Self::names_defined_more_than_once`]: the definitions of the method `name` that the
    /// class body may leave bound.
    pub fn bound_definitions(&self, name: &str) -> Option<&[Span]> {
        let at = (self.bound_definitions)
            .binary_search_by(|(n, _)| (**n).cmp(name))
            .ok()?;
        Some(&self.bound_definitions[at].1)
    }

    /// Which paths through the class body bind the method `name` its `def`s define.
    fn defined_on(&self, name: &str) -> DefinedOn {
        (self
            .unsure_definitions
            .binary_search_by(|(n, _)| (**n).cmp(name)))
        .map_or(DefinedOn::Every, |at| self.unsure_definitions[at].1)
    }

    /// Whether a branch always replaces at least one of the two later definitions.
    /// Reading the second from the first requires both to be visible on the same path.
    pub fn replaces_one_of(&self, first: &str, second: &str) -> bool {
        self.alternative_values.iter().any(|arms| {
            let bound =
                |arm: usize, name: &str| arms.0[arm].binary_search_by(|a| (**a).cmp(name)).is_ok();
            bound(0, first) && bound(1, second) || bound(1, first) && bound(0, second)
        })
    }

    /// What the class's methods store in `attr` (`ClassDecl::attr_stores`).
    pub fn stored(&self, attr: &str) -> Option<&AttrStore> {
        let i = self
            .attr_stores
            .binary_search_by(|(a, _)| (**a).cmp(attr))
            .ok()?;
        Some(&self.attr_stores[i].1)
    }

    /// The Priority 3 attribute types, sorted by attribute: the declared ones and those
    /// `__init__` or `__post_init__` establishes (both for a bare container annotation).
    pub fn typed_attrs(&self) -> Vec<(&str, &Ty)> {
        let established = self.attr_stores.iter().filter_map(|(a, s)| match s {
            AttrStore::Established(t) => Some((&**a, t)),
            AttrStore::Of(_) | AttrStore::Open => None,
        });
        let mut out: Vec<(&str, &Ty)> = self
            .attr_types
            .iter()
            .map(|(a, t)| (a.as_str(), t))
            .chain(established)
            .collect();
        out.sort_by_key(|(a, _)| *a);
        out
    }
}

impl AttrRead {
    /// Whether a read may run a hook of the project: `__getattribute__`, a metaclass heki does
    /// not know, and with `missing` (the instance may lack the attribute) `__getattr__`.
    pub fn runs_hook(&self, missing: bool) -> bool {
        self.getattribute || self.custom_metaclass || (missing && self.getattr)
    }
}

/// What the stores of a module's code bind one attribute of the instances of a class to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum AttrStore {
    /// `__init__` or `__post_init__` binds it through `self` to a value of known type, and
    /// every store binds a value of this type (Priority 3).
    Established(Ty),
    /// Every store binds a value of this type, and none of `__init__`'s does (`setUp`,
    /// `connect`). A read has this type only where it finds nothing before those methods run
    /// ([`ProjectDecls::found_before_stores`]), so it is no fact about every instance.
    Of(Ty),
    /// A store binds a value of unknown type, or values no tracked type covers.
    Open,
}

/// What a module's code stores into the globals of other project modules and into the
/// instances of their classes, through a receiver whose type the inference knows
/// (`cfg.client = v`, `setattr(cfg, "client", v)`, `vars(cfg)["client"] = v`,
/// `obj.client = v` with `obj: Helper`): the join of the values' types, `None` when one is
/// unknown or no tracked type covers them.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoresElsewhere {
    /// By the global's fqn.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub globals: BTreeMap<String, StoredElsewhere>,
    /// By the class's fqn, then the attribute.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub attrs: BTreeMap<String, BTreeMap<String, StoredElsewhere>>,
    /// The modules and classes, by fqn, it stores into or deletes from under a name heki cannot
    /// read (`setattr(cfg, name, v)`, `vars(obj).update(other)`, `delattr(obj, name)`).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub unnamed: BTreeSet<String>,
    /// The attributes, by name, it stores through a receiver heki types as no project class and
    /// no project module (`app.db = v` with `app` a parameter without an annotation, `C.db = v`
    /// on a class object), here or in its own module: such a store may bind the attribute of an
    /// instance of any class ([`ProjectDecls::held_attr`]).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub untyped_attrs: BTreeSet<String>,
    /// Those of them it stores through a global of a project module, by the global's fqn
    /// (`api.service.fetch = fake`, `setattr(service, "fetch", fake)` after
    /// `from api import service`): what a global holds is decided after the stores, so the
    /// classes of the instances it holds are found once every module's types are known
    /// ([`ProjectDecls::file_stores_through_globals`]).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub through_globals: BTreeMap<String, BTreeSet<String>>,
    /// Those of them it stores past the `__setattr__` of the instance's class
    /// (`object.__setattr__(obj, "db", v)`, `vars(obj)["db"] = v`), which a frozen dataclass
    /// does not reject ([`ProjectDecls::field_holds_given`]).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub untyped_past_guard: BTreeSet<String>,
    /// It stores or deletes under a name heki cannot read through a receiver heki types as no
    /// project class and no project module (`setattr(obj, name, v)`, `delattr(obj, name)` with
    /// `obj` a parameter without an annotation): such a store may bind any attribute of an
    /// instance of any class
    /// ([`ProjectDecls::held_attr`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub untyped_unnamed: bool,
    /// One such store under a name heki cannot read gets past the `__setattr__` of the
    /// instance's class (`object.__setattr__(obj, name, v)`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub untyped_unnamed_past_guard: bool,
    /// The attributes, by name, it deletes through a receiver heki types as no project class
    /// and no project module (`del app.db` with `app` a parameter without an annotation): a
    /// read of the attribute on an instance of any class may then find what the class binds
    /// ([`ProjectDecls::class_binding`]).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub untyped_deleted: BTreeSet<String>,
    /// The attributes, by the fqn of the class, it deletes by name through a receiver heki
    /// types as a project class, of its own module too (`del self.conn`,
    /// `self.__dict__.pop("conn", None)`, `delattr(other, "conn")` with `other: Pool`), whatever
    /// the classes bind at class level: an instance may lack them afterwards
    /// ([`ProjectDecls::held_once_built`]).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub deleted_attrs: BTreeMap<String, BTreeSet<String>>,
    /// The names it stores by name through a value that may be any module (`m.stdout = x`,
    /// `setattr(m, "modules", x)` with `m` a `types.ModuleType` or `sys.modules[name]`): a
    /// global of a module heki does not name, which may rebind that variable of a module outside
    /// the project ([`ProjectDecls::followed_module_variable`]). Such a value is no instance of a
    /// project class but of a project subclass of `types.ModuleType`, whose attributes the
    /// store files as a store through an instance of the class, so class attribute facts do not
    /// read these. A store under a name heki cannot read through such a value is not kept: no
    /// real code rebinds a library module's variable so.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub any_module_globals: BTreeSet<String>,
    /// The names it stores under, here or in its own module, through a receiver that may be a
    /// class object: one heki does not establish as an instance (`Child.__setattr__ = hook`,
    /// `setattr(cls, "__setattr__", hook)` in a class method, `target.__setattr__ = hook` with
    /// `target` a parameter without an annotation). Such a store may bind what Python looks up on
    /// the instances of a class ([`ProjectDecls::bound_after_body`]); one through an instance does
    /// not, as Python looks special methods up on the type. A store under a name of unknown value
    /// is not listed (R1: a special method is installed under its own name).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub on_classes: BTreeSet<StoredName>,
    /// The project classes, by fqn, whose class object it stores into or deletes from under a
    /// name heki cannot read, here or in its own module (`setattr(Stream, name, v)`,
    /// `setattr(cls, key, v)` in a class method): such a store may bind any attribute the class
    /// object holds ([`ProjectDecls::bound_on_class`]).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub unnamed_on_classes: BTreeSet<String>,
    /// The globals of other project modules, by fqn, whose object it hands to code that may
    /// change it without changing it itself (`register(ROWS)`, `holder.rows = ROWS`,
    /// `return ROWS` after `from pkg.facts import ROWS`): the table such a global holds is
    /// fixed no longer ([`ProjectDecls::table`]), while its
    /// type is left as its own module's stores decide it.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub handed_on: BTreeSet<String>,
    /// Where it binds a special method under a constant name, or an attribute hook
    /// ([`ATTR_HOOKS`]) under a name built at run time, through a receiver that may be a class
    /// object, here or in its own module: the hook stores are the places
    /// `heki_rules::attr_hook_notes` lists. The decisions read [`Self::on_classes`] and the
    /// stores filed under the classes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hook_sites: Vec<HookSite>,
    /// The project classes, by fqn, its calls hand as class objects to a parameter of a project
    /// function, with the function's fqn and the parameter's position: a hook the function
    /// stores through that parameter ([`HookSite::through_param`]) binds on those classes.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub handed_classes: BTreeSet<(String, u8, String)>,
    /// The project classes, by fqn, whose instances its code may give a state the catalog rows
    /// of their library base do not describe, which heki does not read: it constructs one
    /// passing an argument a case of the library constructor's row tests to pick the state
    /// (`Offline(transport=...)` of a subclass of `httpx.Client`), or unpacking arguments that
    /// may, or calls a catalog method setting the state on one
    /// (`heki_kb::EcosystemEntry::sets_receiver_state`: `session.mount(prefix, adapter)`).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub state_set_on: BTreeSet<String>,
}

/// The names of the special methods a store on an instance runs
/// ([`ProjectDecls::attr_write_hook`]).
pub const ATTR_HOOKS: [&str; 2] = ["__setattr__", "__delattr__"];

/// A store binding a special method after a class body ([`StoresElsewhere::hook_sites`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HookSite {
    /// The special method's name (`__setattr__`, `__exit__`).
    pub name: String,
    /// The byte offset of the store in its module.
    pub start: u32,
    /// The project classes, by fqn, the receiver is the class object of or of a subclass of;
    /// empty when it may be any class (a parameter).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub classes: Vec<String>,
    /// The function, by fqn, and the position of its own parameter the receiver is, when
    /// `classes` is empty: the classes a class decorator naming the function or a call of it
    /// hands to that parameter take the method ([`StoresElsewhere::handed_classes`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub through_param: Option<(String, u8)>,
}

/// A name a store binds ([`StoresElsewhere::on_classes`]), as far as heki reads it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum StoredName {
    /// The one a string constant gives.
    Named(String),
    /// One built at run time that starts with `head` and ends with `tail`, which do not overlap
    /// and are not both empty (`stores::AttrName::Built`).
    Built { head: String, tail: String },
}

/// What may run code on a store into an instance's attribute
/// ([`ProjectDecls::attr_write_hook`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteHook {
    /// The class binds it: a property, `__setattr__` or `__delattr__` along its MRO, in a body
    /// or stored on one of those classes after it, or a metaclass.
    OnClass,
    /// Only a store binding `__setattr__` or `__delattr__` on other classes, or through a
    /// receiver that may be any class object (`target.__setattr__ = hook` with `target` a
    /// parameter), may bind them: the class is not shown to be free of them.
    Open,
}

/// A field of an option left out when `None` and present otherwise: present, it is `Some`,
/// also when its value reads as `None` (`Some(None)` is written as nil, which an option alone
/// reads back as `None`).
fn present<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(deserializer).map(Some)
}

/// What a module's stores bind one name of another module to.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredElsewhere {
    /// The join of the values' types, `Some(None)` when one is unknown or no tracked type covers
    /// them; `None` when every store rebinds the name in place or copies it ([`Self::copied`]).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub ty: Option<Option<Ty>>,
    /// A store rebinds the name to what an in-place operator gives on its own value
    /// (`obj.items += [x]`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub in_place: bool,
    /// What the module's code changing the object the name holds in place adds to it
    /// (`cfg.HANDLERS[kind] = run`, `obj.items.append(x)`): its items join what they add.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changed: Option<Added>,
    /// A store binds a value that may be `None`, which `ty` leaves out: also a store of `None`
    /// alone is one into the name ([`ProjectDecls::held_attr`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub none: bool,
    /// The code deletes the name (`del obj.client`, `delattr(obj, "client")`,
    /// `del vars(obj)["client"]`): a read after it finds what the class holds, or raises, so a
    /// deletion alone is one into the name too, binding no type.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub deleted: bool,
    /// A store gets past the `__setattr__` of the instance's class
    /// (`object.__setattr__(obj, "client", v)`, `vars(obj)["client"] = v`), which a frozen
    /// dataclass does not reject ([`ProjectDecls::field_holds_given`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub past_guard: bool,
    /// A store binds the name to its value on another instance of the class
    /// (`second.client = first.client`), which adds no type to what the stores give.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub copied: bool,
}

impl StoredElsewhere {
    /// Whether a store binds the name to an object: what a change in place alone leaves is the
    /// object the name held.
    pub(crate) fn binds(&self) -> bool {
        self.ty.is_some() || self.in_place || self.none || self.copied
    }
}

/// A module's global and attribute types decided without what reading them gives, where they
/// differ from [`ModuleDecls::global_types`] and [`ClassDecl::attr_stores`]. The fallback of a
/// name holds once another module stores into a name its stores read, directly or through the
/// stores of the names they read ([`Self::dependencies`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoreFallbacks {
    /// By global: its type, `None` for none.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub globals: BTreeMap<String, Option<Ty>>,
    /// By class qualname, then attribute.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub attrs: BTreeMap<String, BTreeMap<String, AttrStore>>,
    /// The classes that store attributes heki cannot name, once another module stores into
    /// the module.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub any_attr: BTreeSet<String>,
    /// Each function whose stores read names being decided, once: what it stores and reads.
    #[serde(default, skip_serializing_if = "<[_]>::is_empty")]
    pub dependencies: Box<[StoreDependency]>,
}

/// The names of a module one function stores into, and those of the names being decided it
/// reads (sorted).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoreDependency {
    pub stores: Box<[StoreTarget]>,
    pub reads: Box<[StoreTarget]>,
}

/// A global of a module, or an attribute of the instances of one of its classes (by
/// qualname), whose type the module's stores decide.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum StoreTarget {
    Global(String),
    Attr(String, String),
}

/// A class's own `__init__` that uses the instance only as the object of attribute stores (none
/// of `__dict__` or `__class__`) and as `super()` for a call of the next `__init__` along the
/// MRO handed nothing that may hold the instance (`init_containers`). Whether the stores run
/// code depends on the class constructed ([`ProjectDecls::constructor`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlainInit {
    /// The attributes it stores through the instance, sorted, each once.
    pub stores: Box<[Box<str>]>,
    /// It calls `super().__init__(...)`.
    pub calls_next: bool,
    /// The attributes it binds to a builtin container it makes there, with the container's
    /// kind, sorted: when it returns, the attribute holds that container and nothing else does.
    pub containers: Box<[(Box<str>, ContainerKind)]>,
    /// The global names it reads as builtins, since its module binds them no other way
    /// (`super`, the container classes it calls), sorted: a star import may still bind one.
    #[serde(default, skip_serializing_if = "<[_]>::is_empty")]
    pub builtins: Box<[Box<str>]>,
}

/// What a construction of a project class keeps of the instance it makes
/// ([`ProjectDecls::constructor`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Constructor<'d> {
    /// Nothing beyond stores into the instance's own attributes: the object is new when the
    /// call returns. `containers`: the builtin containers it holds by attribute that the call
    /// made and nothing else holds ([`PlainInit::containers`]).
    KeepsNothing {
        containers: &'d [(Box<str>, ContainerKind)],
    },
    /// The `__init__` the call runs uses the instance otherwise: the call hands the instance to
    /// that `__init__`'s first parameter, which keeps it when the `__init__` keeps that
    /// parameter (`EffectSummary::retains_params`).
    HandsToInit,
    /// The call may give an object something else holds, or heki cannot tell what it runs.
    Unknown,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClassDecl {
    /// Base classes, resolved within the defining module (canonicalized on lookup), each the
    /// value its class statement passes, named where the statement runs: a module-level name
    /// (an import, a class, a module alias, an attribute of a module) through the module's
    /// names, and in a function or a class body also a local alias of one or an import there.
    /// A base heki names no class for (a parameter, a local, a closure cell, a class-body name
    /// bound to anything else, an expression, a module variable) is an unknown base
    /// ([`is_unknown_base`]); a name the module does not bind (a builtin heki does not list) is
    /// left out.
    pub bases: Vec<String>,
    /// The bases of the module's other `class` statements of the qualname that name other bases
    /// than the last one (`if sys.platform == "linux": class Busy(Retry)`, else `class
    /// Busy(Exception)`), each statement's as [`Self::bases`] holds them: the class is the one
    /// the statement the module ran made ([`ProjectDecls::other_bases`]). A statement before one
    /// the module body runs on every path is none of them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub other_bases: Vec<Vec<String>>,
    /// The declared instance attribute types, `attr -> type`: annotations in the class body or
    /// on `self` in a method, which type every store of the attribute. A bare container
    /// annotation (`list`, `dict`) types only the class: the stores give the items
    /// ([`Self::attr_stores`], [`ProjectDecls::member_type`]).
    pub attr_types: BTreeMap<String, Ty>,
    /// The attributes annotated with one of the class's type parameters (`obj: T` in `class
    /// Site(Generic[T])` or `class Site[T]:`), sorted, each with the parameter's position: an
    /// instance an annotation gives arguments (`Site[Schema]`, [`Args::TypeArgs`]) holds the
    /// argument there ([`ProjectDecls::type_argument`]). Only classes of the module body.
    #[serde(default, skip_serializing_if = "<[_]>::is_empty")]
    pub param_attrs: Box<[(Box<str>, u8)]>,
    /// The first base that subscripts a generic container class with types (`class
    /// Imports(defaultdict[str, set[str]])`), as the annotation of its text reads: an instance
    /// of that class with the arguments, which type the items the instances hold
    /// ([`ProjectDecls::library_view`]). Only classes of the module body, and none for a class
    /// the module body makes with other arguments on another path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub container_base: Option<Box<crate::types::Obj>>,
    /// What the module's code stores in the attributes of the class's instances it does not
    /// annotate or annotates with a bare container class (`list`), through `self` or another
    /// receiver of the class, sorted by attribute
    /// (`stores::record`). [`ProjectDecls::member_type`] reads a store of `__init__` or
    /// `__post_init__` ([`AttrStore::Established`]) and one of any other method
    /// ([`AttrStore::Of`]) to resolve a call through the attribute. A slice rather than a map:
    /// most classes store a few, and a map's first node would hold room for eleven.
    #[serde(default, skip_serializing_if = "<[_]>::is_empty")]
    pub attr_stores: Box<[(Box<str>, AttrStore)]>,
    /// The module's code stores or deletes an attribute of an instance heki cannot name
    /// (`setattr(self, name, v)`, `self.__dict__.update(other)`, `delattr(self, name)`): any
    /// attribute may hold any value.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stores_any_attr: bool,
    /// One of those stores may add an attribute an instance did not have: its name is no key of
    /// the namespace of an instance of the class or a subclass (a copy,
    /// `self.__dict__.update(other.__dict__)`) and no field they declare
    /// ([`ProjectDecls::keys_exist_in`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub adds_unnamed_attrs: bool,
    /// The attributes the module's code rebinds to what an in-place operator gives on their own
    /// value (`self.items += [x]`), sorted: such a store binds the object it read when the
    /// attribute holds a value the operator changes in place ([`ProjectDecls::join_family`]).
    #[serde(default, skip_serializing_if = "<[_]>::is_empty")]
    pub in_place_attrs: Box<[Box<str>]>,
    /// The attributes the module's code may bind otherwise than to an instance through `self`
    /// in a method of the class, sorted: a store or a deletion through another receiver of the
    /// class (another instance, `cls()` in a class method, a parameter annotated with the
    /// class), a store of a value that may be `None`, or an annotation of the class that allows
    /// `None`. Their value
    /// is no class the class's own methods alone decide ([`ProjectDecls::held_attr`]).
    #[serde(default, skip_serializing_if = "<[_]>::is_empty")]
    pub unowned_attrs: Box<[Box<str>]>,
    /// The attributes the module's code stores in the class's instances that the class declares
    /// a type for, sorted, which `attr_stores` leaves to the declaration (`Callable[...]`, a
    /// class, `tuple[str, ...]`): through `self` or another receiver of the class, also through
    /// `object.__setattr__` ([`ProjectDecls::field_holds_given`], [`ProjectDecls::held_len`]).
    #[serde(default, skip_serializing_if = "<[_]>::is_empty")]
    pub annotated_stores: Box<[Box<str>]>,
    /// The only stores heki cannot name are those `__setstate__` makes from its state, which
    /// restore what an instance held when pickle or copy took the state
    /// ([`ProjectDecls::restores_hold`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub restores_state: bool,
    /// What the class's own `__setstate__` gives its instance ([`RestoreStores`]), when it
    /// defines one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restore_stores: Option<Box<RestoreStores>>,
    /// `@dataclass(frozen=True)` / `@dataclasses.dataclass(frozen=True)` (on every branch of a
    /// conditional decorator), or a `NamedTuple`: the class promises immutable instances
    /// (`MUT108`). Classes a PEP 681 `dataclass_transform(frozen_default=True)` builds are
    /// frozen too, and the subclasses of a frozen class keep the promise for its fields: both
    /// are resolved across modules (`ProjectDecls::readonly_attr`).
    pub is_frozen: bool,
    /// The class-body names that hold a container, the fields of a frozen class: annotated with
    /// a container type (`list`, `dict`, `set`, `Sequence`, `Mapping`, ... after `Optional` /
    /// `Annotated` / `Final`), other than `ClassVar` / `InitVar` and `field(compare=False)`
    /// fields (state outside the value, such as a cache). Attributes a frozen class sets
    /// otherwise (`object.__setattr__(self, "_cache", {})`) are no fields.
    pub container_fields: BTreeSet<String>,
    /// Attributes holding a container whose binding is read-only: class-body `ReadOnly[...]`
    /// names (PEP 705, `TypedDict` keys included), `Final[...]` fields of a dataclass or
    /// `NamedTuple`, and instance attributes annotated `self.x: Final[...]` in `__init__`, each
    /// with a container type inside (`MUT108`). Class variables and class-level constants of
    /// other classes are not.
    pub readonly_attrs: BTreeSet<String>,
    /// The class's decorators: a decorator function carrying a `dataclass_transform` builds the
    /// class.
    pub decorators: Vec<ClassDecorator>,
    /// The resolved `metaclass=` of the class statement.
    pub metaclass: Option<String>,
    /// The class statement names a metaclass other than `type` and `abc.ABCMeta`, also one heki
    /// cannot resolve, or has a base heki names no class for ([`is_unknown_base`]) or unpacks
    /// a mapping of keywords whose keys heki does not know (`**options`), whose metaclass is
    /// unknown ([`ProjectDecls::has_custom_metaclass`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub custom_metaclass: bool,
    /// The class statement unpacks a mapping of keywords (`**options`), which may pass any.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unpacks_keywords: bool,
    /// The `frozen=` keyword of the class statement (`class C(Base, frozen=False)`).
    pub frozen_keyword: Option<bool>,
    /// The `kw_only=` keyword of the class statement (`class C(Base, kw_only=True)`).
    #[serde(default, skip_serializing_if = "PassedFlag::is_absent")]
    pub kw_only_keyword: PassedFlag,
    /// The `init=` keyword of the class statement (`class C(Base, init=False)`): a class a base or
    /// metaclass transform builds keeps the constructor it inherits when it is `False` (PEP 681).
    #[serde(default, skip_serializing_if = "PassedFlag::is_absent")]
    pub init_keyword: PassedFlag,
    /// The class statement passes a keyword other than `metaclass=`, or unpacks a mapping of
    /// them (`class M(BaseModel, validate_assignment=True)`): a configuration of what a base or
    /// the metaclass makes of the class ([`ProjectDecls::attr_write_stores_value`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub passes_keywords: bool,
    /// What the class gives pydantic's `regex_engine` setting ([`model_setting`]).
    #[serde(default, skip_serializing_if = "ModelSetting::is_unset")]
    pub regex_engine: ModelSetting,
    /// What the class gives pydantic's `frozen` setting ([`model_setting`]): a frozen model
    /// refuses a store into its fields ([`ProjectDecls::held_len`]).
    #[serde(default, skip_serializing_if = "ModelSetting::is_unset")]
    pub model_frozen: ModelSetting,
    /// The `closed=` keyword of the class statement (PEP 728): `Some(true)` only for the literal
    /// `True`; any other value, one heki cannot read included, is `Some(false)`. Without
    /// `closed=`, `extra_items=Never` (or `NoReturn`), which PEP 728 makes the same, is
    /// `Some(true)`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub closed_keyword: Option<bool>,
    /// The class statement passes a keyword other than `metaclass=`, `closed=`, `total=`, and
    /// `extra_items=Never` (`extra_items=` of another type, an unpacked mapping): a `TypedDict`
    /// it builds may hold other keys.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub opens_typed_dict_keys: bool,
    /// `@dataclass_transform(...)` on this class (as a base class or metaclass of the classes it
    /// builds).
    pub transform: Option<Transform>,
    /// `@dataclass` / `@dataclasses.dataclass` on the class: its class-body annotations declare
    /// instance fields ([`ProjectDecls::field_defaults`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dataclass: Option<Dataclass>,
    /// The fields the constructor a `NamedTuple`, a `@dataclass`, or a `dataclass_transform`
    /// generates for the class binds, its own in order ([`ProjectDecls::constructor_fields`]):
    /// what an instance it makes holds in them. Boxed: most classes have none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub init_fields: Option<Box<InitFields>>,
    /// The attributes the class's own `__init__` binds to one of its parameters as passed
    /// (`self._hook = hook`), each with the parameter's position (the receiver counted), sorted:
    /// no other store through `self` in `__init__` binds them
    /// ([`ProjectDecls::constructed_value`]).
    #[serde(default, skip_serializing_if = "<[_]>::is_empty")]
    pub init_params: Box<[(Box<str>, u8)]>,
    /// The attributes of [`Self::init_params`] that no other code of the module stores, through
    /// any receiver or name (`ProjectDecls::init_holds_given`), sorted.
    #[serde(default, skip_serializing_if = "<[_]>::is_empty")]
    pub init_alone: Box<[Box<str>]>,
    /// What the class's own body and methods store in its attributes (`attr = [...]` in the
    /// body, `self.attr = ...` in a method): `Some` when every store is a small display that
    /// none of them grows (`heki_ir::FnIndex::stored_display`), `None` when an attribute is
    /// stored anything else, deleted, or grown through `self` (`OPT112` / `OPT113` read the
    /// attributes of a class family through [`ProjectDecls::small_attr`]).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub attr_displays: BTreeMap<String, Option<SmallDisplay>>,
    /// The attributes whose length a pydantic `Field(max_length=N)` the class body binds caps
    /// (`tags: list[str] = Field(max_length=3)`), each with `N` (`CheckedLen::Unread` when heki
    /// does not read it) and whether the field has a default pydantic does not validate
    /// ([`heki_ast::unchecked_default`]), sorted: what constructing a pydantic model validates
    /// ([`ProjectDecls::validated_len`]).
    #[serde(default, skip_serializing_if = "<[_]>::is_empty")]
    pub field_len_caps: Box<[(Box<str>, CheckedLen, bool)]>,
    /// The attributes whose length the class's own `__post_init__` caps through `self` at every
    /// return (`if len(self.nodes) > 3: raise`, `heki_ir::FnIndex::attr_len_caps_at_returns`),
    /// each with the cap, sorted ([`ProjectDecls::validated_len`]).
    #[serde(default, skip_serializing_if = "<[_]>::is_empty")]
    pub init_len_caps: Box<[(Box<str>, CheckedLen)]>,
    /// What the class statement gives construction ([`InitStep`]); `None` when construction
    /// passes on to the next class along the MRO (no `__init__` of its own and no decorator
    /// other than a stdlib one that adds none).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub init_step: Option<Box<InitStep>>,
    /// What the class's own body and methods store in its attributes (`attr = v` in the body,
    /// `self.attr = v` in a method), for the attributes one store of which is a queue (a
    /// construction of a catalogued queue class, or a parameter annotated with one) or, for a
    /// name the module reads as a queue's `maxsize`, an integer constant: the join of every store
    /// (`crate::capacity`). An attribute the class defines without an entry has an unknown
    /// capacity ([`ProjectDecls::attr_capacity`]).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub attr_capacities: BTreeMap<String, CapacityOf>,
    /// What the class's own `__init__` does with the instance when all it does is store
    /// attributes on it and call the next `__init__` along the MRO ([`PlainInit`]); `None` for
    /// any other `__init__`, and without one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plain_init: Option<Box<PlainInit>>,
    /// The names the class defines: class-body names (methods, annotations, assignments) and
    /// the attributes its methods set or annotate on `self` (structural typing, `Protocol`).
    pub members: BTreeSet<String>,
    /// The class-body names bound to a `property` (`@property`, `@x.setter`, `@x.deleter`,
    /// `x = property(...)`): storing or deleting the attribute on an instance runs the
    /// property's setter or deleter, or raises without one, instead of changing the instance's
    /// own attribute ([`ProjectDecls::attr_write_runs_code`]).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub properties: BTreeSet<String>,
    /// The `@property` getters whose return annotation is a container type, as for
    /// `container_fields`, with the access the type promises: reading the attribute gives a
    /// container, which a type checker stops changing in place when the type is read-only
    /// (`Sequence`, `Mapping`, `AbstractSet`) (`MUT120`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub container_properties: BTreeMap<String, ParamAccess>,
    /// Every name the class defines (`members`), at least one, is a property without a setter
    /// or deleter: a `properties` name whose getter is a `FunctionDecl::is_property`
    /// ([`ProjectDecls::is_readonly_view`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub only_getters: bool,
    /// The attributes its module stores on the class object or deletes outside the class body
    /// (`Keys.KEY = "x"`, `cls.KEY = "x"`, [`class_attrs_rebound`]): the class's own value of
    /// the name from then on, which no string constant of the class or its bases fixes.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub rebound_attrs: BTreeSet<String>,
    /// The names bound by the namespaces of the stores in its methods that give the receiver a
    /// new subclass of its own class (`self.__class__ = type(name, (type(self),), {})`,
    /// [`own_class_swap`]), `__class__` included: empty when there is none. Such a subclass
    /// binds nothing else ([`ProjectDecls::swap_rebinds`]).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub own_class_swaps: BTreeSet<String>,
    /// The methods of its body named in some catalog class's `effect_methods` that call the
    /// next definition along the MRO (`super().save(...)`) on every path to a return, each the
    /// only binding of its name in the body (`chained_methods`).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub chains_to_next: BTreeSet<String>,
    /// The methods of its body that may call the next definition of their name along the MRO of
    /// the instance (`super().m(...)`, `super(Owner, obj).m(...)`) on some path
    /// (`chained_methods`). An instance running such a method may run the next definition too,
    /// whichever class its own MRO puts after this one (a mixin's `super()`).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub may_chain_to_next: BTreeSet<String>,
    /// The class-body names bound to something other than a constant, a display, or a field
    /// specifier (`dataclasses.field(...)`, `attrs.field(...)`): methods, properties, and any
    /// call, which may make a descriptor. Reading such a name on an instance may run code.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub code_attrs: BTreeSet<String>,
    /// The names the class body binds, to any value (an assignment, a `def`, a nested class,
    /// an import; not an annotation without a value), sorted: what reading the name on an
    /// instance whose own attribute is deleted finds ([`ProjectDecls::class_binding`]).
    #[serde(default, skip_serializing_if = "<[_]>::is_empty")]
    pub body_attrs: Box<[Box<str>]>,
    /// The sorted subset of `body_attrs` bound on every normal exit from the class body and
    /// absent from `code_attrs`. Reading such an attribute finds a constant, a display, or a
    /// literal field default before any later definition in the MRO ([`ClassDecl::binds_value`]).
    #[serde(default, skip_serializing_if = "<[_]>::is_empty")]
    pub value_attrs: Box<[Box<str>]>,
    /// Sorted names that a reachable assignment or deletion can hide, even if
    /// the class also defines a method under that name.
    #[serde(default, skip_serializing_if = "<[_]>::is_empty")]
    pub possible_replacements: Box<[Box<str>]>,
    /// Sorted by name, for each method the class body defines more than once on live paths: the
    /// spans of the definitions the name may be bound to when the body finishes
    /// ([`ClassDecl::bound_definitions`]).
    #[serde(default, skip_serializing_if = "<[_]>::is_empty")]
    bound_definitions: BoundDefinitions,
    /// Sorted by name, the methods whose `def`s some path through the class body passes none of
    /// ([`ClassDecl::defined_on`]).
    #[serde(default, skip_serializing_if = "<[_]>::is_empty")]
    unsure_definitions: Box<[(Box<str>, DefinedOn)]>,
    /// Each normal exit binds all the names in at least one arm of each branch.
    #[serde(default, skip_serializing_if = "<[_]>::is_empty")]
    alternative_values: Box<[AlternativeValues]>,
    /// The names the class body annotates `ClassVar` (also through an alias, bare, or inside
    /// `Annotated`), sorted: attributes of the class that no instance sets
    /// ([`ProjectDecls::is_class_var`]).
    #[serde(default, skip_serializing_if = "<[_]>::is_empty")]
    pub class_vars: Box<[Box<str>]>,
    /// The builtin classes of what the class body binds its names to, sorted, each once, when
    /// every binding is a constant or a display (`A = "x"`, `B = A`, `C = (1, 2)`): each name
    /// other than a function it defines (none decorated `member`) and its `__dunder__` and
    /// `_sunder_` names, in a body that hands its namespace to no other code (`vars()`,
    /// `exec`). Empty otherwise: what the members of an enumeration that mixes in no data type
    /// hold as their `value` ([`ProjectDecls::enum_value_class`]).
    #[serde(default, skip_serializing_if = "<[_]>::is_empty")]
    pub body_value_kinds: Box<[BuiltinKind]>,
    /// The attributes the class's own code binds to a module-level name that may be an
    /// `object()` sentinel: one of its module's [`ModuleDecls::object_sentinels`], or a name an
    /// import binds, whose module decides ([`ProjectDecls::held_sentinels`]).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub named_attrs: BTreeMap<String, NamedAttr>,
}

/// What the code of a class binds one attribute to among the module-level names
/// ([`ClassDecl::named_attrs`]), each name by the fqn its module gives it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NamedAttr {
    /// The class body binds the attribute last to this name on every path through it
    /// (`attr = NAME`, `attr: T = NAME`, and `attr: T = field(default=NAME)` in a stdlib
    /// dataclass; a binding every path runs replaces the ones before it): the class attribute.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    /// The class body binds it to `staticmethod(NAME)` (`body` names `NAME`): reading the
    /// attribute on an instance gives the object `NAME` names, never a bound method.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub body_static: bool,
    /// The class body binds the attribute last to different objects on different paths
    /// (`def fetch(...)`, then `if flag: fetch = _quiet`): the names among them, each with
    /// whether `staticmethod` wraps it. `body` is then `None`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub body_paths: Vec<(String, bool)>,
    /// With `body_paths`: the class's own `def` or `class` statement of the attribute is what it
    /// holds on the other paths.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub body_defined: bool,
    /// The class body binds the attribute last, on every path, to a `functools.partial` object
    /// of a name that holds keywords only (`copy = partial(copy_field, deep=False)`, also
    /// wrapped in `staticmethod`): `body` is then `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body_partial: Option<Box<PartialAttr>>,
    /// The class body binds the attribute last, on every path, to what a call of this name gives
    /// (`objects = StreamManager()`): `body` is then `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body_call: Option<String>,
    /// The getter object that call makes, when `body_call` is `operator.attrgetter` or
    /// `operator.itemgetter` called with constants (`KEY = attrgetter("name")`). Neither is a
    /// descriptor: the class and its instances read the object itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body_getter: Option<Box<Getter>>,
    /// The class body binds the attribute last, on every path, to another method it defines
    /// (`flush = close`), by the method's qualname, and annotates no field of the name: `body` is
    /// then `None` ([`ProjectDecls::own_binding`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body_method: Option<String>,
    /// The class body binds the attribute last, on every path, to what reading an attribute of a
    /// class its module defines and binds once gives (`fetch = Client.fetch`), by the class's
    /// qualname and the attribute, and annotates no field of the name: `body` is then `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body_member: Option<(String, String)>,
    /// The class body annotates the attribute outside `ClassVar` and `InitVar`: a field, where
    /// a base the project does not define may build an `__init__` that stores the default.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub annotated: bool,
    /// The annotation names `validate_default` (`Annotated[T, Field(validate_default=True)]`):
    /// a library may store what validating the default returns instead of the default.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub validates_default: bool,
    /// The names an instance holds in the attribute from the class's own code: the default of a
    /// field that the `__init__` a stdlib `@dataclass` generates stores (`init` left on, no
    /// `__init__` in the class body), and the names its methods store with `self.attr = NAME`.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub held: BTreeSet<String>,
}

/// What reading an attribute on an instance finds once the instance's own attribute is
/// deleted ([`ProjectDecls::class_binding`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ClassBinding {
    /// No class binds the name: the read raises.
    None,
    /// The objects the class-level binding holds, by fqn.
    Objects(BTreeSet<Box<str>>),
    /// A binding of objects heki does not name, or one heki may not see.
    Unknown,
}

/// A `functools.partial` object a class body binds an attribute to ([`NamedAttr::body_partial`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PartialAttr {
    /// The name of the callable it holds, by the fqn its module gives it.
    pub callable: String,
    /// The keywords it holds, which a call through it passes.
    #[serde(default, skip_serializing_if = "HeldKeywords::is_empty")]
    pub keywords: HeldKeywords,
    /// `staticmethod` wraps it: reading it on an instance gives the object itself. A plain
    /// `functools.partial` read on an instance binds the instance from Python 3.14 on (a method
    /// descriptor), and gives the object itself before.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_static: bool,
}

impl PartialAttr {
    /// What the object holds for its callable: keywords or nothing.
    pub(crate) fn held(&self) -> Held {
        match self.keywords.is_empty() {
            true => Held::Nothing,
            false => Held::Keywords,
        }
    }
}

/// What reading a class attribute finds when its class body binds it to module-level names
/// ([`ProjectDecls::class_aliases`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ClassAlias<'d> {
    /// The names it may hold, each with whether `staticmethod` wraps it.
    pub names: Vec<(&'d str, bool)>,
    /// On the other paths it holds what the class's own `def` of it makes: that function, by
    /// fqn.
    pub defined: Option<String>,
    /// It holds this `functools.partial` object of a name instead (`names` is empty).
    pub partial: Option<&'d PartialAttr>,
    /// It holds this getter object instead (`names` is empty).
    pub getter: Option<&'d Getter>,
}

/// An `object()` sentinel an instance of a class may hold in an attribute
/// ([`ProjectDecls::held_sentinels`]).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct HeldSentinel {
    pub attr: String,
    /// The sentinel's canonical fqn.
    pub sentinel: String,
    /// The class's code stores it on the instance itself; otherwise the class only declares it
    /// as the default of a field that a base heki does not know may store.
    pub stored: bool,
}

/// What `copy.deepcopy` or `copy.copy` makes of a value of a class ([`ProjectDecls::copy_of`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopyMade {
    /// A new instance whose attributes hold the original's values, deep copies of them for
    /// `copy.deepcopy` (a new object for an `object()` sentinel), for every class the value may
    /// be.
    Attributes,
    /// A new shallow copy of a builtin subclass. Rebuilding the builtin's contents
    /// gives no guarantee about the values of the subclass's fields.
    Instance,
    /// A copy hook along the class's own MRO, or a `copyreg` registration of the class, makes
    /// the copy, and may keep any value.
    Hooked,
    /// Heki cannot tell for some class the value may be: a hook in a subclass or a mixin, a
    /// base outside the project the catalog does not describe, a metaclass, or a `__getattr__`
    /// / `__getattribute__` that the copy may ask for its hook.
    Open,
}

/// What `@dataclass` makes of the class attributes of a class's fields ([`ClassDecl::dataclass`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Dataclass {
    /// Each field's default stays the class attribute.
    Defaults,
    /// `slots=True`: a slot descriptor replaces the class attribute of every field, the class's
    /// own and those of its dataclass bases.
    Slots,
}

/// The class each parameter of a lambda takes where the lambda is passed to a parameter
/// annotated `Callable[[A, B], R]`, by position, as the annotation's module resolves them
/// (`None`: that position names no type).
pub type CallableClasses = Box<[Option<Ty>]>;

/// What a [`CallableAnnotation`] annotates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum CallableSite {
    /// A parameter of a function, by its name.
    Parameter,
    /// A field a class's generated constructor binds ([`InitField`]), by its name.
    Field,
}

/// The classes a `Callable[[A, B], R]` annotation of the module gives the parameters of a lambda
/// passed for the parameter or field `name` of the function or class `owner` (a qualname).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CallableAnnotation {
    pub site: CallableSite,
    pub owner: Box<str>,
    pub name: Box<str>,
    pub classes: CallableClasses,
}

/// Where a call passes an argument: at a position, or by a keyword.
#[derive(Clone, Copy)]
pub(crate) enum ArgSlot<'a> {
    Position(usize),
    Keyword(&'a str),
}

/// What a function declared `-> TypeIs[T]` or `-> TypeGuard[T]` (from `typing` or
/// `typing_extensions`) says of its first positional argument: where a call of it is true the
/// argument is a `T`, and for `TypeIs` where it is false it is no `T`. heki reads it as it reads
/// a parameter annotation (premise R2 in docs/precision.md) and does not check the body.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TypePredicate {
    /// `T` without `None`, as the module's declarations name it: `None` when `T` is `None`.
    pub tested: Option<Ty>,
    /// `T` may be `None`.
    pub none: bool,
    /// `TypeIs`: a false result rules `T` out.
    pub narrows_false: bool,
}

/// The keys of the states a `__getstate__` method returns, read from how it builds them
/// (`stores::state_keys`). Pickle and copy restore them into the instance through
/// `__setstate__` or the default namespace update. The methods defined under one name, and the
/// `return`s of one, join ([`Self::join`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum StateKeys {
    /// Keys of the instance's namespace only: the namespace or a copy of it (`self.__dict__`,
    /// `vars(self)`, `self.__dict__.copy()`, `dict(self.__dict__)`), or a part of it a filter
    /// heki does not read selects.
    Namespace,
    /// Keys of the instance's namespace only, and none of the keys listed (sorted): a
    /// comprehension over its items whose filter leaves them out on every path to the store
    /// (`if k != "_lock"`, `if k not in ("a", "b")`), or a copy that deletes or pops them by name.
    NamespaceBut(Box<[Box<str>]>),
    /// The keys listed (sorted) only, each value read from the instance or a constant: a dict
    /// display and stores under string constants. A key need not name the attribute its value
    /// reads (`{"a": self.x}`, `{"version": 2}`): restoring it gives the instance that name.
    Only(Box<[Box<str>]>),
    /// Values read from the instance or constants under keys heki cannot list
    /// (`{a: getattr(self, a, None) for a in self.__attrs__}`), or a copy of the namespace that
    /// stores more keys.
    Unlisted,
    /// Anything else: a value computed otherwise, or a state heki cannot follow.
    #[default]
    Open,
}

impl StateKeys {
    /// Whether a state with these keys may hold `attr`, taken from an instance that held it.
    pub fn may_hold(&self, attr: &str) -> bool {
        match self {
            Self::Namespace | Self::Unlisted | Self::Open => true,
            Self::NamespaceBut(left_out) => !left_out.iter().any(|k| &**k == attr),
            Self::Only(keys) => keys.iter().any(|k| &**k == attr),
        }
    }

    pub fn is_open(&self) -> bool {
        *self == Self::Open
    }

    /// Whether the states hold only values of the instance (its namespace entries, attributes
    /// read from it) or constants, under whatever keys: what `__setstate__` restores from them
    /// is what an instance held ([`ProjectDecls::restores_hold`]).
    pub fn of_self(&self) -> bool {
        !self.is_open()
    }

    /// Whether restoring such a state may give an instance the attribute `attr` it did not
    /// hold: a key listed, or keys heki cannot list. Keys of the namespace add none.
    pub fn may_add(&self, attr: &str) -> bool {
        match self {
            Self::Namespace | Self::NamespaceBut(_) => false,
            Self::Only(keys) => keys.iter().any(|k| &**k == attr),
            Self::Unlisted | Self::Open => true,
        }
    }

    /// The keys left out of the namespace, `None` for keys not of the namespace only.
    fn left_out(&self) -> Option<&[Box<str>]> {
        match self {
            Self::Namespace => Some(&[]),
            Self::NamespaceBut(keys) => Some(keys),
            _ => None,
        }
    }

    /// The keys of a state that is either `self`'s or `other`'s: a key is left out only when
    /// both leave it out, and listed when either lists it.
    pub fn join(self, other: Self) -> Self {
        if self == other || other.is_open() {
            return other;
        }
        if let (Some(a), Some(b)) = (self.left_out(), other.left_out()) {
            let both: Box<[Box<str>]> = a.iter().filter(|k| b.contains(k)).cloned().collect();
            return Self::namespace_but(both);
        }
        match (self, other) {
            (Self::Open, _) => Self::Open,
            (Self::Only(a), Self::Only(b)) => {
                let keys: std::collections::BTreeSet<Box<str>> = a.into_iter().chain(b).collect();
                Self::Only(keys.into_iter().collect())
            }
            _ => Self::Unlisted,
        }
    }

    /// [`Self::NamespaceBut`] of `keys`, or [`Self::Namespace`] when none is left out.
    pub fn namespace_but(keys: Box<[Box<str>]>) -> Self {
        if keys.is_empty() {
            Self::Namespace
        } else {
            Self::NamespaceBut(keys)
        }
    }
}

/// What a module's code does with the instances of classes outside their `__init__`: the
/// objects it makes without running `__init__` and the attributes it stores, read by one pass
/// over its functions through the one recognition of attribute stores
/// (`stores::record_construction_facts`). `MUT121` reads them with the restore facts.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConstructionFacts {
    /// The calls `cls.__new__(cls)`, `C.__new__(C)` and `object.__new__(C)` outside a
    /// `__new__`, in source order.
    #[serde(default, skip_serializing_if = "<[_]>::is_empty")]
    pub sites: Box<[ConstructionSite]>,
    /// By class qualname, the attributes its `__init__` or `__post_init__` stores through
    /// `self` (`*` for a name heki cannot read).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub init: BTreeMap<String, BTreeSet<String>>,
    /// The attributes the module's code stores otherwise, by the canonical fqn of the class of
    /// the receiver (`*` for a receiver of no class heki knows): through `self` in a method other
    /// than `__init__`, `__post_init__` and `__setstate__` (whose stores the restore facts hold),
    /// or through another receiver. `*` as an attribute: a store under a name heki cannot read.
    /// A store into the object of a construction site is the site's own ([`ConstructionSite`]).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub later: BTreeMap<String, BTreeSet<String>>,
    /// By the qualname of an `__init__` or `__post_init__` (`Pool.__init__`), the attributes
    /// it stores through `self` under their own name on every path to a `return`: the
    /// instance holds them when it returns ([`ProjectDecls::held_once_built`]).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub init_always: BTreeMap<String, BTreeSet<String>>,
}

/// A call making an instance of a project class without its `__init__`, and what the function
/// stores into the object before it hands it on ([`ConstructionFacts::sites`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConstructionSite {
    /// The qualname of the function making it.
    pub function: Box<str>,
    /// The canonical fqn of the class.
    pub class: Box<str>,
    /// The `__new__` call.
    pub span: heki_ast::Span,
    /// The attributes the function stores into the object, by name, sorted.
    pub stores: Box<[Box<str>]>,
    /// The object reaches more than attribute stores into it and `return`s: a call, another
    /// object, a branch, a raise (or the walk passed its budget). Code there may store any
    /// attribute.
    pub escapes: bool,
}

/// A way an instance of a project class comes to exist without its `__init__` running, which
/// leaves out attributes `__init__` stores ([`ProjectDecls::unset_attributes`], `MUT121`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UnsetPath {
    /// pickle, and `copy` too when `copies`, rebuild the instance from a state.
    Restore { by: RestoredBy, copies: bool },
    /// A construction site in the class's module ([`ConstructionSite`]).
    Site {
        function: Box<str>,
        span: heki_ast::Span,
    },
}

/// The method that decides what a restore leaves out ([`UnsetPath::Restore`]), by the canonical
/// fqn of the class defining it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RestoredBy {
    /// The first `__setstate__` of the MRO, which sets none of the attributes.
    SetState(String),
    /// With no `__setstate__`, the first `__getstate__` of the MRO, whose state lacks them: the
    /// default restore only updates `__dict__`.
    GetState(String),
}

/// What a class's own `__setstate__` gives its instance, read off the method once
/// (`stores::restore_stores`). The definitions under one name join: every list and flag holds
/// what any of them may do. A store under a name heki cannot read of anything but the state is
/// [`ClassDecl::stores_any_attr`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RestoreStores {
    /// The attributes the method may store by name in its instance, sorted: `self.x = v`,
    /// `setattr(self, "x", v)`, `self.__dict__["x"] = v`, `self.__dict__.update(x=v)`.
    pub named: Box<[Box<str>]>,
    /// The method restores names from its state that heki does not list:
    /// `self.__dict__.update(state)`, `self.__dict__ = state`, `setattr` of each item, or
    /// `super().__setstate__(state)`, also through `dict(state)` and the state's items. It holds
    /// also where the class's code stores other names heki cannot read, which leaves
    /// [`ClassDecl::restores_state`] false.
    pub whole_state: bool,
    /// The method may run an `__init__` on its instance: `self.__init__(...)`,
    /// `super().__init__(...)`, `Cls.__init__(self, ...)`.
    pub calls_init: bool,
    /// The keys a `setdefault` of the state or of the instance's namespace names, sorted: the
    /// instance has them after the restore. One through the namespace is also in [`Self::named`].
    pub defaults: Box<[Box<str>]>,
}

/// The entry under `key` of the container attribute `attr` of parameter `param` holds
/// ([`FunctionDecl::returns_entry`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReturnedEntry {
    pub param: u8,
    pub attr: String,
    pub key: String,
}

/// What a call of a function, or a read of its property, gives of the argument bound to one of
/// its parameters ([`FunctionDecl::hands_back`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HandedPart<'d> {
    Itself,
    Attr(&'d str),
    /// The entry under `key` of the container the attribute `attr` holds.
    Entry {
        attr: &'d str,
        key: &'d str,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FunctionDecl {
    pub is_async: bool,
    pub is_staticmethod: bool,
    pub is_classmethod: bool,
    pub is_method: bool,
    /// Resolved return annotation, Advisory only.
    pub return_type: Option<Ty>,
    /// What a `TypeIs[T]` or `TypeGuard[T]` return annotation says of the first positional
    /// argument, Advisory only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub type_predicate: Option<TypePredicate>,
    pub param_names: Vec<String>,
    /// How many leading parameters a position binds (the receiver included).
    pub positional_params: u8,
    /// How many leading parameters only a position binds (those before `/`, the receiver
    /// included).
    pub positional_only: u8,
    /// How many leading parameters have no default (the receiver included): a call leaving one
    /// unbound raises `TypeError`. Python gives every positional parameter after one with a
    /// default a default too, so these are the positional parameters without one.
    pub required_positional: u8,
    /// The keyword-only parameters without a default, one bit each from the first keyword-only
    /// parameter (`positional_params`) on; past the 8th none counts (one byte, not a list: every
    /// declaration of the project keeps it).
    pub required_keyword_only: u8,
    /// How many leading parameters have a name a keyword can give (all but `*args` /
    /// `**kwargs`, which come last); a keyword binds those past the positional-only ones
    /// ([`Self::keyword_param`]).
    pub named_params: u8,
    /// It takes `*args`: positions past the positional parameters land there, where the call
    /// would otherwise raise `TypeError`.
    pub has_varargs: bool,
    /// It takes `**kwargs`: a keyword binding no parameter lands there, where the call would
    /// otherwise raise `TypeError`.
    pub has_kwargs: bool,
    /// The literal defaults, by parameter position (`guards`: an omitted argument).
    pub defaults: Vec<(u8, ArgFact)>,
    /// Calling it returns a fresh (async) generator: a generator function whose every decorator
    /// keeps the call (`decorators::Decorator::keeps_call`: `staticmethod`, `typing.final`, ...;
    /// a `@contextmanager` generator returns a context manager). `MUT106` single-pass sources.
    pub is_generator: bool,
    /// No decorator replaces it: every decorator it has keeps the call
    /// (`decorators::Decorator::keeps_call`: `staticmethod`, `typing.final`, ...), so calling it
    /// does what its definition says (see [`FunctionDecl::makes_no_coroutine`]).
    pub called_as_defined: bool,
    /// Every definition of the name past the `typing.overload` signatures runs its body as
    /// written and returns to the code that ran it: each decorator keeps the call, is a getter
    /// of a known module (`decorators::Decorator::getter`: `property`, `functools`'
    /// `cached_property`, which stores no other name of the instance), or is the `setter`,
    /// `deleter` or `getter` of the builtin `property` another definition of the name makes
    /// (`@x.setter def x`). A decorator outside these may run code around the body (a wrapper
    /// that clears a cached value after it).
    pub runs_as_written: bool,
    /// Another definition of the name (past the `typing.overload` signatures) takes other
    /// parameters or binds the receiver otherwise (a static or class method beside a plain
    /// one), or a decorator may replace one of them: which one a call runs depends on the path
    /// that bound the name, so the parameters listed here may not be those it binds.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub definitions_differ: bool,
    /// Another definition of the name (past the `typing.overload` signatures) has other literal
    /// `True` / `False` defaults for `init` or `kw_only`: a call omitting one of them may take
    /// either ([`ProjectDecls::specifier_defaults`] reads them; the parameters stay those of
    /// the last definition for every other reader).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub flag_defaults_differ: bool,
    /// The module has `typing.overload` signatures of the name: the parameters and defaults
    /// listed here are the implementation's, not those of the signature a call matches.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub overloaded: bool,
    /// A property getter that reading the attribute on an instance runs: a method decorated
    /// with the builtin `property` or a `cached_property` (by the name of what the decorator is
    /// bound to, `decorators::Decorator::getter`) whose every definition is such a getter. A
    /// property with a setter or deleter is not one: `@x.setter def x(...)` is a second
    /// function with the getter's qualname, whose facts share the getter's summary, so reading
    /// the property would pick up the setter's writes.
    pub is_property: bool,
    /// Parameters (bit `i`: parameter `i < 64`) annotated with a read-only container type:
    /// `Sequence[...]`, `Mapping[...]`, `AbstractSet[...]`, or `ReadOnly[...]` after `Optional`
    /// / `| None` / `Annotated` (`MUT108`). Variadic parameters never are.
    pub readonly_params: u64,
    /// Parameters annotated with a mutable container type (`list`, `dict`, `set`,
    /// `bytearray`, `MutableSequence`, `MutableMapping`, `MutableSet`, `deque`, ...): a type
    /// checker reports a read-only argument passed there (`MUT108`).
    pub mutable_params: u64,
    /// `@dataclass_transform(...)` on some definition of this decorator function (PEP 681: an
    /// overload or the implementation) (`MUT108`).
    pub transform: Option<Transform>,
    /// The Layer 2 symbol of a decorator that runs the function on another thread, on every
    /// definition: a catalog entry with `offloads_blocking_arg = 0`, applied directly or as a
    /// decorator factory (`@sync_to_async`, `@sync_to_async(thread_sensitive=False)`,
    /// `@database_sync_to_async`, `@asyncify`). `@d def f` is `f = d(f)`: calling `f` calls
    /// `d(f)`, which offloads the body, so the body does not run at the call. Completing the
    /// declarations decides it ([`Self::offloading`]).
    pub offloaded_by: Option<String>,
    /// The objects the module binds the heads of each definition's decorators to (`sync_to_async`
    /// of `@sync_to_async(thread_sensitive=False)`), but those of the table keeping the call
    /// (`decorators::Decorator::keeps_call`), when every definition has one: what
    /// [`Self::offloading`] reads, so pass 1 tells another module's completion too.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decorator_objects: Option<Box<[DecoratorObjects]>>,
    /// Which arguments a call hands the definitions through their decorators, but those of
    /// `typing.overload` signatures: what [`ProjectDecls::binds_call_arguments`] reads.
    #[serde(default, skip_serializing_if = "CallArguments::is_as_written")]
    pub call_arguments: CallArguments,
    /// What every definition does as a decorator, when each hands the function it decorates the
    /// arguments of every call ([`HandsCallOn`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hands_call_on: Option<HandsCallOn>,
    /// An `@abstractmethod`: a call never runs it.
    pub is_abstract: bool,
    /// The return annotation of the getter of a property (`@property` / `cached_property`,
    /// with or without a setter): the type reading the attribute gives.
    pub property_type: Option<Ty>,
    /// `(i, None)` when every `return` of every definition returns parameter `i` as itself
    /// (`return x`, `return cast(list[int], x)`), `(i, Some(attr))` when each returns attribute
    /// `attr` of it (`return self.items`) ([`returned_param`]), or what a call returning it
    /// returns, which completing the declarations decides ([`Self::forwards`]): calling the
    /// function, or reading the property, gives the argument, or that object of it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub returns_param: Option<(u8, Option<String>)>,
    /// When every `return` of every definition returns the entry under one constant key of the
    /// container an attribute of the same parameter holds (`return self.data["options"]`), as
    /// [`Self::returns_param`] decides an attribute ([`returned_param`]): calling the function,
    /// or reading the property, gives that entry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub returns_entry: Option<Box<ReturnedEntry>>,
    /// What every `return` of every definition gives when some return gives the result of a
    /// call (`return same(x)`) and the others a parameter or an attribute of one
    /// ([`returned_param`]): the calls, from which completing the declarations decides
    /// [`Self::returns_param`] against what the callees return ([`forwarded::complete`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forwards: Option<Box<ForwardedReturn>>,
    /// The fqn an import binds when every `return` of every definition returns what that import
    /// binds, a module or an object of one ([`returned_import`]): an import in the function
    /// (`from pkg import ops` then `return ops`, which breaks an import cycle) or one of the
    /// module. Calling the function gives that object when it is a project module or the return
    /// annotation names no class of its own (`-> ModuleType`, [`Self::declared_return`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub returned_import: Option<Box<str>>,
    /// What every `return` of every definition gives, past what the annotation says, inferred
    /// in pass 1 against the module's own declarations ([`returns::record_return_facts`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub returns: Option<Box<ReturnFact>>,
    /// The keys of the states a `__getstate__` returns, which `__setstate__` or the default
    /// namespace update restores ([`StateKeys`], `stores::state_keys`).
    #[serde(default, skip_serializing_if = "StateKeys::is_open")]
    pub state_keys: StateKeys,
    /// The parameters of enclosing functions a nested scope reads through its closure cells.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub captured_params: Option<Box<CapturedParams>>,
    /// The parameters (bit `i`; a nested scope's captured ones at their positions) whose value
    /// the function calls on its own thread, itself, in a nested function it calls, or through
    /// a function it hands the value to ([`handed::complete`]): a call binding one to a known
    /// function runs that function there.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub calls_params: u64,
    /// Those of [`Self::calls_params`] whose call is awaited, which runs an `async def`'s body.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub awaits_params: u64,
    /// The calls that may hand a parameter on, from which completing the declarations decides
    /// [`Self::calls_params`] and [`Self::calls_members`] ([`handed::record`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handing: Option<Box<[HandingCall]>>,
    /// The parameters (bit `i`, the function's own) whose value the function stores as itself
    /// in an attribute or passes as itself to a call ([`handed::record`]): where every call of
    /// the function is seen ([`ProjectDecls::bound_params`]), what the calls pass there is
    /// what such a store or call of it binds (the private-class join, `fields::Values::held`).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub passes_params: u64,
    /// The members of parameters that may hold a module the function calls (`c.name(f)`), as
    /// [`Self::calls_params`] decides its calls: a call binding one to a project module runs the
    /// module's function of the name there. Sorted, each once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub calls_members: Option<Box<[CalledMember]>>,
}

/// The objects one definition's decorators are bound to ([`FunctionDecl::decorator_objects`]).
pub type DecoratorObjects = Box<[Box<str>]>;

fn is_zero(mask: &u64) -> bool {
    *mask == 0
}

/// [`FunctionDecl::passes_params`] of the function `qualname` of `module` where heki sees every
/// call of it with its arguments: code outside the checked files cannot name it (R5: a private
/// name, of the function, a class, or a module along the path); Python calls no dunder method
/// itself; every decorator keeps the call; no receiver is bound otherwise (a static or class
/// method, a property); every definition of the name binds the arguments alike
/// ([`FunctionDecl::definitions_differ`]: the declaration's parameters are the last
/// definition's); and it is no nested function, called through a local of its definer.
/// Otherwise none: a call heki does not see (the function is a scope of outside callers) may
/// pass anything.
fn callers_bind_params(module: &str, qualname: &str, decl: &FunctionDecl) -> u64 {
    let name = qualname.rsplit('.').next().unwrap_or(qualname);
    let dunder = name.starts_with("__") && name.ends_with("__");
    let private =
        (module.split('.').chain(qualname.split('.'))).any(crate::callgraph::is_private_name);
    let seen = private
        && !dunder
        && decl.called_as_defined
        && !decl.definitions_differ
        && !decl.is_staticmethod
        && !decl.is_classmethod
        && !decl.reads_as_property()
        && !qualname.contains("<locals>");
    if seen { decl.passes_params } else { 0 }
}

/// Where in `mro`, the MRO of an instance's class, `super()` in the class `owner` starts looking:
/// past the owner. `None` where the owner is not along it: a class a type checker reads as a
/// subclass, whose base at run time heki does not know, so what `super()` finds is unknown.
fn after_owner(mro: &[String], owner: &str) -> Option<usize> {
    mro.iter().position(|m| m == owner).map(|i| i + 1)
}

/// The parameters of the functions enclosing a nested scope (a comprehension or generator
/// expression with a scope of its own, a lambda, a nested `def`) that the scopes nested in them
/// read through closure cells, each a cell its function binds only as that parameter and no
/// nested scope rebinds. Each is one more parameter of the scope, past its own, that a call binds
/// to what the caller holds there: the caller's own parameter when the caller binds the cell, the
/// caller's position of it when the caller is nested in that function too, and nothing for a
/// closure called away from that function. The masks of the scope's facts (`obj_params`, an
/// argument's `may_params`) name them by position, so its accesses to the enclosing method's
/// `self` map to that `self` at the method, as those to an argument do.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CapturedParams {
    /// The position of the first: past the parameters of every scope with the qualname.
    pub first: u8,
    /// The enclosing function (its qualname) and its parameter each position holds, in order.
    pub params: Vec<(String, u8)>,
}

impl CapturedParams {
    /// The mask bit of parameter `param` of the enclosing function `owner`, when the scope
    /// reads it.
    pub fn bit(&self, owner: &str, param: u8) -> u64 {
        self.params
            .iter()
            .position(|(o, p)| o == owner && *p == param)
            .map_or(0, |j| 1u64 << (usize::from(self.first) + j))
    }

    /// The parameters of the enclosing function `owner` that the positions in `mask` hold.
    pub fn owner_params(&self, owner: &str, mask: u64) -> u64 {
        self.params
            .iter()
            .enumerate()
            .filter(|(j, (o, _))| o == owner && mask & (1u64 << (usize::from(self.first) + j)) != 0)
            .fold(0, |acc, (_, (_, p))| acc | 1u64 << p)
    }
}

impl FunctionDecl {
    /// The parameter whose argument a call gives back, and what of it
    /// ([`Self::returns_param`], [`Self::returns_entry`]).
    pub(crate) fn hands_back(&self) -> Option<(u8, HandedPart<'_>)> {
        if let Some((param, attr)) = &self.returns_param {
            let part = attr.as_deref().map_or(HandedPart::Itself, HandedPart::Attr);
            return Some((*param, part));
        }
        let entry = self.returns_entry.as_deref()?;
        let part = HandedPart::Entry {
            attr: &entry.attr,
            key: &entry.key,
        };
        Some((entry.param, part))
    }

    /// A property's getter, with or without a setter: reading its name on an instance gives
    /// what the getter returns, and a call of the name calls that value.
    pub(crate) fn reads_as_property(&self) -> bool {
        self.is_property || self.property_type.is_some()
    }

    /// What calling it gives when its declaration says it returns `returned`: for an
    /// `async def` that no decorator replaces, the coroutine that awaiting gives `returned`.
    /// The value calling it gives by the declarations: what every return gives when it is
    /// narrower than the annotation ([`ReturnFact::ty`]), else what the return annotation names
    /// (`Self` left unbound), unless every return gives an object an import binds
    /// ([`Self::returned_import`]) and that object is a project module or the annotation names
    /// none of its own (`-> ModuleType`, none). For a call in the code `asker` names.
    pub(crate) fn declared_return(&self, project: &ProjectDecls, asker: Asker) -> Option<Ty> {
        self.declared_return_of(project, self.inferred_return(project, asker).cloned())
    }

    /// [`Self::declared_return`] of a call passing what `arg` says, the parameters before
    /// `first` bound otherwise (the receiver): what every return gives joined with what the call
    /// passes the parameters it hands on ([`Self::forwarded_return`]), or the argument itself
    /// for a function returning it ([`Self::handed_back_for`]).
    pub(crate) fn declared_return_for(
        &self,
        project: &ProjectDecls,
        kb: &EffectiveEcosystemKb,
        asker: Asker,
        first: u8,
        mut arg: impl FnMut(Option<u8>, Option<&str>) -> Option<ArgFact>,
    ) -> Option<Ty> {
        let inferred = self.forwarded_return(project, asker, first, &mut arg);
        let declared = self.declared_return_of(project, inferred);
        self.handed_back_for(project, kb, first, declared, arg)
    }

    /// What a call gives when every return gives the argument the call binds to one parameter
    /// ([`Self::returns_param`]): an instance of the argument's class where it is narrower than
    /// `declared`, what the declarations say the call gives (`def stamped(error: E) -> E` with
    /// `E` bound to a base class, or no annotation), else `declared`. A receiver handed back
    /// (`return self`) is no argument `arg` tells of.
    pub(crate) fn handed_back_for(
        &self,
        project: &ProjectDecls,
        kb: &EffectiveEcosystemKb,
        first: u8,
        declared: Option<Ty>,
        arg: impl FnMut(Option<u8>, Option<&str>) -> Option<ArgFact>,
    ) -> Option<Ty> {
        let class = match self.returns_param {
            Some((k, None)) if k >= first => self.passed_to(k, first, arg).and_then(|a| a.class),
            _ => None,
        };
        let Some(handed) = class.map(Ty::inst) else {
            return declared;
        };
        match &declared {
            Some(d) if !project.narrower(&handed, d, kb) => declared,
            _ => Some(handed),
        }
    }

    /// What `arg` says a call passes parameter `k`, the parameters before `first` bound
    /// otherwise (the receiver).
    fn passed_to(
        &self,
        k: u8,
        first: u8,
        mut arg: impl FnMut(Option<u8>, Option<&str>) -> Option<ArgFact>,
    ) -> Option<ArgFact> {
        let position = (k < self.positional_params).then(|| k.saturating_sub(first));
        let named = k >= self.positional_only && k < self.named_params;
        let keyword = named.then(|| self.param_names.get(usize::from(k)));
        arg(position, keyword.flatten().map(String::as_str))
    }

    /// [`Self::declared_return`] where every return gives `inferred` past the annotation.
    fn declared_return_of(&self, project: &ProjectDecls, inferred: Option<Ty>) -> Option<Ty> {
        let declared = (inferred.as_ref())
            .or(self.return_type.as_ref())
            .and_then(|t| project.declared_ty(t))
            .and_then(|t| t.bind_self(None));
        let Some(fqn) = &self.returned_import else {
            return declared;
        };
        let module = matches!(
            project.symbol(&project.object_named(fqn, Asker::Production)),
            Symbol::Module
        );
        if module || self.annotation_names_no_object() {
            Some(project.named_ty(fqn, Asker::Production))
        } else {
            declared
        }
    }

    /// [`Self::declared_return`] as the module's declarations name what calling it gives,
    /// before the project resolves the classes they name, with the globals it was inferred from
    /// ([`ReturnFact::ty_globals`]): pass 1 reads it, where a class of another module is no
    /// class yet (`getattr_exports`).
    pub(crate) fn declared_return_as_named(&self) -> Option<(Ty, &[String])> {
        if let Some(fqn) = self
            .returned_import
            .as_deref()
            .filter(|_| self.annotation_names_no_object())
        {
            return Some((Ty::Ref(fqn.to_owned()), &[]));
        }
        match self.returns.as_deref() {
            Some(ReturnFact {
                ty: Some(t),
                forwarded: 0,
                ty_globals,
                ..
            }) => Some((t.clone(), ty_globals)),
            _ => self.return_type.clone().map(|t| (t, &[][..])),
        }
    }

    /// Its return annotation names no object of its own: there is none, or it is `ModuleType`.
    fn annotation_names_no_object(&self) -> bool {
        self.return_type
            .as_ref()
            .is_none_or(|t| t.obj().is_some_and(|o| is_any_module(&o.class)))
    }

    /// What every return gives past the annotation ([`ReturnFact::ty`]), while no other module
    /// rebinds a global it was inferred from ([`ReturnFact::ty_globals`]), for a call in the code
    /// `asker` names: a test's rebinding of one leaves the call of test code unknown.
    /// None where a return may hand on a parameter ([`ReturnFact::forwarded`]), which the
    /// caller's argument decides ([`Self::forwarded_return`]).
    pub(crate) fn inferred_return(&self, project: &ProjectDecls, asker: Asker) -> Option<&Ty> {
        let r = self.returns.as_deref()?;
        let rebound = r
            .ty_globals
            .iter()
            .any(|g| project.rebound_elsewhere(g, asker));
        r.ty.as_ref().filter(|_| !rebound && r.forwarded == 0)
    }

    /// What a call gives by [`Self::inferred_return`], where a return may also hand on
    /// parameters defaulting to `None` ([`ReturnFact::forwarded`]): joined with an instance of
    /// the class of what the call passes each of them, as `arg` says what it passes at a position
    /// past those binding the parameters before `first` (the receiver) or by keyword. `None`
    /// and an argument left out add nothing, and an argument of no known class leaves the result
    /// unknown.
    pub(crate) fn forwarded_return(
        &self,
        project: &ProjectDecls,
        asker: Asker,
        first: u8,
        mut arg: impl FnMut(Option<u8>, Option<&str>) -> Option<ArgFact>,
    ) -> Option<Ty> {
        let r = self.returns.as_deref()?;
        let rebound = r
            .ty_globals
            .iter()
            .any(|g| project.rebound_elsewhere(g, asker));
        let mut out = r.ty.clone().filter(|_| !rebound)?;
        for k in (0..64u8).filter(|k| r.forwarded >> k & 1 == 1) {
            match self.passed_to(k, first, &mut arg) {
                None => {}
                Some(ArgFact { class: Some(c), .. }) if c == "builtins.NoneType" => {}
                Some(ArgFact { class: Some(c), .. }) => out = out.join(&Ty::inst(c))?,
                Some(_) => return None,
            }
        }
        Some(out)
    }

    /// The catalog symbol of a decorator that offloads every definition
    /// ([`Self::offloaded_by`]): the first of each definition's [`Self::decorator_objects`]
    /// that the catalog marks `offloads_blocking_arg = 0` through the project's re-exports, the
    /// same for all.
    pub(crate) fn offloading(
        &self,
        project: &ProjectDecls,
        kb: &EffectiveEcosystemKb,
    ) -> Option<String> {
        let mut symbols = (self.decorator_objects.iter().flatten()).map(|objects| {
            objects.iter().find_map(|object| {
                let symbol = project.canonical(object);
                let entry = project.catalog(kb, &symbol)?;
                (entry.offloads_blocking_arg == Some(0)).then_some(symbol)
            })
        });
        let first = symbols.next()??;
        symbols.all(|s| s.as_ref() == Some(&first)).then_some(first)
    }

    /// Calling it runs its body there, on the caller's thread: no generator function (its body
    /// runs where what it returns is iterated), an `async def` only where the call is awaited,
    /// and nothing an offloading decorator runs on a worker ([`Self::offloaded_by`]).
    pub fn runs_body_at_call(&self, awaited: bool) -> bool {
        self.offloaded_by.is_none() && !self.is_generator && (!self.is_async || awaited)
    }

    pub(crate) fn call_type(&self, returned: Ty) -> Ty {
        if self.called_as_defined && self.is_async && !self.is_generator {
            Ty::Coroutine(Box::new(returned))
        } else {
            returned
        }
    }

    /// Calling it creates no coroutine: it is a plain `def` or a generator function that no
    /// decorator replaces (`EFF107`: no new task). A plain `def` may still return a coroutine
    /// another call created; that is not followed.
    pub fn makes_no_coroutine(&self) -> bool {
        self.called_as_defined && (!self.is_async || self.is_generator)
    }

    /// Awaiting what calling it returns raises `TypeError`: a plain `def` (no generator, which
    /// `types.coroutine` makes awaitable) that no decorator replaces and no other definition of
    /// the name differs from ([`Self::definitions_differ`]), whose declared return
    /// ([`Self::declared_return`]) names instances only of classes no instance of which can be
    /// awaited ([`ProjectDecls::never_awaitable`]).
    pub(crate) fn result_never_awaitable(
        &self,
        project: &ProjectDecls,
        asker: Asker,
        kb: &EffectiveEcosystemKb,
    ) -> bool {
        self.called_as_defined
            && !self.definitions_differ
            && !self.is_async
            && !self.is_generator
            && self.declared_return(project, asker).is_some_and(|t| {
                let classes = t.members();
                !classes.is_empty()
                    && (classes.iter()).all(|o| project.never_awaitable(&o.class, asker, kb))
            })
    }

    /// The parameter a positional argument binds in `slot` (counted from the receiver): one of
    /// the positional parameters. A position past them lands in `*args`, a new tuple holding
    /// it, or the call raises `TypeError`; it never binds a keyword-only parameter.
    pub fn positional_param(&self, slot: usize) -> Option<usize> {
        (slot < usize::from(self.positional_params)).then_some(slot)
    }

    /// The position of `*args`, the tuple holding the positional arguments past the positional
    /// parameters (it follows the named parameters, before `**kwargs`).
    pub fn varargs_param(&self) -> Option<usize> {
        let after = 1 + usize::from(self.has_kwargs);
        self.param_names
            .len()
            .checked_sub(after)
            .filter(|_| self.has_varargs)
    }

    /// The names of the parameters an argument can bind, from parameter `first` on: not
    /// `*args` or `**kwargs`.
    fn named_parameters(&self, first: u8) -> Vec<String> {
        let names = self
            .param_names
            .get(usize::from(first)..usize::from(self.named_params));
        names.unwrap_or_default().to_vec()
    }

    /// The name of the parameter a call binds its argument at `slot` to (the first position
    /// binding parameter `first`).
    fn parameter(&self, first: u8, slot: ArgSlot<'_>) -> Option<&str> {
        let k = match slot {
            ArgSlot::Position(i) => {
                Some(usize::from(first) + i).filter(|k| *k < usize::from(self.positional_params))?
            }
            ArgSlot::Keyword(name) => self.keyword_param(name)?,
        };
        self.param_names.get(k).map(String::as_str)
    }

    /// The parameter a keyword argument `name` binds: a named parameter past the
    /// positional-only ones. Any other keyword (one naming a positional-only parameter, `*args`,
    /// or `**kwargs`) lands in `**kwargs`, or the call raises `TypeError`.
    pub fn keyword_param(&self, name: &str) -> Option<usize> {
        let first = usize::from(self.positional_only);
        let named = self
            .param_names
            .get(first..usize::from(self.named_params))?;
        Some(first + named.iter().position(|p| p == name)?)
    }

    /// The keyword-only parameters, by position and name, with whether each has no default
    /// (`unknown` past the 8th, which [`Self::required_keyword_only`] does not hold).
    fn keyword_only(&self, unknown: bool) -> impl Iterator<Item = (usize, &str, bool)> {
        let first = usize::from(self.positional_params);
        let names = (self.param_names.get(first..usize::from(self.named_params))).unwrap_or(&[]);
        names.iter().enumerate().map(move |(j, name)| {
            let bits = u32::try_from(j)
                .ok()
                .and_then(|j| self.required_keyword_only.checked_shr(j));
            (
                first + j,
                name.as_str(),
                bits.map_or(unknown, |bits| bits & 1 == 1),
            )
        })
    }

    /// Whether this method binds every call the method `declared` is declared to take: one
    /// passing by position between the required and all of `declared`'s positional parameters
    /// (more with `*args`), each of its required keyword-only parameters, any of its other
    /// keyword-only ones, and any keyword with `**kwargs`. Positions bind by position only, as an
    /// implementation may rename its positional parameters. A keyword binds a positional
    /// parameter only past every position a call passes: a position would bind it too.
    pub(crate) fn takes_calls_of(&self, declared: &FunctionDecl) -> bool {
        let (own, passed) = (
            usize::from(self.positional_params),
            usize::from(declared.positional_params),
        );
        let by_keyword = |at: usize| at >= own || (at >= passed && !declared.has_varargs);
        let always_given = |name: &str| {
            declared
                .keyword_only(true)
                .any(|(_, n, required)| required && n == name)
        };
        let positions = self.has_varargs || (!declared.has_varargs && own >= passed);
        let keywords = (self.has_kwargs || !declared.has_kwargs)
            && (declared.keyword_only(true))
                .all(|(_, name, _)| self.keyword_param(name).map_or(self.has_kwargs, by_keyword));
        let required_positions = (usize::from(declared.required_positional)
            ..usize::from(self.required_positional))
            .all(|at| {
                let name = self.param_names.get(at).map_or("", String::as_str);
                by_keyword(at) && self.keyword_param(name) == Some(at) && always_given(name)
            });
        let required_keywords =
            (self.keyword_only(false)).all(|(_, name, required)| !required || always_given(name));
        positions && keywords && required_positions && required_keywords
    }
}

/// What a name an annotation reads is bound to ([`ModuleDecls::lookup`]).
#[derive(Debug)]
enum NameBinding {
    /// An object, by its fqn.
    Object(String),
    /// A binding of the function or the module whose object heki does not know (an assignment,
    /// a parameter, several imports): the name reads no builtin and no `typing` object.
    Unknown,
    /// No binding of the function or the module, and no builtin class heki types.
    Unbound,
}

impl NameBinding {
    fn object(self) -> Option<String> {
        match self {
            Self::Object(fqn) => Some(fqn),
            Self::Unknown | Self::Unbound => None,
        }
    }
}

/// The names a function binds itself, which an annotation of one of its locals reads before the
/// module's ([`TypeCtx::local_names`]): each with what it names when one import statement is its
/// only binding, and with nothing otherwise (an assignment, a parameter, two imports), since
/// which binding the annotation reads is not decided.
///
/// The PEP 695 type parameters around a function bind names too ([`ModuleDecls::signature_names`]),
/// each naming no object, and a bounded or constrained one the type of its bound
/// ([`Self::type_param`]).
#[derive(Debug, Default)]
pub(crate) struct LocalNames(FxHashMap<String, Option<String>>, FxHashMap<String, Ty>);

impl LocalNames {
    /// The function's binding of `name`: `Some(None)` for one heki names no object for.
    fn binding(&self, name: &str) -> Option<Option<&str>> {
        self.0.get(name).map(Option::as_deref)
    }

    /// Whether the function binds the first name of the dotted `text` itself.
    fn shadows(&self, text: &str) -> bool {
        self.0.contains_key(text.split('.').next().unwrap_or(text))
    }

    /// The type the bound or the constraints of the type parameter `name` give, when `name`
    /// names one.
    fn type_param(&self, name: &str) -> Option<&Ty> {
        self.1.get(name)
    }
}

/// Per-module declarations other modules need (stored in `FileSummary`, IR-free).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleDecls {
    pub module_name: String,
    pub is_package: bool,
    /// Module-scope runtime imports: `bound name -> fqn`.
    pub imports: BTreeMap<String, String>,
    /// `if TYPE_CHECKING:` imports: for annotation resolution, and for another module's name of
    /// a type the module binds no other way ([`Self::type_checking_binding`]).
    pub type_checking_imports: BTreeMap<String, String>,
    /// The names of [`Self::type_checking_imports`] that no other statement of the module
    /// stores or deletes: at run time the module does not bind them.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub type_checking_only: BTreeSet<String>,
    /// Class qualname -> declaration. Boxed, like `functions`: a map node has room for eleven
    /// entries and most modules define a few, so a declaration kept in the node would cost
    /// eleven times its size.
    pub classes: BTreeMap<String, Box<ClassDecl>>,
    /// Function qualname -> declaration (module body excluded).
    pub functions: BTreeMap<String, Box<FunctionDecl>>,
    /// Whether a class or function here is a member written with a private name (`def __run`
    /// in class `Parser`, held as `_Parser__run`): only then may a path name a definition by
    /// another spelling ([`Self::definition_path`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub private_members: bool,
    /// Module global `name -> type` of the instance or the `functools.partial` object it holds
    /// (`client = httpx.Client()`, `MARK = partial(mark, deep=True)`): the join of every store
    /// of the module (`stores::record`, [`kept_in_declarations`]).
    pub global_types: BTreeMap<String, Ty>,
    /// Module globals bound once, by the module body, to a dict display whose keys are string
    /// literals (or `**` of another table) and some of whose values are functions, classes, or
    /// instances whose fields hold them, or to a `MappingProxyType` of such a display, that
    /// nothing changes in
    /// place (`HANDLERS = {"create": create, "drop": drop}`): each key with its value's type
    /// (`None`: unknown), in order (`stores::record`). `HANDLERS["create"]` is that value
    /// ([`ProjectDecls::table`]).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub tables: BTreeMap<String, Table>,
    /// The other tables the module body binds as it binds [`Self::tables`], whose values are no
    /// named objects (`_LAZY = {"Engine": "pkg._impl"}`): their keys alone, each with an unknown
    /// value, in order (`stores::record`). Only a reader of the key set reads them
    /// ([`ProjectDecls::table_or_keys`], [`Self::table_or_keys`]): the names a module's
    /// `__getattr__` serves.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub key_tables: BTreeMap<String, Table>,
    /// The annotations of the module globals that declare their items (`SLOTS: dict[str, Slot]`,
    /// `HANDLERS: dict[str, Callable]`), by name: what another module changing the object in
    /// place leaves of the type, whose items the values stored may refine
    /// (`ProjectDecls::refine`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub declared_items: BTreeMap<String, Ty>,
    /// Module-level names bound once to another object by name (`_set = object.__setattr__`,
    /// `run = helpers.run`), or so after imports of the name that binding always replaces, by
    /// the fqn of that object ([`module_aliases`]): as a value or in
    /// an annotation, in the module or imported from it, the name is that object, unless
    /// another module rebinds it ([`ProjectDecls::object_named`]).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub aliases: BTreeMap<String, String>,
    /// Module-level classes, functions, and imported names the module body binds last to
    /// different objects on different paths (`def fetch(...)`, then `if flag: fetch = _quiet`;
    /// `from functools import lru_cache`, then `if flag: def lru_cache(...)`), with the fqn of
    /// each object the name may hold once the module has run, the definition's own among them
    /// ([`module_aliases`]). A definition the body binds last to one other object on every path
    /// is an alias ([`Self::aliases`]). Such a name is one of the objects, not the import alone
    /// ([`Self::lookup`], [`TypeCtx::global`]).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub alias_paths: BTreeMap<String, Vec<String>>,
    /// Module-level names an annotation reads as a type they name, though they are no class, by
    /// name, with that type ([`type_names`]): a type alias (`Operation: TypeAlias = Added |
    /// Removed`, `type Operation = Added | Removed`, or an assignment of a subscript or a union
    /// the body makes once, `Operation = Added | Removed`), the type it names; a `TypeVar` with
    /// a bound or constraints (`C = TypeVar("C", bound=View)`), the bound or the union of the
    /// constraints, which a value of the variable's type is one of. They are so in the module
    /// and where an import names them ([`ProjectDecls::declared_ty`]).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub type_names: BTreeMap<String, Ty>,
    /// The [`Self::type_names`] whose type may also be `None`, which their type leaves out
    /// (`MaybeModel = Optional[Model]`, a `TypeVar` bound to `Model | None`): calling a
    /// `Callable[..., MaybeModel]` gives no known class ([`Self::admits_none`]).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub nullable_type_names: BTreeSet<String>,
    /// The [`Self::type_names`] whose type an `Annotated[...]` gives with metadata other than
    /// strings, `None`, and `...` (`Tags = Annotated[list[str], Field(max_length=3)]`): a
    /// validator there may cap a list, at a length heki does not read
    /// ([`CheckedLen::Unread`] of a field annotated with the name, [`len_caps`] and
    /// [`ProjectDecls::metadata_type_name`]).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub metadata_type_names: BTreeSet<String>,
    /// The module globals the module stores or deletes (in its body, or in a function after
    /// `global name`) that are no runtime import, class, or function of it: its own objects,
    /// of a value heki may not know ([`Symbol::Unknown`]), never a builtin of the same name.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub unknown_globals: BTreeSet<String>,
    /// The runtime imports the module binds again (another module-level store, a store or
    /// `del` in a function declaring the name `global`), and all of them when a star import,
    /// `exec`, or `globals()` may rebind its names: such a name may hold another object than
    /// the import, so no constant of the imported module ([`Self::fixed_import`]).
    /// Boxed: few modules bind an import again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rebound_imports: Option<Box<BTreeSet<String>>>,
    /// Module globals bound to a small display that no function of the module grows
    /// (`heki_ir::ModuleConstants::displays`): other modules read them through
    /// [`ProjectDecls::small_global`].
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub small_globals: BTreeMap<String, SmallDisplay>,
    /// Globals of other modules, by the fqn this module's imports give them, whose object a
    /// function of this module may grow or that it rebinds (`cfg.QUEUE.extend(more)`,
    /// `cfg.QUEUE = []`): no longer a display their own module fixes
    /// ([`ProjectDecls::grown_elsewhere`]).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub grown_globals: BTreeSet<String>,
    /// The `grown_globals` this module rebinds or deletes (`cfg.QUEUE = []`, `del
    /// cfg.QUEUE`, `setattr(cfg, "QUEUE", [])`): bound to another object, so not even a tuple
    /// keeps its display, and no longer the string constant their own module binds
    /// ([`ProjectDecls::rebound_elsewhere`]).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub rebound_globals: BTreeSet<String>,
    /// Whether the module is a test module ([`crate::code_kind::is_test_module`]): its
    /// `rebound_globals` rebind the names for test code alone, since production code never runs
    /// a test's store or patch (`ProjectDecls::rebound_in_tests`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub test_module: bool,
    /// The `__getattr__` of other modules this module loads, by the fqn its imports give it
    /// (`keys.__getattr__`, `from keys import __getattr__`): it may call the hook for a name
    /// the hook's module binds ([`ProjectDecls::rebound_by_getattr`]).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub getattr_loads: BTreeSet<String>,
    /// The names the module binds stay fixed past its `__getattr__` only while Python alone
    /// calls it (`heki_ir::ModuleConstants::getattr_rebinds`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub getattr_rebinds: bool,
    /// The module's own functions and classes, by qualname (`f`, `C`, `C.m`), whose name its
    /// code binds to another object than their `def` or `class` statement: another store of
    /// the module global (also in a function after `global f`, and any name when `globals()`
    /// or `exec` may bind it) or of the class-body name, a deletion of either, or a store of a
    /// function's `__code__` ([`rebound_definitions`]). A call through such a name may run
    /// that object instead ([`ProjectDecls::call_rebound`]). A module global the module body
    /// binds again to named objects only is none: the name holds them ([`Self::aliases`],
    /// [`Self::alias_paths`]).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub rebound_definitions: BTreeSet<String>,
    /// The module's classes and functions whose `class` or `def` statement a function or a
    /// class body runs under a `global` declaration of the name (`global Config`, then
    /// `class Config: ...` in `_define`), by qualname, with the qualname of that scope
    /// ([`made_in`]). CPython names them as module-level definitions, which they are once that
    /// scope has run; the code written in them is that scope's. Boxed: few modules have one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub made_in: Option<Box<BTreeMap<String, String>>>,
    /// What the module's code stores into the globals of other project modules and into the
    /// instances of their classes (`stores::record`). Boxed: most modules store into none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stores_elsewhere: Option<Box<StoresElsewhere>>,
    /// What the module's calls making instances of project classes bind to their read-only
    /// container fields, and its calls and stores to the attributes of private classes their
    /// constructors bind (`fields::field_values`). Boxed: most modules make none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field_values: Option<Box<FieldValues>>,
    /// The types of the module's globals and attributes without what deciding them assumed
    /// reading them, where those differ: they hold once another module stores into the module's
    /// globals or into the instances of its classes (`stores::record`). Boxed: most modules
    /// have none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub store_fallbacks: Option<Box<StoreFallbacks>>,
    /// The module calls `__setstate__` on an object, or reads the method or names it, outside a
    /// `__setstate__` handing its own state on: the state may be anything
    /// ([`ProjectDecls::restores_hold`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub calls_setstate: bool,
    /// Where the module's code makes instances without their `__init__` and stores their
    /// attributes ([`ConstructionFacts`], `stores::record_construction_facts`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub construction: Option<Box<ConstructionFacts>>,
    /// The names a star import of the module binds when the module fixes them: its `__all__`,
    /// bound once to a tuple or an unchanged list of at most 4,096 string literals
    /// (`stores::exported_names`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exports: Option<Box<[String]>>,
    /// The modules the module's runtime star imports name (`from ._utils import *`), in source
    /// order: they bind the names the module binds no other way (`ProjectDecls::star_binding`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub star_imports: Option<Box<[String]>>,
    /// The module's own module-level classes and functions that one of its star imports may bind
    /// again after their statement has run, each with the index in `star_imports` of the first
    /// such import: the first after the name's first binding in the module body, or the first of
    /// all when the body does not bind the name on every path ([`ProjectDecls::late_star_binding`]).
    /// Boxed: few modules star-import after a definition.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub late_stars: Option<Box<BTreeMap<String, u32>>>,
    /// What pytest reads of the module: the fixtures it defines, the names its parametrize
    /// marks name, its `pytest_plugins` ([`fixtures::PytestDecls`]). Boxed: most modules have
    /// none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pytest: Option<Box<fixtures::PytestDecls>>,
    /// The names no statement of the module binds that its `__getattr__` (PEP 562) serves,
    /// where heki follows the hook for that literal name ([`getattr_exports::getattr_exports`]):
    /// another module's `from module import name` or `module.name` reads that
    /// ([`ProjectDecls::served_by_getattr`]). Boxed: few modules have such a hook.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub getattr_exports: Option<Box<GetattrExports>>,
    /// The module-level functions that return a function another module may bind as its
    /// `__getattr__` (`__getattr__, __dir__ = make_hooks(__name__, _EXPORTS)`), by qualname, with
    /// what each such hook serves for the arguments of the call making it
    /// ([`getattr_exports::hook_factories`]). Boxed: few modules have one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hook_factories: Option<Box<BTreeMap<String, Box<[MadeHook]>>>>,
    /// How the module lists the names its own `__getattr__` serves: the names, whether the hook
    /// binds each in the module, its `__dir__` and the module functions returning a list
    /// joining the namespace with a table ([`getattr_exports::lazy_listing`],
    /// [`ProjectDecls::lazy_listing`]). Boxed: few modules have a hook.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lazy_listing: Option<Box<LazyListing>>,
    /// The tables of a module whose only binding behind the IR is its `__getattr__` caching
    /// what it serves (`globals()[name] = value`), which binds no name the module body binds:
    /// [`Self::tables`] as they hold for that hook, read only by [`Self::lazy_listing`].
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub hook_cache_tables: BTreeMap<String, Table>,
    /// The packages whose `__path__` the module changes, by the fqn its imports give them
    /// (`plugins.__path__.append(d)`), or by its own name when it is a package changing its own
    /// (`__path__ = extend_path(__path__, __name__)`), and how
    /// ([`ProjectDecls::holds_modules_starting_with`]). Boxed: few modules change one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path_changes: Option<Box<BTreeMap<String, PathChange>>>,
    /// String constants, by name: module-level names bound once (`KEY = "_key"`,
    /// `KEY: Final = "_key"`), and class-body names declared `ClassVar` or `Final` and bound
    /// once (`KEY: ClassVar[str] = "_key"`), under `Class.KEY`. A constant names an attribute in
    /// `obj.__dict__[KEY]`, `getattr(obj, KEY)`, and `setattr(obj, KEY, v)`, and a key in
    /// `obj.attr[KEY]`, as its literal would. A module-level name bound once to a tuple display
    /// of string constants (`RECORDS = (ORIGIN_KEY, "_number")`) is one too: a loop over it
    /// takes the names of its items, as a loop over the display would.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub str_constants: BTreeMap<String, StrConstant>,
    /// Module-level names bound once to a number or boolean literal (`PAUSE = 0`, `DELAY = 0.5`,
    /// `STRICT = False`), as [`Self::str_constants`] holds the strings.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub literal_constants: BTreeMap<String, LiteralConstant>,
    /// Module-level names the module body binds once, outside a loop, to a value that names a
    /// file ([`names_a_file`]: `DB_PATH = Path(__file__).parent / "app.db"`), with the
    /// conditions of a type variable: neither `exec` / `globals()` nor a star import may rebind
    /// them ([`ProjectDecls::file_constant`]).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub file_constants: BTreeSet<String>,
    /// Module-level names bound once, outside a loop, to a new object of the builtin `object`
    /// (`MISSING = object()`), with the conditions of a string constant: no import binds the
    /// name, and neither `exec` / `globals()` nor a star import may rebind it. Such an object
    /// is equal only to itself, and `copy.deepcopy` makes a new one
    /// ([`ProjectDecls::object_sentinel`]).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub object_sentinels: BTreeSet<String>,
    /// The classes the module registers with `copyreg` (`copyreg.pickle(C, reduce)`,
    /// `copyreg.dispatch_table[C] = reduce`), which `copy.deepcopy` then copies by the
    /// registered function, by the fqn the module's names give them; `*` for a class heki
    /// cannot name ([`ProjectDecls::copy_registered`]).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub copy_registrations: BTreeSet<String>,
    /// The classes the module registers with another class's `register` (`Mapping.register(C)`,
    /// `@Mapping.register`), by the fqn the module's names give the class registered with; `*`
    /// for a class heki cannot name ([`ProjectDecls::implementers`]).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub abc_registrations: BTreeMap<String, BTreeSet<String>>,
    /// What the module binds its globals to (in its body, and in functions declaring them
    /// `global`), for the globals one binding of which is a queue: the join of every binding
    /// (`crate::capacity`). Any other global has an unknown capacity.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub global_capacities: BTreeMap<String, CapacityOf>,
    /// A file of the project that heki could not read or parse: the module exists, and heki
    /// knows nothing it defines ([`Self::unread_module`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unread: bool,
    /// The facts few declarations have ([`SparseDecls`]); `None` when the module has none, so a
    /// module pays one pointer for all of them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sparse: Option<Box<SparseDecls>>,
}

/// What few declarations of a module have, which live in one table of the module rather than in
/// a slot of every declaration ([`ModuleDecls::sparse`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SparseDecls {
    /// The parameters of the module's functions and the fields of its classes ([`InitField`])
    /// annotated `Callable[[A, B], R]` (after `Optional` / `| None` and quotes), of the
    /// definitions [`ModuleDecls::functions`] and [`ModuleDecls::classes`] keep, with the
    /// classes each gives the parameters of a lambda passed there
    /// ([`ModuleDecls::callable_classes`]), sorted by site, owner, and name
    /// ([`ModuleDecls::lambda_classes`] reads them).
    #[serde(default, skip_serializing_if = "<[_]>::is_empty")]
    pub callable_annotations: Box<[CallableAnnotation]>,
    /// The items of parameters the module's functions call (`checks[0](node)`), as
    /// [`FunctionDecl::calls_params`] decides their calls, by function: a call binding a tuple
    /// display there runs the element at the item's position. Sorted by qualname, each
    /// function's items sorted, each once.
    #[serde(default, skip_serializing_if = "<[_]>::is_empty")]
    pub called_items: Box<[FunctionItems]>,
    /// The classes the annotations of the parameters and the return of the module's methods
    /// name, for the methods with such an annotation whose every definition names the same ones,
    /// sorted by qualname ([`ProjectDecls::protocol_implementations`] compares a protocol's
    /// methods with a candidate's).
    #[serde(default, skip_serializing_if = "<[_]>::is_empty")]
    pub method_signature_classes: Box<[SignatureClasses]>,
    /// The module functions whose signature returns the type of their one parameter
    /// ([`identity_annotation`]), sorted by qualname ([`ProjectDecls::identity_typed`]).
    #[serde(default, skip_serializing_if = "<[_]>::is_empty")]
    pub identity_typed: Box<[Box<str>]>,
    /// The parameters of the module functions whose default is a bare name of a module global
    /// ([`heki_ir::ModuleIr::default_globals`]), of the definitions [`ModuleDecls::functions`]
    /// keep, sorted by qualname: a call that leaves one unbound hands the callee that global
    /// ([`ProjectDecls::default_globals`]).
    #[serde(default, skip_serializing_if = "<[_]>::is_empty")]
    pub default_globals: Box<[DefaultGlobals]>,
}

/// The defaults of one function that name module globals ([`SparseDecls::default_globals`]):
/// parameter position and the global's name in the function's module, by position.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DefaultGlobals {
    pub qualname: Box<str>,
    pub params: DefaultParams,
}

/// The parameters of one function whose default names a module global, by position, with the
/// global's name ([`DefaultGlobals::params`]).
pub type DefaultParams = Box<[(u8, Box<str>)]>;

/// The classes the annotations of one method name ([`SparseDecls::method_signature_classes`]):
/// one class, or the members of a union without `None`, and none for an annotation naming no
/// class (`None`, `Any`, a type variable).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignatureClasses {
    pub qualname: Box<str>,
    /// By parameter position, the receiver first.
    pub params: Box<[DeclaredClasses]>,
    pub returns: DeclaredClasses,
}

/// The classes one annotation names ([`SignatureClasses`]).
pub type DeclaredClasses = Box<[Box<str>]>;

/// The items one function calls of its parameters ([`SparseDecls::called_items`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FunctionItems {
    pub qualname: Box<str>,
    pub items: Box<[CalledItem]>,
}

/// The entries of a table ([`ModuleDecls::tables`]): each string key with the type of its value
/// (`None`: unknown), in order.
pub type Table = Box<[(Box<str>, Option<Ty>)]>;

/// What a module's `__getattr__` serves ([`ModuleDecls::getattr_exports`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GetattrExports {
    /// By name, what the hook serves: a named object (`Ty::Ref`: what an import binds, a class
    /// a function the hook calls defines in its body), or a class object that may be a
    /// subclass of the class (`Ty::Class`: what a function annotated `-> type[C]` returns).
    pub served: BTreeMap<String, Ty>,
    /// The module's own globals the hook reads (fqns), the hook's own name among them, and
    /// those the return facts of the functions it calls were inferred from
    /// (`ReturnFact::ty_globals`): another module rebinding one, or storing into one, may make
    /// the hook serve other objects ([`ProjectDecls::getattr_open`]).
    pub globals: Box<[String]>,
    /// The call of a project function the module binds its `__getattr__` to, when that is
    /// where the hook comes from: what it serves is what the function's hook
    /// ([`ModuleDecls::hook_factories`]) serves for the call's arguments
    /// ([`ProjectDecls::served_by_getattr`]), and `served` is empty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub made_by: Option<Box<MadeBy>>,
}

/// How a module lists the names its own `__getattr__` serves ([`ModuleDecls::lazy_listing`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LazyListing {
    /// The names the hook returns a value for, whatever heki knows of the value (empty for a
    /// hook a factory makes, [`ProjectDecls::lazy_listing`] reads those).
    #[serde(default, skip_serializing_if = "<[String]>::is_empty")]
    pub served: Box<[String]>,
    /// The hook binds the name it serves in the module before every `return` of a value
    /// (`globals()[name] = value`, `setattr(sys.modules[__name__], name, value)`): a name read
    /// once is then a global of the module.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub binds_served: bool,
    /// The hook, or a module function it calls, may call `warn` (`warnings.warn`): a name it
    /// serves may be a deprecated one, which a listing leaves out on purpose.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub warns: bool,
    /// The statement binding the module's literal `__all__` ([`ModuleDecls::exports`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub all: Option<Span>,
    /// The module's own globals the hook reads (fqns), the hook's own name among them: another
    /// module rebinding one, or storing into one (its table), may make the hook serve other
    /// names ([`ProjectDecls::getattr_open`]). Empty for a hook a factory makes, whose globals
    /// [`GetattrExports`] holds.
    #[serde(default, skip_serializing_if = "<[String]>::is_empty")]
    pub globals: Box<[String]>,
    /// The list joins of the namespace with a table that `__dir__` or another module
    /// function returns.
    #[serde(default, skip_serializing_if = "<[DirListing]>::is_empty")]
    pub listings: Box<[DirListing]>,
}

/// A list a module function returns that joins the module's namespace (`globals()`) with a
/// table of names (`sorted([*globals(), *_LAZY])`, `list(globals()) + __all__`), each element
/// kept as many times as it occurs ([`LazyListing::listings`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirListing {
    /// The function's qualname (`__dir__`).
    pub function: String,
    /// The list display or concatenation joining them.
    pub span: Span,
    /// The module global holding the table: a table ([`ModuleDecls::tables`]) or the literal
    /// `__all__` ([`ModuleDecls::exports`]).
    pub table: String,
    /// The prefixes of the names a filter on the way to the `return` drops
    /// (`[n for n in [*globals(), *_LAZY] if not n.startswith("_")]`).
    #[serde(default, skip_serializing_if = "<[String]>::is_empty")]
    pub dropped_prefixes: Box<[String]>,
}

/// What [`ProjectDecls::lazy_listing`] gives for a module.
pub struct LazyModule<'p> {
    pub listing: &'p LazyListing,
    /// The listings of [`LazyListing::listings`] whose table no other module changes.
    pub listings: Vec<&'p DirListing>,
    /// [`LazyListing::all`], unless another module changes `__all__`.
    pub all: Option<Span>,
    /// The names the hook serves: its own, or those the hook a factory makes serves for the
    /// call's arguments.
    pub served: Vec<String>,
}

impl LazyModule<'_> {
    /// The names the listed table holds ([`DirListing::table`]).
    pub fn table_names<'m>(&self, m: &'m ModuleDecls, table: &str) -> Vec<&'m str> {
        if table == "__all__" {
            return (m.exports.iter().flat_map(|e| e.iter()))
                .map(String::as_str)
                .collect();
        }
        let entries = (m.table_or_keys(table)).or_else(|| m.hook_cache_tables.get(table));
        (entries.into_iter().flat_map(|e| e.iter()))
            .map(|(key, _)| &**key)
            .collect()
    }
}

/// The call making a module's `__getattr__` ([`GetattrExports::made_by`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MadeBy {
    /// The function called, by the fqn the module's names give it.
    pub factory: String,
    /// Which item of the tuple the call returns is the hook (`hooks[0]`, the first target of
    /// an unpacking), `None` for the value itself.
    pub item: Option<u8>,
    pub args: Vec<HookArg>,
    pub kwargs: Vec<(String, HookArg)>,
}

/// An argument of the call making a module's `__getattr__`, as far as the hook may read it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum HookArg {
    /// A global of the module, by its name: the hook reads it as a table when it is one
    /// ([`ModuleDecls::tables`]).
    Global(String),
    /// A literal (`False`, `None`).
    Literal(ConstLiteral),
    /// Any other value (`__name__`).
    Other,
}

/// What a function a factory returns serves once a module binds it as its `__getattr__`
/// ([`ModuleDecls::hook_factories`]): under the keys of the table the factory takes, what each
/// key's value is or what calling it gives, and under the literal names its own code decides,
/// what [`GetattrExports::served`] would say.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MadeHook {
    /// Which item of the tuple the factory returns the hook is, `None` for the value itself.
    pub item: Option<u8>,
    /// The factory's parameter holding the table the hook reads by the name, and what it gives
    /// for a key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub table: Option<(HookParam, KeyServes)>,
    /// What the hook serves under the literal names its code decides.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub served: BTreeMap<String, Ty>,
    /// The literal names the hook's tests or its own tables name: the hook may treat a key of
    /// the factory's table among them otherwise than the other keys, so such a key gets nothing.
    #[serde(default, skip_serializing_if = "<[String]>::is_empty")]
    pub literals: Box<[String]>,
    /// The factory's parameters that guard a store of the hook (`if cache: setattr(module,
    /// name, value)`, which may bind the name in the module).
    #[serde(default, skip_serializing_if = "<[HookParam]>::is_empty")]
    pub guards: Box<[HookParam]>,
    /// The combinations of [`Self::guards`], as bit sets of their positions, that reach a
    /// store when taken together (`if cache: if enabled: setattr(...)` is the pair): the hook
    /// serves only when the call binds to a false literal at least one guard of each.
    #[serde(default, skip_serializing_if = "<[u32]>::is_empty")]
    pub storing: Box<[u32]>,
    /// The globals of the factory's module the hook and the factory read (fqns), the factory
    /// among them ([`GetattrExports::globals`]).
    pub globals: Box<[String]>,
    /// The hook may call `warn` (`warnings.warn`): a name it serves may be a deprecated one.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub warns: bool,
}

/// What a hook made by a factory serves under a key of the factory's table
/// ([`MadeHook::table`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum KeyServes {
    /// The key's value.
    Value,
    /// What calling the key's value gives.
    Called,
}

/// A parameter of a hook factory ([`MadeHook`]): what a call binds it to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HookParam {
    pub position: u8,
    pub name: String,
    pub pos_only: bool,
    pub kw_only: bool,
    /// The default when it is a literal.
    pub default: Option<ConstLiteral>,
}

/// How a module changes the `__path__` of a package, the directories Python finds the modules
/// under the package in, which start as the package's own directory
/// ([`ModuleDecls::path_changes`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PathChange {
    /// Directories after the package's own (`__path__.append(d)`, `__path__ += [d]`,
    /// `pkgutil.extend_path`, `pkg_resources.declare_namespace`): a module the package's own
    /// directory holds is still found there first; any other name may be found outside the
    /// project.
    Appended,
    /// Any other change, or a use heki does not follow (`__path__.insert(0, d)`, `__path__ =
    /// [d]`, the list handed to a function): any module under the package may be found outside
    /// the project.
    Replaced,
}

/// A number or boolean constant of a module ([`ModuleDecls::literal_constants`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiteralConstant {
    /// A `Bool`, `Int`, or `Float` literal.
    pub value: heki_ir::ConstLiteral,
    /// As [`StrConstant::rebindable`].
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub rebindable: bool,
}

/// A string constant of a module or class ([`ModuleDecls::str_constants`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StrConstant {
    pub value: StrValue,
    /// A name without `Final`: another module rebinding it (`keys.KEY = "x"`,
    /// `Keys.KEY = "x"`, [`ProjectDecls::rebound_elsewhere`]) makes it no constant.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub rebindable: bool,
    /// A class-body name declared `Final` without `ClassVar`: in a class whose annotations
    /// declare instance fields (a dataclass, a class a `dataclass_transform` builds) it is a
    /// field, which each instance holds itself ([`ProjectDecls::field_defaults`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub declares_field: bool,
}

/// What a string constant is bound to ([`StrConstant`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum StrValue {
    /// `KEY = "_key"`; a module-level one shares its text with the module's constants
    /// (`heki_ir::ModuleConstants::strs`), and with the names bound to it there.
    Literal(Arc<str>),
    /// `KEY = OTHER` / `KEY = keys.OTHER`: the fully qualified name of the constant it is
    /// bound to, resolved within the module (chased by [`ProjectDecls::str_constant`]).
    Alias(String),
    /// `RECORDS = (ORIGIN_KEY, "_number")`, a module-level tuple display: its items in order,
    /// each a literal or an alias ([`ProjectDecls::str_tuple`]). A module-level tuple of
    /// literals shares its texts with the module's constants
    /// (`heki_ir::ModuleConstants::str_tuples`).
    Tuple(Box<[StrValue]>),
}

impl StrValue {
    /// The text of a literal, which a constant bound to a tuple or another name is not.
    fn text(&self) -> Option<&str> {
        match self {
            Self::Literal(v) => Some(v),
            _ => None,
        }
    }
}

impl ModuleDecls {
    /// [`Self::rebound_globals`] when the module is a test module as `test_module` says, and
    /// none otherwise.
    fn rebound_globals_if(&self, test_module: bool) -> &BTreeSet<String> {
        static NONE: BTreeSet<String> = BTreeSet::new();
        if self.test_module == test_module {
            &self.rebound_globals
        } else {
            &NONE
        }
    }

    /// `path`, a qualname in this module, as the qualname of the class or function it names: a
    /// class member reached by the mangled name its class holds it under (`Parser._Parser__run`)
    /// is the definition written with the private name (`def __run`, qualname `Parser.__run`).
    fn definition_path<'p>(&self, path: &'p str) -> Cow<'p, str> {
        // Every lookup of a definition comes here, and few modules define a private member.
        if !self.private_members {
            return Cow::Borrowed(path);
        }
        let defines = |q: &str| self.functions.contains_key(q) || self.classes.contains_key(q);
        if defines(path) {
            return Cow::Borrowed(path);
        }
        match mangling::source_path(path) {
            Some(written) if defines(&written) => Cow::Owned(written),
            _ => Cow::Borrowed(path),
        }
    }

    /// The fqn the runtime import of `name` binds, when nothing else in the module binds the
    /// name ([`Self::rebound_imports`]): reading it gives what the import bound.
    pub fn fixed_import(&self, name: &str) -> Option<&String> {
        self.imports.get(name).filter(|_| {
            !self
                .rebound_imports
                .as_ref()
                .is_some_and(|names| names.contains(name))
        })
    }

    /// The fqn the dotted name `text` reads through a runtime import of the module that no
    /// statement rebinds (`pydantic.Field` after `import pydantic`, `pd.Field` after `import
    /// pydantic as pd`): [`Self::fixed_import`] of its first name, the rest appended.
    pub fn fixed_import_dotted(&self, text: &str) -> Option<String> {
        let (head, rest) = text.split_once('.').unwrap_or((text, ""));
        let target = self.fixed_import(head)?;
        Some(match rest {
            "" => target.clone(),
            _ => format!("{target}.{rest}"),
        })
    }

    /// The fqn a function of the module reads as the global `name`: what its runtime import
    /// binds ([`Self::fixed_import`]), or the module's own global (`ReturnFact::ty_globals`).
    pub fn global_read(&self, name: &str) -> String {
        self.fixed_import(name)
            .cloned()
            .unwrap_or_else(|| format!("{}.{name}", self.module_name))
    }

    /// The table the global `name` holds ([`Self::tables`]), or its keys alone
    /// ([`Self::key_tables`]).
    pub fn table_or_keys(&self, name: &str) -> Option<&Table> {
        self.tables.get(name).or_else(|| self.key_tables.get(name))
    }

    /// Whether a statement of the module itself binds the module global `name` at run time: an
    /// import, a `def` or `class` statement, a module alias, or any other store or deletion.
    /// An `if TYPE_CHECKING:` import never runs, so a name only such imports bind
    /// ([`Self::type_checking_only`]) is unbound at run time.
    pub fn binds(&self, name: &str) -> bool {
        self.imports.contains_key(name)
            || self.aliases.contains_key(name)
            || self.classes.contains_key(name)
            || self.functions.contains_key(name)
            || (self.unknown_globals.contains(name) && !self.type_checking_only.contains(name))
    }

    /// Whether the module may bind its global `name` at run time: a statement of its own binds
    /// it ([`Self::binds`]), or one of its star imports may.
    pub fn may_bind(&self, name: &str) -> bool {
        self.binds(name) || self.star_imports.is_some()
    }

    /// Whether the module's code reads its global `name` as the builtin of that name: no
    /// statement of the module binds the name at run time ([`Self::binds`]), and no star
    /// import may.
    pub fn reads_builtin(&self, name: &str) -> bool {
        !self.unread && self.star_imports.is_none() && !self.binds(name)
    }

    /// What the `if TYPE_CHECKING:` import of `name` binds when no statement of the module binds
    /// the name at run time: a type checker reads `from module import name` elsewhere as that
    /// ([`Chase::reads_type_checking`]).
    pub(crate) fn type_checking_binding(&self, name: &str) -> Option<&String> {
        self.type_checking_imports
            .get(name)
            .filter(|_| self.type_checking_only.contains(name))
    }

    /// The declarations of a module heki could not read or parse: none. A name under it is
    /// unresolved ([`ProjectDecls::outside`]), never looked up in the catalog: the module may
    /// shadow a module the catalog lists, as any project module does.
    pub fn unread_module(module_name: &str, is_package: bool) -> Self {
        Self {
            module_name: module_name.to_owned(),
            is_package,
            unread: true,
            ..Self::default()
        }
    }

    /// An approximation of the pass-1 declarations these were completed from
    /// (`project_decls_for`): without the inferred instance attribute and module global types,
    /// the queue capacities, and the offloading decorators resolved through the project
    /// (`FunctionDecl::offloaded_by`), and with the bases completion named through it (a
    /// catalog class a project module re-exports). The parameters the functions call
    /// (`FunctionDecl::calls_params`, `awaits_params`, `calls_members`) and the annotated stores
    /// of the classes (`ClassDecl::annotated_stores`) stay as completion left them: pass 1 of
    /// the module's text has only the functions' own calls and no annotated stores.
    pub fn structural(&self) -> Self {
        let mut out = self.clone();
        out.construction = None;
        for class in out.classes.values_mut() {
            class.attr_types.clear();
            class.attr_stores = Box::default();
            class.stores_any_attr = false;
            class.adds_unnamed_attrs = false;
            class.restores_state = false;
            class.restore_stores = None;
            class.in_place_attrs = Box::default();
            class.unowned_attrs = Box::default();
            class.attr_capacities.clear();
        }
        for function in out.functions.values_mut() {
            function.offloaded_by = None;
            function.state_keys = StateKeys::Open;
            if function.forwards.is_some() {
                function.returns_param = None;
            }
        }
        out.global_types.clear();
        out.tables.clear();
        out.key_tables.clear();
        out.hook_cache_tables.clear();
        out.declared_items.clear();
        out.stores_elsewhere = None;
        out.field_values = None;
        out.store_fallbacks = None;
        out.global_capacities.clear();
        out
    }

    /// Whether the decorator `text` of a function of this module is one of `names`
    /// (`cached_property`, `lru_cache`, ...) by the last name of the symbol its head is bound
    /// to ([`Self::decorator_symbol`]), on the branches of a conditional one that `branches`
    /// takes: an alias counts by that symbol's last name (`from functools import
    /// cached_property as cached`, `cached = functools.cached_property`); an object the module
    /// binds itself is none of `names` (an identity `def cache(fn)` caches nothing).
    pub fn decorator_is(&self, text: &str, names: &[&str], branches: heki_ast::Branches) -> bool {
        branches.hold(text, |_, _, branch| {
            self.decorator_symbol(branch)
                .is_some_and(|s| names.contains(&s.rsplit('.').next().unwrap_or(&s)))
        })
    }

    /// The symbol the head of the decorator `text` is bound to at module scope: through this
    /// module's imports and aliases (`typing.final` of `@final` after `from typing import
    /// final`, of `@t.final` after `import typing as t`), and a builtin for a name no statement
    /// of the module binds (`builtins.staticmethod`, also a name only a star import may bind);
    /// `None` for an object the module binds itself (a class or function it defines, any other
    /// store of the name).
    pub fn decorator_symbol(&self, text: &str) -> Option<String> {
        let (head, _) = decorator_parts(text);
        if head.is_empty() {
            return None;
        }
        let first = head.split('.').next().unwrap_or(head);
        if self.imports.contains_key(first) || self.aliases.contains_key(first) {
            self.resolve_dotted(head, false)
        } else if self.binds(first) {
            None
        } else {
            Some(format!("builtins.{head}"))
        }
    }

    /// The object the dotted name `text` reads at module scope ([`Self::lookup`]).
    /// `type_checking` also consults `if TYPE_CHECKING:` imports.
    pub(crate) fn resolve_dotted(&self, text: &str, type_checking: bool) -> Option<String> {
        self.lookup(text, type_checking, &LocalNames::default())
            .object()
    }

    /// What the dotted name `text` reads, in a function that binds `locals` itself
    /// ([`TypeCtx::local_names`]): the function's own binding of its first name, then the
    /// module's (runtime imports, `if TYPE_CHECKING:` ones with `type_checking`, aliases, local
    /// definitions, any other store), then a builtin class. A binding of the module or the
    /// function shadows the builtin of the same name, whether or not heki knows its object.
    fn lookup(&self, text: &str, type_checking: bool, locals: &LocalNames) -> NameBinding {
        let (first, rest) = match text.split_once('.') {
            Some((f, r)) => (f, Some(r)),
            None => (text, None),
        };
        let join = |base: &str| match rest {
            Some(r) => NameBinding::Object(format!("{base}.{r}")),
            None => NameBinding::Object(base.to_owned()),
        };
        if let Some(local) = locals.binding(first) {
            return local.map_or(NameBinding::Unknown, join);
        }
        // One of several objects, by the path the module body took ([`Self::alias_paths`]).
        if self.alias_paths.contains_key(first) {
            return NameBinding::Unknown;
        }
        if let Some(t) = self.imports.get(first) {
            return join(t);
        }
        if type_checking && let Some(t) = self.type_checking_imports.get(first) {
            return join(t);
        }
        if let Some(t) = self.aliases.get(first) {
            return join(t);
        }
        if self.classes.contains_key(first) || self.functions.contains_key(first) {
            return NameBinding::Object(format!("{}.{text}", self.module_name));
        }
        if self.unknown_globals.contains(first) {
            return NameBinding::Unknown;
        }
        if rest.is_none() && is_builtin_type(first) {
            return NameBinding::Object(format!("builtins.{first}"));
        }
        NameBinding::Unbound
    }

    /// The name of the `typing` / `typing_extensions` object the annotation name `head` reads
    /// (`Optional` for `Optional`, `t.Optional` or `Opt` after `from typing import Optional as
    /// Opt`), or the name itself when nothing binds it (`"Optional[Model]"` without the import):
    /// `None` when it reads any other object, or one heki does not know.
    fn typing_name(&self, head: &str, locals: &LocalNames) -> Option<String> {
        match self.lookup(head, true, locals) {
            NameBinding::Object(fqn) => fqn
                .strip_prefix("typing.")
                .or_else(|| fqn.strip_prefix("typing_extensions."))
                .map(str::to_owned),
            NameBinding::Unbound => Some(head.rsplit('.').next().unwrap_or(head).to_owned()),
            NameBinding::Unknown => None,
        }
    }

    /// The type an annotation names (receiver typing): a class with the arguments of a known
    /// generic container (`list[Model]`, `Mapping[str, Model]`, `tuple[Model, int]`,
    /// `Iterator[Model]`), or the class object `type[Model]` / `typing.Type[Model]` names, after
    /// `Optional` / `| None` / `Annotated` / `Final` / `ClassVar` / `Required` / `NotRequired` /
    /// `ReadOnly` and quotes. An unresolved name of a `typing` generic counts as that generic
    /// (`"Iterable[Model]"` without the import).
    pub fn resolve_annotation_ty(&self, text: &str) -> Option<Ty> {
        self.resolve_annotation_ty_in(text, &LocalNames::default())
    }

    /// The parameters of the `Callable[[P, Q], R]` that `annotation` names, after `Final`,
    /// `Annotated`, `ClassVar`, `Optional`, `| None`, and quotes. `None` for `Callable[..., R]`.
    pub(crate) fn callable_params<'t>(&self, annotation: &'t str) -> Option<Vec<&'t str>> {
        let locals = LocalNames::default();
        // The class an annotation head names, `typing` and `collections.abc` names by their name.
        let head_class = |head: &str| match self.resolve_type_head(head, &locals) {
            NameBinding::Object(class) => Some(
                (class.strip_prefix("typing."))
                    .or_else(|| class.strip_prefix("collections.abc."))
                    .map_or(class.clone(), str::to_owned),
            ),
            NameBinding::Unbound | NameBinding::Unknown => None,
        };
        let unwrapped = |mut t: &'t str| loop {
            t = unquote(t);
            let mut alternatives = split_top_level(t, '|');
            alternatives.retain(|a| *a != "None");
            if let [only] = alternatives.as_slice()
                && *only != t
            {
                t = only;
                continue;
            }
            match subscript(t) {
                Some((head, inner))
                    if matches!(
                        self.typing_name(head, &locals).as_deref(),
                        Some("Final" | "Annotated" | "ClassVar" | "Optional")
                    ) =>
                {
                    t = first_arg(inner);
                }
                _ => return t,
            }
        };
        let t = unwrapped(annotation);
        let (head, inner) = subscript(t)?;
        if head_class(head)? != "Callable" {
            return None;
        }
        let params = *split_top_level(inner, ',').first()?;
        let params = params.strip_prefix('[')?.strip_suffix(']')?;
        let params: Vec<&str> = (split_top_level(params, ',').into_iter())
            .map(unquote)
            .filter(|p| !p.is_empty())
            .collect();
        (!params.is_empty()).then_some(params)
    }

    /// The classes the annotation `Callable[[A, B], R]` of a parameter gives the parameters of a
    /// lambda passed there, by position ([`Self::callable_params`]): `None` where a position
    /// names no type, and `None` for an annotation giving none.
    pub(crate) fn callable_classes(&self, annotation: &str) -> Option<CallableClasses> {
        let classes: CallableClasses = (self.callable_params(annotation)?.into_iter())
            .map(|p| self.resolve_annotation_ty(p))
            .collect();
        classes.iter().any(Option::is_some).then_some(classes)
    }

    /// The classes the `Callable[[A, B], R]` annotation of the parameter or field `name` of the
    /// module's function or class `owner` gives the parameters of a lambda passed there (empty
    /// for another annotation).
    pub(crate) fn lambda_classes(
        &self,
        site: CallableSite,
        owner: &str,
        name: &str,
    ) -> CallableClasses {
        let annotations = self
            .sparse
            .as_deref()
            .map_or(&[][..], |s| &s.callable_annotations);
        let at = annotations
            .binary_search_by(|a| (a.site, &*a.owner, &*a.name).cmp(&(site, owner, name)));
        at.map_or_else(
            |_| CallableClasses::default(),
            |i| annotations[i].classes.clone(),
        )
    }

    /// The items the function `qualname` calls of its parameters ([`SparseDecls::called_items`]).
    pub(crate) fn calls_items(&self, qualname: &str) -> &[CalledItem] {
        let all = self.sparse.as_deref().map_or(&[][..], |s| &s.called_items);
        all.binary_search_by(|f| (*f.qualname).cmp(qualname))
            .map_or(&[], |i| &all[i].items)
    }

    /// Set the items the functions call of their parameters ([`SparseDecls::called_items`]),
    /// given by function in sorted order.
    pub(super) fn set_called_items(
        &mut self,
        by_function: impl IntoIterator<Item = FunctionItems>,
    ) {
        let all: Box<[FunctionItems]> = by_function.into_iter().collect();
        if !all.is_empty() {
            self.sparse.get_or_insert_with(Box::default).called_items = all;
        }
    }

    /// [`SparseDecls::method_signature_classes`] of the method `qualname`.
    pub(crate) fn signature_classes(&self, qualname: &str) -> Option<&SignatureClasses> {
        let all = self
            .sparse
            .as_deref()
            .map_or(&[][..], |s| &s.method_signature_classes);
        let at = all.binary_search_by(|m| (*m.qualname).cmp(qualname)).ok()?;
        Some(&all[at])
    }

    /// Add `found` to [`SparseDecls::callable_annotations`], keeping them sorted.
    fn add_callable_annotations(&mut self, found: impl IntoIterator<Item = CallableAnnotation>) {
        let mut found = found.into_iter().peekable();
        if found.peek().is_none() {
            return;
        }
        let sparse = self.sparse.get_or_insert_with(Box::default);
        let mut all = Vec::from(std::mem::take(&mut sparse.callable_annotations));
        all.extend(found);
        all.sort_by(|a, b| (a.site, &a.owner, &a.name).cmp(&(b.site, &b.owner, &b.name)));
        sparse.callable_annotations = all.into_boxed_slice();
    }

    /// [`Self::resolve_annotation_ty`] for an annotation of a local of a function that binds
    /// `locals` itself ([`TypeCtx::local_names`]): every name it reads is looked up by
    /// [`Self::lookup`].
    pub(crate) fn resolve_annotation_ty_in(&self, text: &str, locals: &LocalNames) -> Option<Ty> {
        let t = unquote(text);
        let mut parts = split_top_level(t, '|');
        if parts.len() > 1 {
            parts.retain(|p| *p != "None");
            return self.union_annotation(&parts, locals);
        }
        let Some((head, inner)) = subscript(t) else {
            // `typing.Self` (also unimported, in a string annotation): the receiver's type.
            if self.typing_name(t, locals).as_deref() == Some("Self") {
                return Some(Ty::SelfType);
            }
            if let Some(named) = self.module_type_name(t, locals) {
                return Some(named.clone());
            }
            return self
                .resolve_type_head(t, locals)
                .object()
                .filter(|c| !special_form(c))
                .map(Ty::inst);
        };
        match self.typing_name(head, locals).as_deref() {
            Some(
                "Optional" | "Annotated" | "Final" | "ClassVar" | "Required" | "NotRequired"
                | "ReadOnly",
            ) => return self.resolve_annotation_ty_in(first_arg(inner), locals),
            Some("Union") => {
                let mut members = split_top_level(inner, ',');
                members.retain(|p| *p != "None");
                return self.union_annotation(&members, locals);
            }
            _ => {}
        }
        if self.is_type_form(head, locals) {
            // Whether `C` is a project class, and which, is decided across the project
            // (`ProjectDecls::declared_ty`).
            let class = self
                .resolve_annotation_ty_in(first_arg(inner), locals)?
                .obj()?
                .class
                .clone();
            return Some(Ty::Class(class));
        }
        let class = match self.resolve_type_head(head, locals) {
            NameBinding::Object(class) => class,
            NameBinding::Unbound => typing_generic(head.rsplit('.').next().unwrap_or(head))?,
            NameBinding::Unknown => return None,
        };
        if special_form(&class) {
            return None;
        }
        let args = split_top_level(inner, ',');
        let args = match generic(&class) {
            // Whether the class is a project class with type parameters is decided across the
            // project (`ProjectDecls::declared_ty`).
            None => Args::type_args(
                args.iter()
                    .map(|a| match self.admits_none(a) {
                        true => Elem::Unknown,
                        false => Elem::of(self.resolve_annotation_ty(a)),
                    })
                    .collect(),
            ),
            Some(kind) => crate::types::generic_args(
                kind,
                &args,
                |a| Elem::of(self.resolve_annotation_ty_in(a, locals)),
                // A result that may be `None` is no instance of a class, though the annotation
                // reads `T | None` as `T`.
                |result| match self.admits_none_in(result, locals) {
                    true => Args::None,
                    false => Args::returns(self.resolve_annotation_ty_in(result, locals)),
                },
            ),
        };
        Some(Ty::container(&class, args))
    }

    /// The type the module's name `text` names ([`Self::type_names`]), unless the function
    /// binds the name itself (`locals`).
    fn module_type_name<'s>(&'s self, text: &str, locals: &'s LocalNames) -> Option<&'s Ty> {
        if locals.shadows(text) {
            return locals.type_param(text);
        }
        self.type_names.get(text)
    }

    /// The names the annotations of the parameters and the return of `f` read before the
    /// module's ([`LocalNames`]): the PEP 695 type parameters of its definition and of the
    /// definitions around it ([`IrFunction::type_params`]). A type parameter stands for a
    /// subtype of its bound, or of one of its constraints, so an annotation naming it names
    /// that type, as it names a module's `TypeVar(..., bound=...)`
    /// ([`type_names::type_names`]). One without a bound, or whose bound may be `None`, names
    /// no class.
    pub(crate) fn signature_names(&self, f: &IrFunction) -> LocalNames {
        let mut names = LocalNames::default();
        for tp in &f.type_params {
            let parts: Vec<&str> = tp.bounds.iter().map(String::as_str).collect();
            let bound = (!parts.is_empty() && !parts.iter().any(|p| self.admits_none(p)))
                .then(|| self.union_annotation(&parts, &LocalNames::default()))
                .flatten();
            if let Some(ty) = bound {
                names.1.insert(tp.name.clone(), ty);
            }
            names.0.insert(tp.name.clone(), None);
        }
        names
    }

    /// The class the annotation of the parameter `p` of `f` names, when it names one class and
    /// does not allow `None` ([`Self::admits_none`]: also through a nullable type alias, one an
    /// import names too ([`ProjectDecls::nullable_type_name`]), or an `Optional` imported under
    /// another name): under R2 the parameter's object is an instance of it or of a subclass.
    /// `None` for `*args` and `**kwargs`, whose annotation types their items.
    pub fn param_class(
        &self,
        project: &ProjectDecls,
        f: &IrFunction,
        p: &heki_ir::ParamInfo,
    ) -> Option<String> {
        let text = (p.annotation.as_deref())
            .filter(|t| !p.is_vararg && !p.is_kwarg && !self.admits_none(t))?;
        let ty = self.resolve_signature_ty(f, text)?;
        if ty
            .obj()
            .is_some_and(|o| project.nullable_type_name(&o.class))
        {
            return None;
        }
        match project.declared_ty(&ty)? {
            Ty::Inst(o) => Some(o.class),
            _ => None,
        }
    }

    /// [`Self::resolve_annotation_ty`] of an annotation of a parameter or of the return of `f`
    /// ([`Self::signature_names`]).
    pub(crate) fn resolve_signature_ty(&self, f: &IrFunction, text: &str) -> Option<Ty> {
        if f.type_params.is_empty() {
            return self.resolve_annotation_ty(text);
        }
        self.resolve_annotation_ty_in(text, &self.signature_names(f))
    }

    /// The [`TypePredicate`] the return annotation `text` of `f` declares: `TypeIs[T]` or
    /// `TypeGuard[T]`, with `T` a class, a union of classes, `None`, or an alias of one. `None`
    /// for any other annotation, and for a `T` with a member heki cannot resolve (`Svc |
    /// Literal[False] | None` says nothing of `Svc` or `None`). A false `TypeIs` rules `T` out
    /// only when `T` names whole classes ([`Self::names_whole_classes`]): one that is false for
    /// `Box[int]` leaves a `Box[str]`.
    pub(crate) fn type_predicate(&self, f: &IrFunction, text: &str) -> Option<TypePredicate> {
        let (head, inner) = subscript(unquote(text))?;
        let locals = self.signature_names(f);
        let narrows_false = match self.typing_name(head, &locals)?.as_str() {
            "TypeIs" => true,
            "TypeGuard" => false,
            _ => return None,
        };
        let text = first_arg(inner);
        let tested = match unquote(text) {
            "None" => None,
            _ => Some(self.resolve_annotation_ty_in(text, &locals)?),
        };
        Some(TypePredicate {
            tested,
            none: self.admits_none_in(text, &locals),
            narrows_false: narrows_false && self.names_whole_classes(text, &locals),
        })
    }

    /// Whether the annotation `text` names whole classes only: `None` and names of classes, also
    /// in a union or under `Optional`. Not a class with type arguments
    /// (`Box[int]`, `list[str]`), a type alias or type parameter of the module or the function,
    /// or a special form: an instance of the class may be no instance of such a type.
    fn names_whole_classes(&self, text: &str, locals: &LocalNames) -> bool {
        let t = unquote(text);
        let parts = split_top_level(t, '|');
        if parts.len() > 1 {
            return parts.iter().all(|p| self.names_whole_classes(p, locals));
        }
        let Some((head, inner)) = subscript(t) else {
            return t == "None"
                || (!locals.shadows(t)
                    && !self.type_names.contains_key(t)
                    && self
                        .resolve_type_head(t, locals)
                        .object()
                        .is_some_and(|c| !special_form(&c)));
        };
        match self.typing_name(head, locals).as_deref() {
            Some("Optional") => self.names_whole_classes(inner, locals),
            Some("Union") => split_top_level(inner, ',')
                .iter()
                .all(|p| self.names_whole_classes(p, locals)),
            _ => false,
        }
    }

    /// Whether the type the annotation `text` names may be `None`: `None`, a union with a member
    /// that may be (`T | None`, `Optional[T]`, `Union[T, None]`), what the qualifiers
    /// [`Self::resolve_annotation_ty`] looks through wrap, and a name of the module whose type
    /// may be ([`Self::nullable_type_names`]; one an import names is
    /// [`ProjectDecls::nullable_type_name`]).
    pub(crate) fn admits_none(&self, text: &str) -> bool {
        self.admits_none_in(text, &LocalNames::default())
    }

    /// [`Self::admits_none`] for an annotation of a local of a function that binds `locals`
    /// itself ([`TypeCtx::local_names`]).
    fn admits_none_in(&self, text: &str, locals: &LocalNames) -> bool {
        let t = unquote(text);
        let parts = split_top_level(t, '|');
        if parts.len() > 1 {
            return parts.iter().any(|p| self.admits_none_in(p, locals));
        }
        let Some((head, inner)) = subscript(t) else {
            return t == "None" || (!locals.shadows(t) && self.nullable_type_names.contains(t));
        };
        match self.typing_name(head, locals).as_deref() {
            Some("Optional") => true,
            Some("Union") => split_top_level(inner, ',')
                .iter()
                .any(|m| self.admits_none_in(m, locals)),
            Some("Annotated" | "Final" | "ClassVar" | "Required" | "NotRequired" | "ReadOnly") => {
                self.admits_none_in(first_arg(inner), locals)
            }
            _ => false,
        }
    }

    /// The members of a union annotation other than `None`: one type, or instances of at most
    /// [`crate::types::MAX_DECLARED_UNION`] classes.
    fn union_annotation(&self, members: &[&str], locals: &LocalNames) -> Option<Ty> {
        if let [one] = members {
            return self.resolve_annotation_ty_in(one, locals);
        }
        let mut objs = Vec::new();
        for m in members {
            let t = self.resolve_annotation_ty_in(m, locals)?;
            if t.members().is_empty() {
                return None;
            }
            objs.extend(t.members().iter().cloned());
        }
        Ty::of_declared(objs)
    }

    /// Whether the subscripted head `head` is `type` or `typing.Type` (an unresolved `Type`
    /// counts, as an unresolved `typing` generic does).
    fn is_type_form(&self, head: &str, locals: &LocalNames) -> bool {
        match self.lookup(head, true, locals) {
            NameBinding::Object(fqn) => matches!(
                fqn.as_str(),
                "builtins.type" | "typing.Type" | "typing_extensions.Type"
            ),
            NameBinding::Unbound => matches!(head, "type" | "Type"),
            NameBinding::Unknown => false,
        }
    }

    /// The class the annotation name `head` reads ([`Self::lookup`]), with the `typing` aliases
    /// of builtin containers (`List`, `Dict`, ...) read as those containers, also when nothing
    /// binds the name.
    fn resolve_type_head(&self, head: &str, locals: &LocalNames) -> NameBinding {
        if head.is_empty()
            || head == "None"
            || !head
                .chars()
                .all(|c| c.is_alphanumeric() || c == '_' || c == '.')
        {
            return NameBinding::Unknown;
        }
        let builtin = |b: &str| NameBinding::Object(format!("builtins.{b}"));
        match self.lookup(head, true, locals) {
            NameBinding::Object(r) => match r.strip_prefix("typing.").and_then(typing_alias) {
                Some(b) => builtin(b),
                None => NameBinding::Object(r),
            },
            NameBinding::Unbound => match typing_alias(head.rsplit('.').next().unwrap_or(head)) {
                Some(b) => builtin(b),
                None => NameBinding::Unbound,
            },
            NameBinding::Unknown => NameBinding::Unknown,
        }
    }
}

/// The builtin container a `typing` alias names (`Dict` and `DefaultDict` read as `dict`).
fn typing_alias(name: &str) -> Option<&'static str> {
    match name {
        "List" => Some("list"),
        "Dict" | "DefaultDict" | "OrderedDict" => Some("dict"),
        "Set" => Some("set"),
        "FrozenSet" => Some("frozenset"),
        "Tuple" => Some("tuple"),
        _ => None,
    }
}

/// A `typing` special form that names no class of instances (`Final` and `ClassVar` without an
/// argument take their type from the value; `TypeAlias` declares a type, not an instance).
fn special_form(class: &str) -> bool {
    const FORMS: &[&str] = &[
        "Annotated",
        "ClassVar",
        "Final",
        "Literal",
        "Never",
        "NoReturn",
        "NotRequired",
        "Optional",
        "ReadOnly",
        "Required",
        "TypeAlias",
        "Union",
    ];
    class
        .strip_prefix("typing.")
        .or_else(|| class.strip_prefix("typing_extensions."))
        .is_some_and(|name| FORMS.contains(&name))
}

/// Split at `sep` outside brackets / parentheses, trimming parts.
pub(crate) fn split_top_level(text: &str, sep: char) -> Vec<&str> {
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut start = 0;
    for (i, c) in text.char_indices() {
        match c {
            '[' | '(' => depth += 1,
            ']' | ')' => depth -= 1,
            _ if c == sep && depth == 0 => {
                out.push(text[start..i].trim());
                start = i + c.len_utf8();
            }
            _ => {}
        }
    }
    out.push(text[start..].trim());
    out
}

/// Whether the annotation `text` allows `None` (`T | None`, `Optional[T]`, `Union[T, None]`,
/// also inside `Annotated`, `Final`, `ClassVar`, and quotes), which the type it names
/// ([`ModuleDecls::resolve_annotation_ty`]) leaves out.
fn annotation_allows_none(text: &str) -> bool {
    let t = unquote(text);
    let parts = split_top_level(t, '|');
    if parts.len() > 1 {
        return parts.iter().any(|p| unquote(p) == "None");
    }
    let Some((head, inner)) = subscript(t) else {
        return t == "None";
    };
    match head.rsplit('.').next().unwrap_or(head) {
        "Optional" => true,
        "Union" => split_top_level(inner, ',')
            .iter()
            .any(|p| unquote(p) == "None"),
        "Annotated" | "Final" | "ClassVar" | "Required" | "NotRequired" | "ReadOnly" => {
            annotation_allows_none(first_arg(inner))
        }
        _ => false,
    }
}

/// The strings an annotation `Literal["a", "b"]` allows (also a union of such, each maybe in
/// `Annotated`), `None` when it allows anything else.
pub(crate) fn literal_strings(text: &str) -> Option<Vec<String>> {
    let mut out = Vec::new();
    for part in split_top_level(text.trim(), '|') {
        let mut t = part;
        let items = loop {
            let (head, inner) = subscript(t)?;
            match head.rsplit('.').next().unwrap_or(head) {
                "Annotated" => t = first_arg(inner),
                "Literal" => break inner,
                _ => return None,
            }
        };
        for item in split_top_level(items, ',') {
            let quote = item.chars().next().filter(|c| matches!(c, '"' | '\''))?;
            let text = item.strip_prefix(quote)?.strip_suffix(quote)?;
            if text.contains(['"', '\'', '\\']) {
                return None;
            }
            out.push(text.to_owned());
        }
    }
    Some(out)
}

/// `Head[inner]` -> `(Head, inner)`.
pub(crate) fn subscript(text: &str) -> Option<(&str, &str)> {
    let open = text.find('[')?;
    let inner = text.strip_suffix(']')?.get(open + 1..)?;
    Some((text[..open].trim(), inner))
}

// ------------------------------------------------------------------------- MUT108 annotations

/// `"T"` / `'T'` -> `T` (any depth).
fn unquote(mut text: &str) -> &str {
    loop {
        let t = text.trim();
        let inner = t
            .strip_prefix('"')
            .and_then(|s| s.strip_suffix('"'))
            .or_else(|| t.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')));
        match inner {
            Some(i) => text = i,
            None => return t,
        }
    }
}

/// `Head[inner]` -> `(Head, Some(inner))`; anything else is a bare head.
fn head_and_args(text: &str) -> (&str, Option<&str>) {
    subscript(text).map_or((text, None), |(h, i)| (h, Some(i)))
}

/// The first top-level argument of a subscript (`int` of `Final[int]`).
fn first_arg(inner: &str) -> &str {
    split_top_level(inner, ',')[0]
}

/// Type qualifiers around an attribute annotation, outermost first through `Annotated`,
/// `Required`, and `NotRequired` (`ClassVar[Final[int]]`, `ReadOnly[NotRequired[list[str]]]`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Qualifiers {
    pub class_var: bool,
    pub is_final: bool,
    pub read_only: bool,
    /// `InitVar[...]` / `KW_ONLY`: a dataclass pseudo-field that is no attribute.
    pub pseudo_field: bool,
}

/// The qualifier a (possibly subscripted) head names: a `typing` / `typing_extensions` one
/// (`ClassVar`, `Final`, `ReadOnly`, `Annotated`, `Required`, `NotRequired`) or a `dataclasses`
/// one (`InitVar`, `KW_ONLY`), by the fqn `resolve` gives it. An unresolved name only counts
/// when it takes protection away (`ClassVar`, `InitVar`, `KW_ONLY`): a report needs evidence.
fn qualifier_name(head: &str, resolve: &impl Fn(&str) -> Option<String>) -> Option<&'static str> {
    const TYPING: &[&str] = &[
        "Annotated",
        "ClassVar",
        "Final",
        "NotRequired",
        "ReadOnly",
        "Required",
    ];
    const DATACLASSES: &[&str] = &["InitVar", "KW_ONLY"];
    const REMOVING: &[&str] = &["ClassVar", "InitVar", "KW_ONLY"];
    let Some(fqn) = resolve(head) else {
        let last = head.rsplit('.').next().unwrap_or(head);
        return REMOVING.iter().copied().find(|n| *n == last);
    };
    let (module, name) = fqn.rsplit_once('.')?;
    let names = match module {
        "typing" | "typing_extensions" => TYPING,
        "dataclasses" => DATACLASSES,
        _ => return None,
    };
    names.iter().copied().find(|n| *n == name)
}

/// The qualifiers of the attribute annotation `text` and the type they wrap (`None` for a bare
/// qualifier such as `Final`, or a pseudo-field); `resolve` maps a dotted name written in the
/// module to its fqn.
pub(crate) fn qualifiers<'t>(
    text: &'t str,
    resolve: &impl Fn(&str) -> Option<String>,
) -> (Qualifiers, Option<&'t str>) {
    let mut q = Qualifiers::default();
    let mut t = text;
    loop {
        let u = unquote(t);
        let (head, args) = head_and_args(u);
        match qualifier_name(head, resolve) {
            Some("ClassVar") => q.class_var = true,
            Some("Final") => q.is_final = true,
            Some("ReadOnly") => q.read_only = true,
            Some("InitVar" | "KW_ONLY") => q.pseudo_field = true,
            Some(_) => {}
            None => return (q, Some(u)),
        }
        match args {
            Some(inner) if !q.pseudo_field => t = first_arg(inner),
            _ => return (q, None),
        }
    }
}

/// The attribute annotation `text` declares a container (a read-only or mutable container type,
/// `param_access`), unless a qualifier makes it no instance attribute (`ClassVar`, `InitVar`,
/// `KW_ONLY`); returns the qualifiers with it.
fn container_annotation(
    text: &str,
    resolve: &impl Fn(&str) -> Option<String>,
) -> (Qualifiers, Option<ParamAccess>) {
    let (q, inner) = qualifiers(text, resolve);
    let container = inner
        .filter(|_| !q.class_var && !q.pseudo_field)
        .and_then(|t| param_access(t, resolve));
    (q, container)
}

/// What a parameter annotation promises about changing the argument (`MUT108`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ParamAccess {
    /// `Sequence[...]` / `Mapping[...]` / `AbstractSet[...]` / `ReadOnly[...]`: the argument
    /// is only read.
    ReadOnly,
    /// A mutable container type: the argument may be changed in place.
    Mutable,
}

/// The mutable container types besides the builtins, the derived classes, and the mutable ABCs of
/// the families of `list`, `dict`, and `set` ([`ContainerFamily`]), which [`param_access`]
/// reads as mutable too.
const OTHER_MUTABLE_TYPES: &[&str] = &["builtins.bytearray", "typing.Deque", "collections.deque"];

/// The access the parameter annotation `text` promises, after `Optional[T]`, `T | None`,
/// `Union[T, None]`, `Annotated[T, ...]`, and quotes; `None` for any other type (`Iterable`,
/// `Any`, a project class) and for unions of several types. An unresolved name only counts as
/// mutable (a report needs evidence).
pub(crate) fn param_access(
    text: &str,
    resolve: &impl Fn(&str) -> Option<String>,
) -> Option<ParamAccess> {
    match annotated_head(text, resolve)? {
        AnnotatedHead::ReadOnly => Some(ParamAccess::ReadOnly),
        // The read-only ABCs (`typing.AbstractSet` is `collections.abc.Set`; `typing.Set` is
        // the builtin `set`), and the builtins, derived classes, and mutable ABCs of the families.
        AnnotatedHead::Resolved(fqn) => match ContainerFamily::role_of(&fqn) {
            Some(FamilyRole::ReadOnly) => Some(ParamAccess::ReadOnly),
            Some(FamilyRole::Builtin | FamilyRole::Derived | FamilyRole::Mutable) => {
                Some(ParamAccess::Mutable)
            }
            _ => (OTHER_MUTABLE_TYPES.contains(&fqn.as_str())).then_some(ParamAccess::Mutable),
        },
        AnnotatedHead::Unresolved(last) => MUTABLE_NAMES
            .contains(&last)
            .then_some(ParamAccess::Mutable),
    }
}

/// The builtin list, dict, or set a parameter annotation names, among the mutable container
/// types of [`param_access`]: `list`, `dict`, `set`, their `typing` aliases, and the mutable
/// abstract types (`MutableSequence`, `MutableMapping`, `MutableSet`), whose read-only types are
/// `Sequence`, `Mapping`, and `AbstractSet`. `None` for every other annotation.
pub(crate) fn mutable_container(
    text: &str,
    resolve: &impl Fn(&str) -> Option<String>,
) -> Option<ContainerKind> {
    let name = match annotated_head(text, resolve)? {
        AnnotatedHead::ReadOnly => return None,
        AnnotatedHead::Resolved(fqn) => {
            return ContainerFamily::of(&fqn)
                .filter(|r| matches!(r.role, FamilyRole::Builtin | FamilyRole::Mutable))
                .map(|r| r.kind);
        }
        AnnotatedHead::Unresolved(last) if MUTABLE_NAMES.contains(&last) => last,
        AnnotatedHead::Unresolved(_) => return None,
    };
    match name {
        "list" | "List" | "MutableSequence" => Some(ContainerKind::List),
        "dict" | "Dict" | "MutableMapping" => Some(ContainerKind::Dict),
        "set" | "Set" | "MutableSet" => Some(ContainerKind::Set),
        _ => None,
    }
}

/// The names [`param_access`] reads as mutable containers when they do not resolve.
const MUTABLE_NAMES: &[&str] = &[
    "List",
    "Dict",
    "Set",
    "DefaultDict",
    "OrderedDict",
    "Counter",
    "Deque",
    "MutableSequence",
    "MutableMapping",
    "MutableSet",
    "deque",
    "defaultdict",
];

/// The type a parameter annotation names, as [`param_access`] reads it.
enum AnnotatedHead<'t> {
    /// `ReadOnly[...]`.
    ReadOnly,
    /// The resolved name of the type.
    Resolved(String),
    /// The last component of a name that does not resolve.
    Unresolved(&'t str),
}

/// The type the annotation `text` names after `Optional[T]`, `T | None`, `Union[T, None]`,
/// `Annotated[T, ...]`, and quotes; `None` for a union of several types.
fn annotated_head<'t>(
    text: &'t str,
    resolve: &impl Fn(&str) -> Option<String>,
) -> Option<AnnotatedHead<'t>> {
    Some(head_of(text, resolve)?.named)
}

/// The type an annotation names ([`head_of`]) and where it is written.
struct Head<'t> {
    named: AnnotatedHead<'t>,
    /// The head as written, a slice of the annotation (`list` of `Optional["list[int]"]`).
    head: &'t str,
    /// The type arguments as written (`int`), `None` without a subscript.
    args: Option<&'t str>,
    /// The way to the head went through `Annotated[...]`.
    annotated: bool,
}

/// [`annotated_head`], with where the head is written.
fn head_of<'t>(text: &'t str, resolve: &impl Fn(&str) -> Option<String>) -> Option<Head<'t>> {
    let mut t = text;
    let mut annotated = false;
    loop {
        let u = unquote(t);
        let mut parts = split_top_level(u, '|');
        if parts.len() > 1 {
            parts.retain(|p| *p != "None");
            t = single(&parts)?;
            continue;
        }
        let (head, args) = head_and_args(u);
        let found = |named| {
            Some(Head {
                named,
                head,
                args,
                annotated,
            })
        };
        let Some(fqn) = resolve(head) else {
            let last = head.rsplit('.').next().unwrap_or(head);
            return found(AnnotatedHead::Unresolved(last));
        };
        let wrapper = fqn
            .strip_prefix("typing.")
            .or_else(|| fqn.strip_prefix("typing_extensions."));
        match (wrapper, args) {
            (Some("Optional"), Some(inner)) => t = first_arg(inner),
            (Some("Annotated"), Some(inner)) => {
                annotated = true;
                t = first_arg(inner);
            }
            (Some("Union"), Some(inner)) => {
                let mut members = split_top_level(inner, ',');
                members.retain(|p| *p != "None");
                t = single(&members)?;
            }
            (Some("ReadOnly"), _) => return found(AnnotatedHead::ReadOnly),
            _ => return found(AnnotatedHead::Resolved(fqn)),
        }
    }
}

/// What the parameter annotation `text` says to a read-only annotation of the parameter
/// ([`ParamAnnotation`]); `span` is where `text` is in the source. A literal container is a
/// resolved `list`, `dict`, or `set`, or its `typing` form, after `Optional`, `| None`, and
/// quotes: not one written through `Annotated[...]` (its metadata is there for a reader), a
/// `Mutable*` ABC (the author stated mutability), or an alias.
pub(crate) fn param_annotation(
    text: Option<&str>,
    span: Option<Span>,
    resolve: &impl Fn(&str) -> Option<String>,
) -> ParamAnnotation {
    let (Some(text), Some(span)) = (text, span) else {
        return ParamAnnotation::Any;
    };
    let Some(found) = head_of(text, resolve) else {
        return ParamAnnotation::Other;
    };
    let AnnotatedHead::Resolved(fqn) = found.named else {
        return ParamAnnotation::Other;
    };
    if found.annotated {
        return ParamAnnotation::Other;
    }
    let kind = match fqn.as_str() {
        "builtins.list" | "typing.List" => ContainerKind::List,
        "builtins.dict" | "typing.Dict" => ContainerKind::Dict,
        "builtins.set" | "typing.Set" => ContainerKind::Set,
        "typing.Any" | "typing_extensions.Any" | "builtins.object" => return ParamAnnotation::Any,
        other => return abstract_annotation(other),
    };
    let offset = |part: &str| {
        let at = part.as_ptr() as usize - text.as_ptr() as usize;
        span.start + u32::try_from(at).expect("an annotation is shorter than 4 GiB")
    };
    let start = offset(found.head);
    ParamAnnotation::Literal(Box::new(LiteralAnnotation {
        kind,
        text: text.into(),
        span,
        head: Span {
            start,
            end: start + u32::try_from(found.head.len()).expect("a short head"),
        },
        str_items: kind == ContainerKind::List && found.args.map(str::trim) == Some("str"),
    }))
}

/// What a parameter annotation resolved to `fqn`, no literal container (`typing.Set` is one) and
/// not `Any`, says to a read-only annotation ([`ParamAnnotation::Admits`] or
/// [`ParamAnnotation::Other`]).
fn abstract_annotation(fqn: &str) -> ParamAnnotation {
    let (list, dict, set) = (
        ContainerKind::List.bit(),
        ContainerKind::Dict.bit(),
        ContainerKind::Set.bit(),
    );
    let Some(name) = (fqn.strip_prefix("typing.")).or_else(|| fqn.strip_prefix("collections.abc."))
    else {
        return ParamAnnotation::Other;
    };
    match name {
        "Iterable" | "Collection" | "Container" | "Sized" => {
            ParamAnnotation::Admits(list | dict | set)
        }
        "Sequence" | "Reversible" => ParamAnnotation::Admits(list),
        "Mapping" => ParamAnnotation::Admits(dict),
        "AbstractSet" | "Set" => ParamAnnotation::Admits(set),
        _ => ParamAnnotation::Other,
    }
}

/// The only element of `parts`.
fn single<'s>(parts: &[&'s str]) -> Option<&'s str> {
    match parts {
        [one] => Some(one),
        _ => None,
    }
}

/// The positional and keyword arguments of the call `text` spells (`f(a, "b", new=c)`), as
/// texts.
pub(crate) fn call_text_args(text: &str) -> (Vec<&str>, Vec<(Option<&str>, &str)>) {
    let (_, inner) = decorator_parts(text);
    let mut args = Vec::new();
    let mut kwargs = Vec::new();
    // A trailing comma leaves an empty last argument.
    for arg in (split_top_level(inner, ',').into_iter())
        .map(str::trim)
        .filter(|arg| !arg.is_empty())
    {
        if let Some(rest) = arg.strip_prefix("**") {
            kwargs.push((None, rest));
        } else if let Some((k, v)) = arg.split_once('=')
            && k.trim().chars().all(|c| c.is_alphanumeric() || c == '_')
            && !v.starts_with('=')
        {
            kwargs.push((Some(k.trim()), v.trim()));
        } else {
            args.push(arg);
        }
    }
    (args, kwargs)
}

/// The text of the string literal `text` spells, when it is a plain one (no prefix, no escape).
pub(crate) fn string_literal(text: &str) -> Option<&str> {
    let text = text.trim();
    let quote = text.chars().next().filter(|c| matches!(c, '"' | '\''))?;
    let inner = text.strip_prefix(quote)?.strip_suffix(quote)?;
    (!inner.contains(['\\', quote])).then_some(inner)
}

/// A decorator's head and the arguments of its call (`record` and `frozen=False` of
/// `record(frozen=False)`; no arguments without a call). A decorator of another form has an
/// empty head, which names nothing, and no arguments: a conditional one decorates with either
/// branch ([`heki_ast::decorator_uses`]), so with no one object, and the reader of one object
/// takes it as a decorator heki does not know.
fn decorator_parts(text: &str) -> (&str, &str) {
    if !heki_ast::decorator_is_plain(text) {
        return ("", "");
    }
    match text.split_once('(') {
        Some((h, rest)) => (h.trim(), rest.trim_end().strip_suffix(')').unwrap_or(rest)),
        None => (text.trim(), ""),
    }
}

/// The names of the bottom type: `Never` and its older spelling `NoReturn`.
const NEVER_TYPES: &[&str] = &[
    "typing.Never",
    "typing.NoReturn",
    "typing_extensions.Never",
    "typing_extensions.NoReturn",
];

/// `True` / `False`; `None` for any other expression.
/// What the class statement `class` gives the pydantic configuration key `key`: its class
/// keyword (`class M(BaseModel, regex_engine="python-re")`), else its body's `Config` class of
/// no bases and plain assignments (`class Config: frozen = True`), else its body's `model_config` when that is
/// a dict display or a `pydantic.ConfigDict(...)` call heki reads whole; a string or boolean
/// literal. `**` keywords and any other binding of `model_config` or `Config` may set it.
fn model_setting(
    source: &str,
    class: &heki_semantic::ClassInfo,
    decls: &ModuleDecls,
    key: &str,
) -> ModelSetting {
    let keyword = |name: &str| class.keywords.iter().find(|(k, _)| k == name);
    if keyword("**").is_some() {
        return ModelSetting::Open;
    }
    if let Some((_, text)) = keyword(key) {
        let literal = quoted(text).or_else(|| bool_literal(text).map(|_| text.trim()));
        return literal.map_or(ModelSetting::Open, |v| ModelSetting::Literal(v.into()));
    }
    // Only a class that names the configuration in its text pays for reading it.
    let Some(text) = source.get(class.span.start as usize..class.span.end as usize) else {
        return ModelSetting::Unset;
    };
    if !text.contains("model_config") && !text.contains("Config") {
        return ModelSetting::Unset;
    }
    let config_dict = |callee: &Option<String>| {
        callee.as_deref().is_none_or(|c| {
            decls.resolve_dotted(c, false).is_some_and(|fqn| {
                matches!(
                    fqn.as_str(),
                    "pydantic.ConfigDict" | "pydantic.config.ConfigDict"
                )
            })
        })
    };
    // Pydantic refuses a class setting both; the nested `Config` decides when it is there (a
    // class, a dict display or a `ConfigDict(...)` call bound to the name).
    match heki_ast::class_setting(text, "Config", key) {
        None => {}
        Some(heki_ast::ClassSetting::Unset { callee }) if config_dict(&callee) => {
            return ModelSetting::Unset;
        }
        Some(heki_ast::ClassSetting::Literal { callee, value }) if config_dict(&callee) => {
            return ModelSetting::Literal(value.into());
        }
        Some(_) => return ModelSetting::Open,
    }
    match heki_ast::class_setting(text, "model_config", key) {
        None => ModelSetting::Unset,
        Some(heki_ast::ClassSetting::Unset { callee }) if config_dict(&callee) => {
            ModelSetting::Unset
        }
        Some(heki_ast::ClassSetting::Literal { callee, value }) if config_dict(&callee) => {
            ModelSetting::Literal(value.into())
        }
        Some(_) => ModelSetting::Open,
    }
}

/// The text of a string literal written in plain quotes with no escape (`"python-re"`).
fn quoted(text: &str) -> Option<&str> {
    let inner = (text.strip_prefix('"').and_then(|t| t.strip_suffix('"')))
        .or_else(|| text.strip_prefix('\'').and_then(|t| t.strip_suffix('\'')))?;
    (!inner.contains(['\\', '"', '\''])).then_some(inner)
}

fn bool_literal(text: &str) -> Option<bool> {
    match text.trim() {
        "True" => Some(true),
        "False" => Some(false),
        _ => None,
    }
}

/// The value of the boolean keyword argument `name` in call arguments (`frozen=True`); `None`
/// when it is not passed or is no `True` / `False` literal.
fn keyword_bool(args: &str, name: &str) -> Option<bool> {
    split_top_level(args, ',').iter().find_map(|arg| {
        let (k, v) = arg.split_once('=')?;
        (k.trim() == name).then(|| bool_literal(v)).flatten()
    })
}

/// What call arguments or class keywords pass as the boolean flag `name` (`kw_only=True`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum PassedFlag {
    /// They pass none.
    #[default]
    Absent,
    /// A `True` / `False` literal.
    Literal(bool),
    /// Another value, or a `**` mapping that may hold the flag.
    Unread,
}

impl PassedFlag {
    /// The flag the arguments `args` (the source between the call's parentheses) pass as `name`.
    pub(crate) fn of_args(args: &str, name: &str) -> PassedFlag {
        let mut out = PassedFlag::Absent;
        for arg in split_top_level(args, ',') {
            let arg = arg.trim();
            if arg.starts_with("**") {
                return PassedFlag::Unread;
            }
            if let Some((k, v)) = arg.split_once('=')
                && k.trim() == name
            {
                out = bool_literal(v).map_or(PassedFlag::Unread, PassedFlag::Literal);
            }
        }
        out
    }

    /// The flag, `default` when none is passed; `None` for one heki does not read.
    pub(crate) fn or(self, default: Option<bool>) -> Option<bool> {
        match self {
            PassedFlag::Absent => default,
            PassedFlag::Literal(flag) => Some(flag),
            PassedFlag::Unread => None,
        }
    }

    fn is_absent(&self) -> bool {
        *self == PassedFlag::Absent
    }
}

/// A decorator of a class.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClassDecorator {
    /// The resolved head (`pkg.models.model` for `@model(frozen=True)`).
    pub head: String,
    /// The `frozen=` literal it passes.
    pub frozen: Option<bool>,
    /// The `kw_only=` it passes.
    #[serde(default, skip_serializing_if = "PassedFlag::is_absent")]
    pub kw_only: PassedFlag,
    /// What a stdlib `@dataclass` decorator makes of `__hash__` (`None` for other decorators).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hash: Option<DataclassHash>,
}

/// The `__init__` a class statement gives its instances, as far as the length checks
/// construction runs go (`ClassDecl::init_step`, [`ProjectDecls::checked_len`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum InitStep {
    /// The one a stdlib `@dataclass` with init on generates: it calls `__post_init__` and
    /// validates no field.
    StdDataclass,
    /// The one a pydantic `@dataclass` generates: it validates each field and calls
    /// `__post_init__`.
    PydanticDataclass,
    /// One of its own that names neither `__init__` nor `__post_init__`: it runs no check.
    Own,
    /// One of its own that names `__init__` (`super().__init__(...)`): it may run the next one
    /// along the MRO.
    NamesInit,
    /// Any other: one of its own that names `__post_init__`, an `__init__` the body binds to
    /// another value, a pydantic `@dataclass` with an `__init__` of its own, or a decorator
    /// outside the standard library or one heki does not resolve. It may run any check, and it
    /// is the greatest step: a class with two decorators takes the greater.
    Open,
}

/// Whether constructing an instance runs a length check ([`ProjectDecls::checked_len`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CheckRun {
    Runs,
    May,
    Skipped,
}

/// The cap of attribute `attr` construction checks ([`ProjectDecls::checked_len`]), for each of
/// the two questions asked of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ConstructionCaps {
    /// Whether the length is held: of the checks construction is proven to run, when every class
    /// an instance may be of has one, the loosest ([`ProjectDecls::held_len`]).
    held: Option<CheckedLen>,
    /// Whether the length may be small: of the checks construction is not proven to skip, in any
    /// class an instance may be of, the tightest ([`ProjectDecls::validated_len`]). A subclass
    /// that skips the check leaves the cap of a value of the class itself.
    may_be_small: Option<CheckedLen>,
}

/// What a stdlib `@dataclass` decorator makes of the `__hash__` of a class whose body does not
/// bind it, by its `eq=`, `frozen=` and `unsafe_hash=` arguments.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DataclassHash {
    /// `eq=False` (without `unsafe_hash=True`): the class keeps the `__hash__` it inherits.
    Inherited,
    /// `eq` on, not frozen, no `unsafe_hash`: `__hash__` is set to `None`.
    Removed,
    /// `eq` and `frozen` on, or `unsafe_hash=True`: a `__hash__` of the fields.
    Fields,
    /// An argument is no `True` / `False` literal, or a `**` mapping may pass one.
    Unread,
}

impl DataclassHash {
    /// What the arguments `args` of a `@dataclass(...)` decorator make of `__hash__`.
    fn of_args(args: &str) -> Self {
        let flag = |name, default| PassedFlag::of_args(args, name).or(Some(default));
        match (
            flag("eq", true),
            flag("frozen", false),
            flag("unsafe_hash", false),
        ) {
            (Some(_), Some(_), Some(true)) | (Some(true), Some(true), Some(false)) => Self::Fields,
            (Some(true), Some(false), Some(false)) => Self::Removed,
            (Some(false), Some(_), Some(false)) => Self::Inherited,
            _ => Self::Unread,
        }
    }
}

/// The defaults a PEP 681 `dataclass_transform` sets for the classes it builds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Transform {
    pub frozen_default: bool,
    /// Whether the fields of the classes it builds are keyword-only unless a class passes
    /// `kw_only=`: `None` for a value that is no literal.
    pub kw_only_default: Option<bool>,
    /// The callables its `field_specifiers=` tuple display names, by the fqns its module gives
    /// them, sorted: a field bound to a call of one is read as PEP 681 describes
    /// ([`ProjectDecls::constructor_fields`]). Empty for any other value.
    #[serde(default, skip_serializing_if = "<[_]>::is_empty")]
    pub field_specifiers: Box<[String]>,
}

impl Transform {
    /// The transform of a definition carrying `a` and one carrying `b` (an overload and the
    /// implementation of a decorator): a frozen default wins, keyword-only defaults that differ
    /// are not known, and a field specifier is one both list.
    fn join(a: Option<Transform>, b: Option<Transform>) -> Option<Transform> {
        match (a, b) {
            (Some(a), Some(b)) => Some(Transform {
                frozen_default: a.frozen_default || b.frozen_default,
                kw_only_default: (a.kw_only_default == b.kw_only_default)
                    .then_some(a.kw_only_default)
                    .flatten(),
                field_specifiers: common_specifiers(&a.field_specifiers, &b.field_specifiers),
            }),
            (a, b) => a.or(b),
        }
    }
}

/// The settings the transforms building a project class build its own fields with
/// (`ProjectDecls::built`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Built {
    /// Whether they are keyword-only: `None` when the settings that may apply disagree or one is
    /// no literal.
    pub(crate) kw_only: Option<bool>,
    /// The field specifiers every such transform lists, canonical and sorted.
    pub(crate) field_specifiers: Box<[String]>,
}

/// The field specifiers both sorted lists `a` and `b` name.
fn common_specifiers(a: &[String], b: &[String]) -> Box<[String]> {
    (a.iter())
        .filter(|s| b.binary_search(s).is_ok())
        .cloned()
        .collect()
}

/// The arguments the class decorator `text` (its source) passes to `dataclass` /
/// `dataclasses.dataclass` (resolved through the module's imports), `None` for any other
/// decorator. A conditional decorator decorates with one branch on each path
/// ([`heki_ast::decorator_uses`]), so it is a dataclass decorator when every branch is, and its
/// arguments are those every branch passes alike: a keyword some branch passes otherwise or not
/// at all reads as `key=?`, a value that is no literal, so each fact read from the arguments
/// (`frozen`, `slots`, `init`, `kw_only`, `eq`) takes only what every branch gives.
pub(crate) fn dataclass_args<'t>(
    text: &'t str,
    resolve: &impl Fn(&str) -> Option<String>,
) -> Option<Cow<'t, str>> {
    let is_dataclass = |head: &str| resolve(head).is_some_and(|fqn| fqn == "dataclasses.dataclass");
    let (head, args) = decorator_parts(text);
    if !head.is_empty() {
        return is_dataclass(head).then_some(Cow::Borrowed(args));
    }
    let branches = (heki_ast::decorator_uses(text).iter())
        .map(|branch| {
            let (head, args) = decorator_parts(&branch.as_ref()?.2);
            is_dataclass(head).then(|| args.to_owned())
        })
        .collect::<Option<Vec<_>>>()?;
    let args: Vec<&str> = branches.iter().map(String::as_str).collect();
    Some(Cow::Owned(common_args(&args)))
}

/// The arguments `branches` (the source between the parentheses of each call) pass alike, and
/// `key=?` for each keyword that a branch passes with another text or does not pass.
fn common_args(branches: &[&str]) -> String {
    let passed: Vec<Vec<&str>> = (branches.iter())
        .map(|args| {
            (split_top_level(args, ',').into_iter())
                .filter(|a| !a.is_empty())
                .collect()
        })
        .collect();
    fn key(arg: &str) -> &str {
        arg.split_once('=').map_or(arg, |(k, _)| k.trim())
    }
    fn argument<'a>(args: &[&'a str], k: &str) -> Option<&'a str> {
        args.iter().copied().find(|a| key(a) == k)
    }
    let mut keys: Vec<&str> = passed.iter().flatten().map(|a| key(a)).collect();
    keys.sort_unstable();
    keys.dedup();
    let joined: Vec<String> = (keys.into_iter())
        .map(|k| {
            let first = passed.first().and_then(|args| argument(args, k));
            match first {
                Some(a) if passed.iter().all(|args| argument(args, k) == Some(a)) => a.to_owned(),
                _ => format!("{k}=?"),
            }
        })
        .collect();
    joined.join(", ")
}

/// Whether the decorator `text` is PEP 681 `typing.dataclass_transform` /
/// `typing_extensions.dataclass_transform`, and then the defaults it sets.
pub(crate) fn transform_decorator(
    text: &str,
    resolve: &impl Fn(&str) -> Option<String>,
) -> Option<Transform> {
    let (head, args) = decorator_parts(text);
    let fqn = resolve(head)?;
    let module = fqn.strip_suffix(".dataclass_transform")?;
    matches!(module, "typing" | "typing_extensions").then(|| Transform {
        frozen_default: keyword_bool(args, "frozen_default") == Some(true),
        kw_only_default: PassedFlag::of_args(args, "kw_only_default").or(Some(false)),
        field_specifiers: field_specifiers(args, resolve),
    })
}

/// The callables the `field_specifiers=` keyword of the `dataclass_transform(...)` arguments
/// `args` names in a tuple display (`(field, fields.model_field)`), resolved and sorted; none
/// where a mapping unpacked into the call may pass it.
fn field_specifiers(args: &str, resolve: &impl Fn(&str) -> Option<String>) -> Box<[String]> {
    let args = split_top_level(args, ',');
    if args.iter().any(|a| a.starts_with("**")) {
        return Box::default();
    }
    let value = args.iter().find_map(|arg| {
        let (k, v) = arg.split_once('=')?;
        (k.trim() == "field_specifiers").then_some(v.trim())
    });
    let Some(items) = value.and_then(|v| v.strip_prefix('(')?.strip_suffix(')')) else {
        return Box::default();
    };
    let mut out: Vec<String> = (split_top_level(items, ',').into_iter())
        .filter(|item| !item.is_empty())
        .filter_map(resolve)
        .collect();
    out.sort();
    out.dedup();
    out.into()
}

/// Bases that make a class a `NamedTuple` (frozen) or a `TypedDict`.
const NAMED_TUPLE_BASES: &[&str] = &["typing.NamedTuple", "typing_extensions.NamedTuple"];
const TYPED_DICT_BASES: &[&str] = &["typing.TypedDict", "typing_extensions.TypedDict"];

/// The class of every instance of a `TypedDict` class: `type(movie) is dict`.
const TYPED_DICT_INSTANCE: &str = "builtins.dict";

/// The builtin type the class statement puts in place of the `typing` base `base`: a class
/// deriving from `TypedDict` is a `dict` subclass whose instances are plain dicts, one deriving
/// from `NamedTuple` a `tuple` subclass that `collections.namedtuple` builds (the methods it adds
/// are the catalog's `typing.NamedTuple` rows).
fn runtime_builtin(base: &str) -> Option<&'static str> {
    if TYPED_DICT_BASES.contains(&base) {
        Some(TYPED_DICT_INSTANCE)
    } else if NAMED_TUPLE_BASES.contains(&base) {
        Some("builtins.tuple")
    } else {
        None
    }
}

/// The bases outside the project a `TypedDict` may list: they declare no key
/// ([`ProjectDecls::typed_dict_keys`]).
const TYPED_DICT_KEYLESS_BASES: &[&str] = &[
    "typing.TypedDict",
    "typing_extensions.TypedDict",
    "typing.Generic",
    "typing_extensions.Generic",
];

/// The kinds of keys into the project declarations ([`DeclKeys`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum KeyKind {
    /// A module name looked up, whether or not such a module exists (one that appears or
    /// disappears answers differently).
    Module,
    /// A class whose direct project subclasses were listed (class hierarchy analysis).
    Subclasses,
    /// An attribute name looked up among the project's property getter names.
    PropertyName,
    /// A name looked up among the names of the project functions returning a parameter or an
    /// attribute of one (`FunctionDecl::returns_param`), or what calls return
    /// (`FunctionDecl::forwards`).
    ReturningName,
    /// A name looked up among the names of the project functions whose calls the private-class
    /// join reads ([`ProjectDecls::bound_params`]).
    BindingName,
    /// An attribute name looked up among the names class bodies bind to a module-level name
    /// (`ClassDecl::named_attrs`, [`ProjectDecls::class_alias`]).
    AliasName,
    /// A class whose project-wide derived facts were looked up: whether it is frozen (a
    /// `dataclass_transform` or a base in another module can make it so), a `TypedDict`, or a
    /// protocol (a module re-exporting `Protocol` can make it one).
    ClassFact,
    /// A protocol whose structural implementations were listed (a class in any module can
    /// start or stop satisfying one).
    Protocol,
    /// A module global asked whether another module may grow it (a module can start or stop
    /// growing any module's global).
    GrownGlobal,
    /// A package asked how a module changes its `__path__`, or the path of a package under it
    /// (a module can start or stop changing any package's, and a package can appear under
    /// another): a change of one package's is a change of the package and of each package above
    /// it.
    PackagePath,
    /// A name looked up among the names the modules' pytest declarations mention (a module can
    /// start or stop defining a fixture of any name, [`ProjectDecls::pytest_modules`]).
    PytestName,
    /// A project class asked whether code outside its body may bind a name on it: a lookup
    /// along an MRO asks of each class it passes, and names a key per name only for a class
    /// some module binds a name on ([`ProjectDecls::lookup_rebound`]).
    ReboundOwner,
}

/// Keys into the project declarations: what one analysis read of them
/// ([`ProjectDecls::record`]), or what an update changed in them ([`DeclPasses`]). An analysis
/// that read a key an update changed may come out differently: incremental re-analysis goes by
/// this.
///
/// A key is kept as the hash of its kind and name ([`key_hash`]), so recording a read takes no
/// allocation and a summary holds eight bytes per key. Two keys share a hash only by chance, and
/// then an update reaches an analysis that read the other one: more than it needs, never less.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeclKeys {
    /// Sorted, each once.
    hashes: Vec<u64>,
}

/// The hash a key of `kind` named `key` is kept as ([`DeclKeys`]), never zero
/// ([`ReadKeys::note`]).
fn key_hash(kind: KeyKind, key: &str) -> u64 {
    use std::hash::Hasher;
    let mut hasher = rustc_hash::FxHasher::default();
    hasher.write_u8(kind as u8);
    hasher.write(key.as_bytes());
    hasher.finish().max(1)
}

impl DeclKeys {
    /// The keys of these hashes ([`Self::hashes`]).
    pub fn from_hashes(mut hashes: Vec<u64>) -> Self {
        hashes.sort_unstable();
        hashes.dedup();
        Self { hashes }
    }

    /// The hashes of the keys, sorted.
    pub fn hashes(&self) -> &[u64] {
        &self.hashes
    }

    /// The hash a key of `kind` named `key` is kept as, among [`Self::hashes`].
    pub fn hash_of(kind: KeyKind, key: &str) -> u64 {
        key_hash(kind, key)
    }

    pub fn insert(&mut self, kind: KeyKind, key: &str) {
        let hash = key_hash(kind, key);
        if let Err(at) = self.hashes.binary_search(&hash) {
            self.hashes.insert(at, hash);
        }
    }

    pub fn is_empty(&self) -> bool {
        self.hashes.is_empty()
    }

    pub fn extend(&mut self, other: Self) {
        if other.hashes.is_empty() {
            return;
        }
        if self.hashes.is_empty() {
            self.hashes = other.hashes;
            return;
        }
        self.hashes.extend(other.hashes);
        self.hashes.sort_unstable();
        self.hashes.dedup();
    }

    /// Whether the two share a key (an analysis that read `self` is affected by the change
    /// `other`).
    pub fn intersects(&self, other: &Self) -> bool {
        let (small, large) = if self.hashes.len() <= other.hashes.len() {
            (&self.hashes, &other.hashes)
        } else {
            (&other.hashes, &self.hashes)
        };
        small.iter().any(|h| large.binary_search(h).is_ok())
    }
}

/// What a recording has read so far ([`ProjectDecls::read`]).
#[derive(Debug, Default)]
pub struct ReadKeys {
    hashes: FxHashSet<u64>,
    /// The latest keys noted, each in the slot its hash picks: an analysis reads a few keys
    /// again and again, and finds them here without a lookup in the set. An empty slot holds
    /// zero, which no key hashes to ([`key_hash`]).
    recent: [u64; 32],
}

impl ReadKeys {
    /// Note that the key `key` of `kind` was read.
    pub(crate) fn note(&mut self, kind: KeyKind, key: &str) {
        let hash = key_hash(kind, key);
        let slot = &mut self.recent[(hash >> 59) as usize];
        if *slot != hash {
            *slot = hash;
            self.hashes.insert(hash);
        }
    }
}

/// The keys analyses read while [`ProjectDecls::record`] runs. Each thread keeps its own
/// recordings, so files checked side by side each get their own reads; a recording therefore
/// runs no work on other threads.
#[derive(Debug, Default)]
struct Recorder {
    /// The recordings running on any thread: without one, a read looks up no thread's
    /// recordings.
    active: AtomicUsize,
}

thread_local! {
    /// The recordings running on this thread, innermost last, by the address of their
    /// recorder.
    static RECORDINGS: RefCell<Vec<(usize, Recorded)>> = const { RefCell::new(Vec::new()) };
}

impl Recorder {
    fn id(&self) -> usize {
        std::ptr::from_ref(self) as usize
    }

    /// Whether a recording of this recorder runs on this thread.
    fn on(&self) -> bool {
        self.with(|_| ()).is_some()
    }

    /// `f` on this thread's recording of this recorder, if one runs.
    fn with<T>(&self, f: impl FnOnce(&mut Recorded) -> T) -> Option<T> {
        if self.active.load(Ordering::Relaxed) == 0 {
            return None;
        }
        RECORDINGS.with_borrow_mut(|running| {
            (running.iter_mut().rev())
                .find(|(id, _)| *id == self.id())
                .map(|(_, recorded)| f(recorded))
        })
    }

    /// Put `with` in place of what this thread's running recording read so far.
    fn swap(&self, with: Recorded) -> Recorded {
        self.with(|recorded| std::mem::replace(recorded, with))
            .expect("only called while a recording runs on this thread")
    }

    fn record<T>(&self, f: impl FnOnce() -> T) -> (T, Recorded) {
        RECORDINGS.with_borrow_mut(|running| running.push((self.id(), Recorded::default())));
        self.active.fetch_add(1, Ordering::SeqCst);
        let mut recorded = None;
        let out = {
            let _running = Running {
                recorder: self,
                recorded: &mut recorded,
            };
            f()
        };
        (out, recorded.expect("taken when the recording ended"))
    }
}

/// Ends a recording of this thread when its work returns, and also when it unwinds: the thread
/// keeps no recording of declarations that may be gone.
struct Running<'r> {
    recorder: &'r Recorder,
    recorded: &'r mut Option<Recorded>,
}

impl Drop for Running<'_> {
    fn drop(&mut self) {
        let id = self.recorder.id();
        self.recorder.active.fetch_sub(1, Ordering::SeqCst);
        *self.recorded = Some(RECORDINGS.with_borrow_mut(|running| {
            let at = (running.iter().rposition(|(of, _)| *of == id))
                .expect("the recording `Recorder::record` pushed");
            running.remove(at).1
        }));
    }
}

/// What a recording has read so far.
#[derive(Debug, Default)]
struct Recorded {
    keys: ReadKeys,
    /// What computing each kept answer read, once per time the answer is read again
    /// ([`ProjectDecls::class_str_constant`]): merged into `keys` once per answer when the
    /// recording ends, so reading an answer again copies no keys.
    replayed: Vec<Arc<DeclKeys>>,
}

impl Recorded {
    fn into_keys(self) -> DeclKeys {
        let mut merged = FxHashSet::default();
        let replayed = (self.replayed.iter())
            .filter(|reads| merged.insert(Arc::as_ptr(reads)))
            .flat_map(|reads| reads.hashes());
        let mut hashes: Vec<u64> = self.keys.hashes.into_iter().collect();
        hashes.extend(replayed);
        DeclKeys::from_hashes(hashes)
    }
}

/// What a class-level constant is read on ([`ProjectDecls::class_str_constant`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ConstantRead {
    /// The class object the code names (`Model.KEY`).
    Class,
    /// A class object that may be a subclass (`cls.KEY`).
    ClassOrSubclass,
    /// An instance of the class or of a subclass (`self.KEY`).
    Instance,
}

/// What the class object of a class holds for its fields, the class-body names its annotations
/// declare as instance fields ([`ProjectDecls::field_defaults`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FieldDefaults {
    /// The class has no fields: its class-body annotations declare class attributes.
    NoFields,
    /// A dataclass: each field's default stays the class attribute.
    Kept,
    /// A dataclass with `slots=True`, whose slot descriptors replace the defaults, or a class
    /// a `dataclass_transform` builds, whose runtime decides.
    Replaced,
}

/// A kept answer of [`ProjectDecls`] (`ProjectDecls::kept`), with what computing it read of the
/// declarations (`None`: it was computed without recording).
#[derive(Debug, Clone)]
struct Kept<T> {
    value: T,
    reads: Option<Arc<DeclKeys>>,
}

/// The answers [`ProjectDecls`] keeps of one question, by its key. Every analysis thread asks,
/// some questions for each name it looks up ([`ProjectDecls::star_binding`]): behind one lock,
/// the threads would wait on each other, so each shard of the keys has its own.
#[derive(Debug)]
struct KeptAnswers<K, T> {
    shards: Box<[KeptShard<K, T>]>,
}

/// One shard of a [`KeptAnswers`].
type KeptShard<K, T> = RwLock<FxHashMap<K, Kept<T>>>;

/// The shards of each [`KeptAnswers`], a few per analysis thread.
const KEPT_SHARDS: usize = 64;

impl<K, T> Default for KeptAnswers<K, T> {
    fn default() -> Self {
        Self {
            shards: (0..KEPT_SHARDS).map(|_| RwLock::default()).collect(),
        }
    }
}

impl<K: Eq + std::hash::Hash, T> KeptAnswers<K, T> {
    /// The shard keeping the answer for `key`. Each answer looked up counts as an entry of the
    /// project's tables ([`tables::KeptAnswerReads`]).
    fn shard(&self, key: &K) -> &KeptShard<K, T> {
        tables::KeptAnswerReads::count(1);
        let hash = FxBuildHasher.hash_one(key);
        &self.shards[(hash >> 32) as usize % KEPT_SHARDS]
    }

    fn clear(&mut self) {
        for shard in &mut self.shards {
            shard
                .get_mut()
                .unwrap_or_else(PoisonError::into_inner)
                .clear();
        }
    }
}

/// The indexes a [`ProjectDecls`] derives from its modules ([`ProjectDecls::build_indexes`]).
/// They depend on the modules alone, so declarations made again of the same modules take them
/// instead of deriving them again ([`ProjectDecls::with_derived`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DerivedDecls {
    indexes: Indexes,
    elsewhere: stores::Elsewhere,
    field_values: Metered<FxHashMap<(String, String), Changeable>, tables::FieldValues>,
    held_values: Metered<FxHashMap<(String, String), BoundObjects>, tables::HeldValues>,
}

/// A set of names among the derived indexes of [`ProjectDecls`].
type NameSet<T> = Metered<FxHashSet<String>, T>;

/// The names in one of `a` and `b` only.
fn names_in_one<'n, T: Tallied>(
    a: &'n NameSet<T>,
    b: &'n NameSet<T>,
) -> impl Iterator<Item = &'n String> {
    let only_a = a.iter().filter(|name| !b.contains(*name));
    only_a.chain(b.iter().filter(|name| !a.contains(*name)))
}

/// The indexes both passes of a [`DeclPasses`] derive from their modules.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DerivedPasses {
    structural: DerivedDecls,
    completed: DerivedDecls,
}

/// Declarations of every project module plus derived indexes.
#[derive(Debug, Default)]
pub struct ProjectDecls {
    /// Shared with the index's file summaries and the other passes: one copy of each module's
    /// declarations.
    modules: Metered<FxHashMap<String, Arc<ModuleDecls>>, tables::Modules>,
    /// Each name the modules' pytest declarations mention, with those modules, sorted
    /// ([`fixtures::PytestDecls::names`]), the modules whose calls of a name bound to
    /// `parametrize` in another module name a parameter ([`fixtures::aliased_parametrize`]),
    /// and the modules registering a fixture of another module they bind
    /// ([`ProjectDecls::fixture_binders`]).
    pytest_modules: Metered<FxHashMap<String, Vec<String>>, tables::PytestModules>,
    /// Class fqn -> direct project subclasses.
    subclasses: Metered<FxHashMap<String, Vec<String>>, tables::Subclasses>,
    /// Class fqn -> its direct project subclasses of modules that are no test modules
    /// ([`ModuleDecls::test_module`]), for each class a test module derives from directly. A
    /// class without such an entry has no test subclass: [`Self::subclasses`] is its list.
    production_subclasses: Metered<FxHashMap<String, Vec<String>>, tables::ProductionSubclasses>,
    /// Names of the property getters (`FunctionDecl::is_property`) of every class: an
    /// attribute read with another name runs no getter, without walking any class hierarchy.
    property_names: Metered<FxHashSet<String>, tables::PropertyNames>,
    /// Names of the functions, methods, and getters returning a parameter or an attribute of
    /// one (`FunctionDecl::returns_param`), or what calls return (`FunctionDecl::forwards`): a
    /// call or a read with another name hands out no such object, without resolving it.
    returning_names: Metered<FxHashSet<String>, tables::ReturningNames>,
    /// Names of the functions and methods whose calls the private-class join reads
    /// ([`Self::bound_params`]): a call, a reference, or a `getattr` with another name passes
    /// such a function nothing, without resolving it.
    binding_names: Metered<FxHashSet<String>, tables::BindingNames>,
    /// Names class bodies bind to a module-level name outside a field
    /// (`ClassDecl::named_attrs`): an attribute with another name is no class alias
    /// ([`Self::class_alias`]), without walking any class hierarchy.
    alias_names: Metered<FxHashSet<String>, tables::AliasNames>,
    /// Every project class deriving (transitively) from `TypedDict`.
    typed_dicts: Metered<FxHashSet<String>, tables::TypedDicts>,
    /// Every frozen project class (`Self::transform_builds`).
    frozen: Metered<FxHashSet<String>, tables::Frozen>,
    /// Every project class a PEP 681 `dataclass_transform` builds (`Self::transform_builds`),
    /// with the settings it builds the class's own fields with.
    built: Metered<FxHashMap<String, Built>, tables::Built>,
    /// Every project protocol ([`Self::is_protocol`]).
    protocol_classes: Metered<FxHashSet<String>, tables::ProtocolClasses>,
    /// Every project protocol with the project classes implementing it structurally
    /// (`Self::protocol_implementations`).
    protocols: Metered<FxHashMap<String, ImplementedBy>, tables::Protocols>,
    /// Canonical fqns of module globals another project module may grow or rebinds
    /// (`ModuleDecls::grown_globals`).
    grown_elsewhere: Metered<FxHashSet<String>, tables::GrownElsewhere>,
    /// Those a project module rebinds or deletes through the module object or a dotted name
    /// (`ModuleDecls::rebound_globals`; their own module's patch of its name included), a test
    /// module excluded.
    rebound_elsewhere: Metered<FxHashSet<String>, tables::ReboundElsewhere>,
    /// Those a test module rebinds, deletes, or patches ([`ModuleDecls::test_module`]): bound
    /// again for the code of test modules alone ([`Asker::Tests`]).
    rebound_in_tests: Metered<FxHashSet<String>, tables::ReboundInTests>,
    /// The modules whose `__getattr__` binds the global its argument names
    /// (`ModuleDecls::getattr_rebinds`) and another project module loads
    /// (`ModuleDecls::getattr_loads`).
    getattr_called: Metered<FxHashSet<String>, tables::GetattrCalled>,
    /// The modules whose `__getattr__` another project module may make serve other objects
    /// than [`ModuleDecls::getattr_exports`] says: it stores into the module under a name heki
    /// cannot read, or rebinds or stores into a global the hook reads
    /// ([`GetattrExports::globals`]).
    getattr_open: Metered<FxHashSet<String>, tables::GetattrOpen>,
    /// The dotted prefixes of the names in `rebound_elsewhere` and `rebound_in_tests` (`pkg.mod.C` of
    /// `pkg.mod.C.run.__code__`): another module rebinds no attribute of a class not among them.
    rebound_owners: Metered<FxHashSet<String>, tables::ReboundOwners>,
    /// What project modules store into the globals of other modules and into the instances of
    /// their classes, joined (`ModuleDecls::stores_elsewhere`), and the modules whose own types
    /// then hold no longer.
    elsewhere: stores::Elsewhere,
    /// What every project module binds to each read-only container field of a class, by class
    /// and field (`ModuleDecls::field_values`, [`Self::field_rejects_changes`]).
    field_values: Metered<FxHashMap<(String, String), Changeable>, tables::FieldValues>,
    /// What every project module's constructions and other stores bind to the attributes of
    /// the instances of private classes, by class and attribute (`FieldValues::held`,
    /// [`Self::constructed_value`]).
    held_values: Metered<FxHashMap<(String, String), BoundObjects>, tables::HeldValues>,
    /// Some project module calls `__setstate__` itself (`ModuleDecls::calls_setstate`).
    setstate_called: bool,
    /// The packages whose `__path__` a project module changes (`ModuleDecls::path_changes`, the
    /// changes joined), and the packages heki could not read, as `PathChange::Replaced`; sorted,
    /// so the packages under a name are one range.
    changed_paths: Metered<BTreeMap<String, PathChange>, tables::ChangedPaths>,
    /// The canonical fqns of the classes a project module registers with `copyreg`
    /// (`ModuleDecls::copy_registrations`), with `*` when one names a class heki cannot.
    copy_registered: Metered<FxHashSet<String>, tables::CopyRegistered>,
    /// For each family and level of the container families, the project classes a value may be
    /// in the code of each asker (`Self::family_members`).
    families:
        Metered<FxHashMap<(ContainerKind, FamilyLevel, Asker), FamilyMembers>, tables::Families>,
    recorder: Recorder,
    /// The MROs computed so far, by how the bases are named (`Self::mro`,
    /// `Self::declared_mro`) and class; cleared with the indexes they read
    /// ([`Self::forget_class_reads`]).
    mros: KeptAnswers<(Chase, String), Arc<[String]>>,
    /// One shared [`crate::ClassLine`] per class (`Self::lineage`); cleared with the indexes.
    lines: RwLock<Metered<FxHashMap<String, crate::SharedLine>, tables::Lines>>,
    /// The answers of [`Self::class_str_constant`] so far, by class, name, whether the object
    /// may be of a subclass, and the code that asks; cleared with the indexes.
    class_constants: KeptAnswers<(String, String, ConstantRead, Asker), Option<String>>,
    /// The answers of [`Self::stored_attr_type`] so far, by class and attribute; cleared with
    /// the indexes.
    attr_joins: KeptAnswers<(String, String), Option<Ty>>,
    /// The answers of [`Self::may_have_attr`] so far, by class and attribute; cleared with the
    /// indexes.
    attr_candidates: KeptAnswers<(String, String), bool>,
    /// The answers of [`Self::found_before_stores`] so far, by class and attribute; cleared
    /// with the indexes.
    found_before_stores: KeptAnswers<(String, String), bool>,
    /// The answers of [`Self::held_attr`] so far, by class and attribute; cleared with the
    /// indexes.
    held_attrs: KeptAnswers<(String, String), Option<Ty>>,
    /// The answers of [`Self::binds_any`] and [`Self::binds_beyond`] so far, by class, names,
    /// whether only the classes past it count, and asker. Cleared with the indexes.
    binds: KeptAnswers<(String, String, bool, Asker), bool>,
    /// The answers of [`Self::constructed_value`] so far, by class and attribute; cleared with
    /// the indexes.
    constructed_values: KeptAnswers<(String, String), Option<fields::ConstructedValue>>,
    /// The answers of [`Self::overriding_definitions`] so far, by class, name, and asker; cleared
    /// with the indexes.
    overriding: KeptAnswers<(String, String, Asker), Overriding>,
    /// The answers of [`Self::first_subclasses_of_both`] so far, by class, tested class, and
    /// asker; cleared with the indexes.
    first_of_both: KeptAnswers<(String, String, Asker), FirstOfBoth>,
    /// The answers of [`Self::first_definition`] so far, by how the MRO chases bases, class,
    /// name, and whether the class itself is skipped; cleared with the indexes they read
    /// ([`Self::forget_class_reads`]).
    first_definitions: KeptAnswers<(Chase, String, String, bool), Lookup>,
    /// The answers of [`Self::family_private`] so far, by class; cleared with the indexes.
    private_families: KeptAnswers<String, bool>,
    /// The answers of [`Self::super_definitions`] so far, by owner, name, and asker; cleared with
    /// the indexes.
    super_runs: KeptAnswers<(String, String, Asker), Option<Vec<FuncKey>>>,
    /// The answers of [`Self::super_lookups`] so far, by owner, name, how the MROs chase bases,
    /// and asker, cleared with the indexes.
    super_lookups: KeptAnswers<(String, String, Chase, Asker), Arc<[SuperLookup]>>,
    /// The answers of [`Self::super_tails`] so far, by owner, how the MROs chase bases, and
    /// asker, cleared with the indexes.
    super_tails: KeptAnswers<(String, Chase, Asker), Arc<SuperTails>>,
    /// The answers of [`Self::copy_of`] so far, by class and depth; cleared with the indexes.
    copies: KeptAnswers<(String, CopyDepth), CopyMade>,
    /// The answers of [`Self::capacity`] so far; cleared with the indexes.
    capacities: KeptAnswers<CapacityOf, CapacityOf>,
    /// The answers of [`Self::star_binding`] so far, by module and name; cleared with the
    /// indexes.
    star_bindings: KeptAnswers<(String, String), StarBinding>,
    /// The answers of [`Self::late_star_binding`] so far, by module and name; cleared with the
    /// indexes.
    late_star_bindings: KeptAnswers<(String, String), StarBinding>,
    /// The answers of [`Self::catalog_attribute`] so far, by class and name; cleared with the
    /// indexes.
    catalog_attributes: SharedMemo<(String, String), Option<String>, DeclKeys>,
    /// The answers of [`Self::class_object_attribute`] so far, by class, name, and whether a
    /// subclass may be read; cleared with the indexes.
    class_object_attributes: SharedMemo<(String, String, bool, Asker), Option<String>, DeclKeys>,
    /// The answers of [`Self::effect_methods_replaced`] so far, by library base; cleared with
    /// the indexes.
    effect_methods_replaced: SharedMemo<(String, Asker), bool, DeclKeys>,
    /// The answers of [`Self::object_attr_read_runs_no_code`] so far, by class and name;
    /// cleared with the indexes.
    object_attr_reads: SharedMemo<(String, String), bool, DeclKeys>,
    /// The answers of [`Self::attr_read`] so far, by class and name; cleared with the indexes
    /// they read ([`Self::forget_class_reads`]).
    attr_reads: KeptAnswers<(String, String, Asker), AttrRead>,
}

/// Why an attribute (or `TypedDict` key) of a project class is read-only (`MUT108`, `MUT120`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadOnlyKind {
    /// A field of a frozen class: a frozen dataclass, a `NamedTuple`, or a class that a
    /// `dataclass_transform(frozen_default=True)` builds.
    Frozen,
    /// Declared `Final[...]` or `ReadOnly[...]` (`ClassDecl::readonly_attrs`).
    Declared,
    /// A property of a read-only view ([`ProjectDecls::is_readonly_view`]): the class declares
    /// the whole value read-only, not one field (`MUT120`).
    View,
}

/// The declaration that makes an attribute read-only: the first class along the MRO that
/// declares it, by fqn, and how.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadOnlyAttr {
    pub class: String,
    pub kind: ReadOnlyKind,
    /// The attribute holds a container. Fields and declarations are read-only only when they
    /// do (`ClassDecl::container_fields`, `readonly_attrs`); a view's property holds one when
    /// its getter's return annotation is a container type (`ClassDecl::container_properties`).
    pub holds_container: bool,
    /// A view's property annotated with a read-only container type (`Sequence`, `Mapping`,
    /// `AbstractSet`): a type checker stops changing in place what it returns, through the view.
    pub typed_read_only: bool,
}

impl ReadOnlyAttr {
    /// Whether changing in place the container the attribute holds goes against what makes it
    /// read-only: a container field of a frozen class or a declared one, or a view's property
    /// annotated with a read-only container type. A view's property annotated with a mutable
    /// container type (`dict[str, int]`, `list[str]`) hands out a container meant to be changed
    /// through it: only the property itself is read-only.
    pub fn guards_contents(&self) -> bool {
        self.holds_container && (self.kind != ReadOnlyKind::View || self.typed_read_only)
    }
}

/// The bases outside the project that define no attribute of their subclasses' instances: a
/// read-only view may have them ([`ProjectDecls::is_readonly_view`]), and reading an attribute
/// every object has finds it past them ([`ProjectDecls::object_attr_read_runs_no_code`]), as
/// does the lookup of a class-level binding ([`ProjectDecls::class_binding`]).
const NO_ATTRIBUTE_BASES: &[&str] = &[
    "object",
    "builtins.object",
    "abc.ABC",
    "typing.Generic",
    "typing_extensions.Generic",
    "typing.Protocol",
    "typing_extensions.Protocol",
];

/// The bases that make a class a protocol (PEP 544, [`ProjectDecls::is_protocol`]).
pub const PROTOCOL_BASES: &[&str] = &["typing.Protocol", "typing_extensions.Protocol"];

/// The bases that make a class generic (PEP 484).
const GENERIC_BASES: &[&str] = &["typing.Generic", "typing_extensions.Generic"];

/// The modules of the standard library whose classes but `object`, `Generic` and `NamedTuple`
/// ([`PLAIN_BASES`]) `abc.ABCMeta` or a subclass of it makes: `abc.ABC`, the `collections.abc`
/// classes and their `typing` names, the protocols, the numeric tower
/// ([`ProjectDecls::instance_test_open`]).
const ABC_MODULES: &[&str] = &[
    "abc",
    "collections.abc",
    "numbers",
    "typing",
    "typing_extensions",
];

/// Where an import looks for the modules under a package ([`ProjectDecls::search_under`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Search {
    /// Only in directories of the project: a name under the package is a module of the project,
    /// or no module.
    Project,
    /// In directories of the project first, then in others: a module the project has is found
    /// in the project, any other name may be found outside it.
    ProjectFirst,
    /// In directories that may be outside the project, in any order.
    Anywhere,
}

/// What the name `n` of a project package `p` holds once `p/__init__.py` has run, when the
/// project also has the module `p.n` ([`ProjectDecls::from_import`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FromImport {
    /// The submodule `p.n`.
    Submodule,
    /// What the body of `p` binds `n` to after loading `p.n` (`from .n import n`).
    Attribute,
    /// What the body of `p` binds `n` to (`def n`, `from .other import n`) when no statement
    /// binding it loads `p.n` first: the first import of `p.n` anywhere replaces it, so it
    /// depends on the order modules are imported in. Also any name of a package heki could not
    /// read.
    Open,
}

/// The rest of `target` past the module `package.name`, `""` for the module itself.
fn past_module<'t>(target: &'t str, package: &str, name: &str) -> Option<&'t str> {
    (target.strip_prefix(package))
        .and_then(|t| t.strip_prefix('.'))
        .and_then(|t| t.strip_prefix(name))
}

/// What the star imports of a module bind a name to that the module binds no other way
/// ([`ProjectDecls::star_binding`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum StarBinding {
    /// No star import binds it, as far as heki reads the modules they name: a module outside
    /// the project, which only the catalog describes, is not followed.
    Unbound,
    /// A star import binds it to `target`, the name read on the module it imports
    /// (`pkg.utils._utils.fetch`), and every other star import binding it binds the same
    /// object: the name read on `origin`, the module whose own statement binds it.
    Bound { target: String, origin: String },
    /// A star import binds it to `target` through an `__all__` heki cannot read, which may list
    /// the name or not, and no star import binds it to another object: it holds the object of
    /// `origin` or stays unbound.
    BoundOrUnbound { target: String, origin: String },
    /// It may hold an object heki cannot name: a star import binds it through a module heki
    /// could not read or an `__all__` heki cannot read; or star imports bind it to different
    /// objects (`try: from ._speedups import *` with a fallback), which one of a module outside
    /// the project may do for any name, and which of them ran last is not known.
    Open,
}

/// The asker of the readers of what a class binds after its body that take none: the code of
/// test modules, which sees every store ([`ProjectDecls::bound_after_body`]).
const EVERY_STORE: Asker = Asker::Tests;

/// The code that asks what a project name holds (R1). A test module's stores and patches
/// ([`ModuleDecls::test_module`]) run only while the test runner runs the tests, never in
/// production, so they bind the name again for the code of test modules alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Asker {
    /// The code of a module that is no test module, and every fact of the declarations.
    Production,
    /// The code of a test module.
    Tests,
}

impl Asker {
    /// The code of a module that is a test module as `test_module` says.
    pub fn of(test_module: bool) -> Self {
        if test_module {
            Self::Tests
        } else {
            Self::Production
        }
    }
}

/// The project classes implementing a project protocol structurally
/// ([`ProjectDecls::protocol_implementations`]), each list `None` past [`CHA_CANDIDATE_LIMIT`]
/// (or for a protocol without members).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ImplementedBy {
    /// Every implementing class: test code runs with the production and the test modules.
    every: Option<Vec<String>>,
    /// Those of modules that are no test modules ([`ModuleDecls::test_module`]): production
    /// code runs without the tests, so an instance of a class only test code defines never
    /// reaches it through the protocol.
    production: Option<Vec<String>>,
}

impl ImplementedBy {
    /// The implementing classes whose instances the code `asker` names may hold.
    pub(crate) fn listed(&self, asker: Asker) -> Option<&[String]> {
        match asker {
            Asker::Production => self.production.as_deref(),
            Asker::Tests => self.every.as_deref(),
        }
    }
}

/// What a project name of a definition holds where code reads it ([`ProjectDecls::name_holds`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum NameHolds {
    /// The object its statement made, and no other.
    Definition,
    /// The object its statement made, or the named object `0` (by fqn) a star import after the
    /// statement binds it to.
    Also(String),
    /// Possibly an object heki cannot name.
    Unknown,
}

/// How a call reaches the object it calls ([`TypeCtx::call_result`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CalledThrough {
    /// A read of the object's name (`Base()`, `make = lib.build` then `make()`), which may hold
    /// another object than the definition ([`ProjectDecls::name_holds`]).
    Name,
    /// A class object a value holds by its type (`cls` in a class method, a parameter of
    /// `type[Base]`): the class or a subclass, whatever the class's name holds.
    ClassObject,
}

/// What binds a project name again past its definition ([`ProjectDecls::rebinding`]).
#[derive(Debug, Clone, PartialEq, Eq)]
enum Rebinding {
    None,
    /// Another named object, by fqn.
    To(String),
    /// An object heki cannot name.
    Unknown,
}

/// What one star import binds a name to ([`ProjectDecls::star_import_binds`]).
enum StarSource {
    /// It binds no such name.
    Nothing,
    /// It imports a module outside the project, which may bind any name.
    Anything,
    /// It binds the name ([`StarBinding::Bound`]), or binds it to an object heki cannot name
    /// (`None`).
    Binds(Option<(String, String)>),
    /// It binds the name or leaves it ([`StarBinding::BoundOrUnbound`]).
    MayBind(String, String),
}

/// Whether a module's namespace holds a name once its body has run, as its own statements and
/// its star imports bind it ([`ProjectDecls::module_holds`]).
#[derive(Debug, Clone, PartialEq, Eq)]
enum Holds {
    No,
    /// The name read on the module whose own statement binds it.
    Yes(String),
    /// That name or none ([`StarBinding::BoundOrUnbound`]).
    YesOrNo(String),
    /// Through a star import heki cannot follow ([`StarBinding::Open`]).
    Maybe,
}

/// How far [`ProjectDecls::follow`] chases a name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Chase {
    /// Through re-exports ([`ProjectDecls::canonical`]).
    Reexports,
    /// Through re-exports, `None` past one its module binds again
    /// ([`ProjectDecls::canonical_value`]).
    Values,
    /// Through re-exports and the module aliases they name ([`ProjectDecls::object_named`]), for
    /// a read in the code the [`Asker`] names.
    Objects(Asker),
    /// [`Self::Objects`] up to a name that names a type ([`ModuleDecls::type_names`]), which a
    /// type expression reads as that type, whatever object its module also binds to it
    /// ([`ProjectDecls::type_name`]).
    Types,
    /// [`Self::Reexports`] for the class a class statement names as a base, read as a type
    /// checker reads it ([`ProjectDecls::declared_mro`]).
    Bases,
    /// [`Self::Objects`] for the class an annotation names ([`ProjectDecls::declared_ty`]).
    Declared,
}

impl Chase {
    /// The code a module alias on the way is rebound for ([`ProjectDecls::alias_rebound`]): that
    /// of the read for a value ([`Self::Objects`]); a type, which type checkers read from the
    /// declarations, asks as production code.
    fn asker(self) -> Asker {
        match self {
            Chase::Objects(asker) => asker,
            _ => Asker::Production,
        }
    }

    /// Whether the chase reads a name as a type checker does: past a module's `if
    /// TYPE_CHECKING:` import of a name it binds no other way
    /// ([`ModuleDecls::type_checking_binding`]), and past the class object of a class or a
    /// subclass its `__getattr__` serves under the name (`-> type[C]`). At run time the hook
    /// may serve another object under it, or none, so no chase deciding what a name holds or
    /// runs does.
    fn reads_type_checking(self) -> bool {
        matches!(self, Chase::Types | Chase::Bases | Chase::Declared)
    }

    /// Whether the chase reads an annotation, which names what a type checker reads for a name
    /// first: its `if TYPE_CHECKING:` import before what the module's `__getattr__` serves at
    /// run time ([`ProjectDecls::unbound_name`]). A class base is the class the hook serves.
    fn reads_annotations(self) -> bool {
        matches!(self, Chase::Types | Chase::Declared)
    }
}

/// What [`ProjectDecls::follow`] finds.
struct Followed {
    name: String,
    /// The name is the object a class or function statement made rather than what it holds
    /// once its module has run.
    definition: bool,
    /// The chase went past a binding that names only the class a type checker reads
    /// ([`Chase::reads_type_checking`]): at run time the name may hold another class.
    declared_only: bool,
}

/// `a`, `a.b`, and `a.b.c` of `a.b.c`.
fn dotted_prefixes(name: &str) -> impl Iterator<Item = &str> {
    name.match_indices('.')
        .map(|(dot, _)| &name[..dot])
        .chain(std::iter::once(name))
}

/// Where a special method of an instance comes from ([`ProjectDecls::special_method_owner`]),
/// from the least to the most code it may run.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum MethodOwner {
    /// `object`'s, which runs nothing else.
    Object,
    /// The interpreter's own of a builtin type, which may run the same of the items it holds
    /// (a container's comparison, hash, or `repr()`, an exception's string of its arguments).
    Builtin,
    /// May be the one this class outside the project defines.
    Library(String),
    /// May be code of the project.
    Project,
}

/// What a dotted fqn names inside the project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Symbol<'a> {
    Module,
    Class(&'a ClassDecl),
    Function(FuncKey, &'a FunctionDecl),
    Global(Ty),
    /// A name a project module binds itself that heki has no declaration for, or a name under
    /// one: a module global it holds no type of ([`ModuleDecls::unknown_globals`]). Calling it
    /// is unresolved.
    Unknown,
    /// A name under a project module heki could not read.
    Unread,
    External,
}

/// The answers kept in a [`SharedMemo`] over the declarations record what deciding them read.
impl ReadLog for ProjectDecls {
    type Reads = DeclKeys;

    fn recording(&self) -> bool {
        self.recorder.on()
    }

    fn isolated<A>(&self, decide: impl FnOnce() -> A) -> (A, Arc<DeclKeys>) {
        let (answer, reads) = self.reads_of(decide);
        (answer, Arc::new(reads.unwrap_or_default()))
    }

    fn replay(&self, reads: Arc<DeclKeys>) {
        ProjectDecls::replay(self, reads);
    }
}

/// The definitions of a method in the subclasses of a class, each with the class that defines it
/// ([`ProjectDecls::overriding_definitions`]).
type Overriding = Arc<[(String, FuncKey)]>;

/// The parts past a class of the MROs of its subclasses ([`ProjectDecls::super_tails`]).
#[derive(Debug, Default)]
struct SuperTails {
    /// Each part once: `None` for an MRO without the class.
    tails: Box<[Option<Arc<[String]>>]>,
    /// By name, the parts along which a class the class's own MRO does not have may bind it: in
    /// its body ([`ClassDecl::members`]), by a store of its module ([`ClassDecl::rebound_attrs`]),
    /// or as the `__init__` a decorator generates.
    by_name: FxHashMap<String, Vec<usize>>,
    /// The parts along which such a class may bind any name: a base outside the project, a class
    /// other modules bind names on ([`ProjectDecls::rebound_owner`]) or whose instances may change
    /// class, and an MRO without the class.
    any_name: Vec<usize>,
}

/// The first subclasses of a class that are instances of a tested class too
/// ([`ProjectDecls::first_subclasses_of_both`]).
type FirstOfBoth = Option<Arc<[String]>>;

impl ProjectDecls {
    pub fn new(modules: impl IntoIterator<Item = impl Into<Arc<ModuleDecls>>>) -> Self {
        let mut out = Self::default();
        for m in modules {
            let m = m.into();
            out.modules.insert(m.module_name.clone(), m);
        }
        out.rebuild_indexes();
        out
    }

    /// The declarations [`Self::new`] makes of `modules`, with the indexes [`Self::derived`]
    /// gave of declarations of the same modules instead of deriving them again.
    pub fn with_derived(
        modules: impl IntoIterator<Item = Arc<ModuleDecls>>,
        derived: DerivedDecls,
    ) -> Self {
        let DerivedDecls {
            indexes:
                Indexes {
                    subclasses,
                    production_subclasses,
                    property_names,
                    returning_names,
                    binding_names,
                    alias_names,
                    frozen,
                    built,
                    typed_dicts,
                    protocol_classes,
                    protocols,
                    grown_elsewhere,
                    rebound_elsewhere,
                    rebound_in_tests,
                    getattr_called,
                    getattr_open,
                    changed_paths,
                    copy_registered,
                    families,
                    setstate_called,
                    pytest_modules,
                    rebound_owners,
                },
            elsewhere,
            field_values,
            held_values,
        } = derived;
        // Every field: a new one is either derived from the modules, and kept in
        // `DerivedDecls`, or an answer kept per lookup, which new declarations start without.
        Self {
            modules: (modules.into_iter())
                .map(|m| (m.module_name.clone(), m))
                .collect(),
            pytest_modules,
            subclasses,
            production_subclasses,
            property_names,
            returning_names,
            binding_names,
            alias_names,
            typed_dicts,
            frozen,
            built,
            protocol_classes,
            protocols,
            grown_elsewhere,
            rebound_elsewhere,
            rebound_in_tests,
            getattr_called,
            getattr_open,
            rebound_owners,
            elsewhere,
            field_values,
            held_values,
            setstate_called,
            changed_paths,
            copy_registered,
            families,
            recorder: Default::default(),
            mros: Default::default(),
            lines: Default::default(),
            class_constants: Default::default(),
            attr_joins: Default::default(),
            attr_candidates: Default::default(),
            found_before_stores: Default::default(),
            held_attrs: Default::default(),
            binds: Default::default(),
            constructed_values: Default::default(),
            overriding: Default::default(),
            first_of_both: Default::default(),
            first_definitions: Default::default(),
            private_families: Default::default(),
            super_runs: Default::default(),
            super_lookups: Default::default(),
            super_tails: Default::default(),
            copies: Default::default(),
            capacities: Default::default(),
            star_bindings: Default::default(),
            late_star_bindings: Default::default(),
            catalog_attributes: Default::default(),
            class_object_attributes: Default::default(),
            effect_methods_replaced: Default::default(),
            object_attr_reads: Default::default(),
            attr_reads: Default::default(),
        }
    }

    /// The indexes derived from the modules ([`Self::with_derived`]).
    pub fn derived(&self) -> DerivedDecls {
        DerivedDecls {
            indexes: self.indexes(),
            elsewhere: self.elsewhere.clone(),
            field_values: self.field_values.clone(),
            held_values: self.held_values.clone(),
        }
    }

    /// Replace (or add) one module's declarations; the derived indexes are rebuilt because a
    /// base may be canonicalized through any module.
    pub fn replace(&mut self, decls: impl Into<Arc<ModuleDecls>>) {
        let decls = decls.into();
        self.modules.insert(decls.module_name.clone(), decls);
        self.rebuild_indexes();
    }

    /// Forget a deleted module.
    pub fn remove(&mut self, module: &str) {
        if self.modules.remove(module).is_some() {
            self.rebuild_indexes();
        }
    }

    /// Run `f` and return, with its result, the keys it read of these declarations (through
    /// any lookup: names, classes and their hierarchies, functions, property names).
    pub fn record<T>(&self, f: impl FnOnce() -> T) -> (T, DeclKeys) {
        let (out, recorded) = self.recorder.record(f);
        (out, recorded.into_keys())
    }

    /// Note a key read during [`Self::record`].
    fn read(&self, note: impl FnOnce(&mut ReadKeys)) {
        self.recorder.with(|recorded| note(&mut recorded.keys));
    }

    /// What differs in the derived indexes between `before` (an earlier version,
    /// [`Self::indexes`]) and now: the classes whose direct subclasses changed, the property
    /// names that appeared or disappeared, and the classes that became or stopped being frozen,
    /// a `TypedDict`, or a protocol.
    fn index_changes(&self, before: &Indexes) -> DeclKeys {
        let mut out = DeclKeys::default();
        for class in before.subclasses.keys().chain(self.subclasses.keys()) {
            if before.subclasses.get(class) != self.subclasses.get(class)
                || before.production_subclasses.get(class) != self.production_subclasses.get(class)
            {
                out.insert(KeyKind::Subclasses, class);
            }
        }
        fn differ<T: Tallied>(out: &mut DeclKeys, kind: KeyKind, a: &NameSet<T>, b: &NameSet<T>) {
            for key in names_in_one(a, b) {
                out.insert(kind, key);
            }
        }
        differ(
            &mut out,
            KeyKind::PropertyName,
            &before.property_names,
            &self.property_names,
        );
        differ(
            &mut out,
            KeyKind::ReturningName,
            &before.returning_names,
            &self.returning_names,
        );
        differ(
            &mut out,
            KeyKind::BindingName,
            &before.binding_names,
            &self.binding_names,
        );
        differ(
            &mut out,
            KeyKind::AliasName,
            &before.alias_names,
            &self.alias_names,
        );
        differ(&mut out, KeyKind::ClassFact, &before.frozen, &self.frozen);
        differ(
            &mut out,
            KeyKind::ClassFact,
            &before.typed_dicts,
            &self.typed_dicts,
        );
        differ(
            &mut out,
            KeyKind::ClassFact,
            &before.protocol_classes,
            &self.protocol_classes,
        );
        differ(
            &mut out,
            KeyKind::GrownGlobal,
            &before.grown_elsewhere,
            &self.grown_elsewhere,
        );
        differ(
            &mut out,
            KeyKind::GrownGlobal,
            &before.rebound_elsewhere,
            &self.rebound_elsewhere,
        );
        differ(
            &mut out,
            KeyKind::GrownGlobal,
            &before.rebound_in_tests,
            &self.rebound_in_tests,
        );
        differ(
            &mut out,
            KeyKind::GrownGlobal,
            &before.getattr_called,
            &self.getattr_called,
        );
        differ(
            &mut out,
            KeyKind::ClassFact,
            &before.copy_registered,
            &self.copy_registered,
        );
        differ(
            &mut out,
            KeyKind::ReboundOwner,
            &before.rebound_owners,
            &self.rebound_owners,
        );
        for module in names_in_one(&before.getattr_open, &self.getattr_open) {
            out.insert(KeyKind::GrownGlobal, &format!("{module}.__getattr__"));
        }
        for class in before.built.keys().chain(self.built.keys()) {
            if before.built.get(class) != self.built.get(class) {
                out.insert(KeyKind::ClassFact, class);
            }
        }
        for p in before.protocols.keys().chain(self.protocols.keys()) {
            if before.protocols.get(p) != self.protocols.get(p) {
                out.insert(KeyKind::Protocol, p);
            }
        }
        for &(kind, level, asker) in before.families.keys().chain(self.families.keys()) {
            let key = (kind, level, asker);
            if before.families.get(&key) != self.families.get(&key) {
                out.insert(KeyKind::ClassFact, family_key(kind, level));
            }
        }
        if before.setstate_called != self.setstate_called {
            out.insert(KeyKind::ClassFact, stores::SETSTATE_KEY);
        }
        for name in before
            .pytest_modules
            .keys()
            .chain(self.pytest_modules.keys())
        {
            if before.pytest_modules.get(name) != self.pytest_modules.get(name) {
                out.insert(KeyKind::PytestName, name);
            }
        }
        let changed_paths = before
            .changed_paths
            .keys()
            .chain(self.changed_paths.keys())
            .filter(|package| {
                before.changed_paths.get(*package) != self.changed_paths.get(*package)
            });
        for above in changed_paths.flat_map(|package| dotted_prefixes(package)) {
            out.insert(KeyKind::PackagePath, above);
        }
        out
    }

    /// The joins only the completed declarations decide, which [`DeclPasses`] compares across
    /// an update.
    fn completed_joins(&self) -> CompletedJoins {
        (
            self.elsewhere.clone(),
            self.field_values.clone(),
            self.held_values.clone(),
            self.rebound_owners.clone(),
        )
    }

    fn indexes(&self) -> Indexes {
        Indexes {
            subclasses: self.subclasses.clone(),
            production_subclasses: self.production_subclasses.clone(),
            property_names: self.property_names.clone(),
            returning_names: self.returning_names.clone(),
            binding_names: self.binding_names.clone(),
            alias_names: self.alias_names.clone(),
            frozen: self.frozen.clone(),
            built: self.built.clone(),
            typed_dicts: self.typed_dicts.clone(),
            protocol_classes: self.protocol_classes.clone(),
            protocols: self.protocols.clone(),
            grown_elsewhere: self.grown_elsewhere.clone(),
            rebound_elsewhere: self.rebound_elsewhere.clone(),
            rebound_in_tests: self.rebound_in_tests.clone(),
            getattr_called: self.getattr_called.clone(),
            getattr_open: self.getattr_open.clone(),
            changed_paths: self.changed_paths.clone(),
            copy_registered: self.copy_registered.clone(),
            families: self.families.clone(),
            setstate_called: self.setstate_called,
            pytest_modules: self.pytest_modules.clone(),
            rebound_owners: self.rebound_owners.clone(),
        }
    }

    fn rebuild_indexes(&mut self) {
        self.forget_class_reads();
        self.lines
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        self.class_constants.clear();
        self.attr_joins.clear();
        self.attr_candidates.clear();
        self.found_before_stores.clear();
        self.held_attrs.clear();
        self.binds.clear();
        self.constructed_values.clear();
        self.overriding.clear();
        self.first_of_both.clear();
        self.private_families.clear();
        self.super_runs.clear();
        self.super_lookups.clear();
        self.super_tails.clear();
        self.copies.clear();
        self.capacities.clear();
        self.star_bindings.clear();
        self.late_star_bindings.clear();
        self.catalog_attributes.clear();
        self.class_object_attributes.clear();
        self.effect_methods_replaced.clear();
        self.object_attr_reads.clear();
        // What other modules change, which deciding what a module's `__getattr__` serves reads
        // (`Self::getattr_open`) while the indexes are built: as for new declarations, nothing
        // until each is built again.
        self.rebound_elsewhere.clear();
        self.rebound_in_tests.clear();
        self.getattr_called.clear();
        self.elsewhere = stores::Elsewhere::default();
        self.getattr_open.clear();
        // Maintenance, not a lookup of an analysis.
        let recording = std::mem::take(self.recorder.active.get_mut());
        self.build_indexes();
        *self.recorder.active.get_mut() = recording;
    }

    /// Clear the answers kept along the bases of classes: the MROs, the first definitions along
    /// them, and the attribute reads. A base is read through names [`Self::follow`] decides
    /// with `rebound_elsewhere`, `getattr_called`, and `getattr_open`, and an attribute read
    /// over the families too, so they are cleared each time [`Self::build_indexes`] sets one of
    /// those: a lookup while the indexes are built answers as it did with what was built then.
    fn forget_class_reads(&mut self) {
        self.mros.clear();
        self.first_definitions.clear();
        self.attr_reads.clear();
    }

    fn build_indexes(&mut self) {
        let out = &*self;
        let mut subclasses: FxHashMap<String, Vec<String>> = FxHashMap::default();
        let mut in_tests = FxHashSet::default();
        let mut property_names = FxHashSet::default();
        let mut returning_names = FxHashSet::default();
        let mut binding_names = FxHashSet::default();
        let mut alias_names = FxHashSet::default();
        let mut pytest_modules: FxHashMap<String, Vec<String>> = FxHashMap::default();
        let plugins = fixtures::plugin_modules(out.modules.values().map(|m| &**m));
        for m in out.modules.values() {
            for name in fixtures::indexed_names(m, plugins.as_ref()) {
                (pytest_modules.entry(name.to_owned()).or_default()).push(m.module_name.clone());
            }
            if let Some(key) = fixtures::conftest_key(m) {
                (pytest_modules.entry(key).or_default()).push(m.module_name.clone());
            }
            for (qualname, class) in &m.classes {
                let fqn = format!("{}.{qualname}", m.module_name);
                if m.test_module {
                    in_tests.insert(fqn.clone());
                }
                for (attr, named) in &class.named_attrs {
                    if named.names_objects() {
                        alias_names.insert(attr.clone());
                    }
                }
                // A class a type checker reads as a subclass may be one at run time: an
                // instance of the base may be one of it.
                for base in class.bases.iter().filter(|b| !is_unknown_base(b)) {
                    subclasses
                        .entry(out.chase(base, Chase::Bases))
                        .or_default()
                        .push(fqn.clone());
                }
            }
            for (qualname, f) in &m.functions {
                // A method is read by the name its class holds it under (`_Parser__run` of
                // `def __run`).
                let name = mangling::member_name(qualname);
                if f.reads_as_property() {
                    property_names.insert(name.clone().into_owned());
                }
                // A function returning what calls return is listed in pass 1 too, before its
                // completion decides what it returns: a name the completion adds to the index
                // would change no key pass 1's changes name.
                if f.returns_param.is_some() || f.returns_entry.is_some() || f.forwards.is_some() {
                    returning_names.insert(name.clone().into_owned());
                }
                if callers_bind_params(&m.module_name, qualname, f) != 0 {
                    binding_names.insert(name.into_owned());
                }
            }
        }
        for subs in (subclasses.values_mut()).chain(pytest_modules.values_mut()) {
            subs.sort();
            subs.dedup();
        }
        self.production_subclasses = (subclasses.iter())
            .filter(|(_, subs)| subs.iter().any(|c| in_tests.contains(c)))
            .map(|(class, subs)| {
                let production = subs.iter().filter(|c| !in_tests.contains(*c));
                (class.clone(), production.cloned().collect())
            })
            .collect();
        self.subclasses = Metered::new(subclasses);
        self.pytest_modules = Metered::new(pytest_modules);
        self.property_names = Metered::new(property_names);
        self.returning_names = Metered::new(returning_names);
        self.binding_names = Metered::new(binding_names);
        self.alias_names = Metered::new(alias_names);
        // Before the indexes below: `Self::value_classes` of a family's class reads it.
        self.families = Metered::new(self.family_members());
        self.forget_class_reads();
        self.typed_dicts = TYPED_DICT_BASES
            .iter()
            .flat_map(|b| self.subclasses_of(b, Asker::Tests))
            .collect();
        let (frozen, built) = self.transform_builds();
        (self.frozen, self.built) = (Metered::new(frozen), Metered::new(built));
        self.protocol_classes = Metered::new(self.declared_protocols());
        self.protocols = Metered::new(self.protocol_implementations());
        self.grown_elsewhere = Metered::new(self.globals_changed_elsewhere(|m| &m.grown_globals));
        self.rebound_elsewhere =
            Metered::new(self.globals_rebound(|m| m.rebound_globals_if(false)));
        self.rebound_in_tests = Metered::new(self.globals_rebound(|m| m.rebound_globals_if(true)));
        self.forget_class_reads();
        self.getattr_called = (self
            .globals_changed_elsewhere(|m| &m.getattr_loads)
            .into_iter())
        .filter_map(|hook| {
            let module = hook.strip_suffix(".__getattr__")?;
            let rebinds = self.module(module).is_some_and(|m| m.getattr_rebinds);
            rebinds.then(|| module.to_owned())
        })
        .collect();
        self.forget_class_reads();
        self.setstate_called = self.modules.values().any(|m| m.calls_setstate);
        self.elsewhere = self.stores_elsewhere();
        self.file_stores_through_globals();
        let named = (self.rebound_elsewhere.iter().chain(&self.rebound_in_tests))
            .flat_map(|fqn| fqn.match_indices('.').map(|(dot, _)| &fqn[..dot]));
        self.rebound_owners = (named.chain(self.rebound_by_store_owners()))
            .map(str::to_owned)
            .collect();
        let (field_values, held_values) = self.joined_field_values();
        (self.field_values, self.held_values) =
            (Metered::new(field_values), Metered::new(held_values));
        self.getattr_open = Metered::new(self.getattr_hooks_changed());
        self.forget_class_reads();
        self.changed_paths = Metered::new(self.package_path_changes());
        self.copy_registered = self
            .modules
            .values()
            .flat_map(|m| &m.copy_registrations)
            .map(|c| self.canonical(c))
            .collect();
        // Last: what a name of another module is reads every index above.
        let mut aliased: FxHashMap<String, Vec<String>> = FxHashMap::default();
        for m in self.modules.values() {
            for key in fixtures::aliased_parametrize(m, |callee| {
                self.object_named(callee, Asker::Production)
            }) {
                (aliased.entry(key).or_default()).push(m.module_name.clone());
            }
        }
        for (key, modules) in self.fixture_binders() {
            (aliased.entry(key).or_default()).extend(modules);
        }
        for (key, mut modules) in aliased {
            modules.sort();
            modules.dedup();
            self.pytest_modules.insert(key, modules);
        }
    }

    /// [`Self::changed_paths`].
    fn package_path_changes(&self) -> BTreeMap<String, PathChange> {
        let mut out: BTreeMap<String, PathChange> = BTreeMap::new();
        let mut join = |package: String, change: PathChange| {
            let joined = out.entry(package).or_insert(change);
            *joined = (*joined).max(change);
        };
        for m in self.modules.values() {
            if m.unread && m.is_package {
                join(m.module_name.clone(), PathChange::Replaced);
            }
            for (package, change) in m.path_changes.iter().flat_map(|changes| changes.iter()) {
                join(self.canonical(package), *change);
            }
        }
        out
    }

    /// The canonical fqns of the globals that another module than their owner lists in
    /// `changed` (`ModuleDecls::grown_globals`, `ModuleDecls::getattr_loads`).
    fn globals_changed_elsewhere(
        &self,
        changed: impl Fn(&ModuleDecls) -> &BTreeSet<String>,
    ) -> FxHashSet<String> {
        self.globals_listed(changed, |owner, m| owner.module_name != m.module_name)
    }

    /// The canonical fqns of the globals that any module, their owner included, lists in
    /// `changed` (`ModuleDecls::rebound_globals`). The owner's own entries come from a store
    /// through the module object or a patch of a dotted name (`mock.patch("pkg.mod.run")`,
    /// `@patch.object(Local, "run")`), which the module's stores by name
    /// ([`ModuleDecls::rebound_definitions`]) do not show.
    fn globals_rebound(
        &self,
        changed: impl Fn(&ModuleDecls) -> &BTreeSet<String>,
    ) -> FxHashSet<String> {
        self.globals_listed(changed, |_, _| true)
    }

    /// The canonical fqns of the module globals that a module `m` lists in `changed`, where
    /// `counts(owner, m)` holds of the global's module.
    fn globals_listed(
        &self,
        changed: impl Fn(&ModuleDecls) -> &BTreeSet<String>,
        counts: impl Fn(&ModuleDecls, &ModuleDecls) -> bool,
    ) -> FxHashSet<String> {
        let mut out = FxHashSet::default();
        for m in self.modules.values() {
            for fqn in changed(m) {
                let fqn = self.canonical(fqn);
                if (self.split_module(&fqn))
                    .is_some_and(|(owner, rest)| !rest.is_empty() && counts(owner, m))
                {
                    out.insert(fqn);
                }
            }
        }
        out
    }

    /// Whether another project module may grow or rebinds the module global `fqn` (a display
    /// its own module fixes is then fixed no longer), for a read in the code `asker` names.
    pub fn grown_elsewhere(&self, fqn: &str, asker: Asker) -> bool {
        let fqn = self.canonical(fqn);
        self.read(|k| k.note(KeyKind::GrownGlobal, &fqn));
        self.grown_elsewhere.contains(&fqn) || self.rebound_elsewhere_canonical(&fqn, asker)
    }

    /// Whether a project module rebinds or deletes the module global `fqn` through the module
    /// object or a dotted name (a string its own module binds once is then no constant), for a
    /// read in the code `asker` names.
    pub fn rebound_elsewhere(&self, fqn: &str, asker: Asker) -> bool {
        self.rebound_elsewhere_canonical(&self.canonical(fqn), asker)
    }

    /// Whether another project module may rebind the constant `fqn` of a module or a class, for
    /// a read in the code `asker` names: it rebinds the name, or calls the `__getattr__` of the
    /// constant's module, which binds any global it is given ([`Self::rebound_by_getattr`]). Type
    /// checkers keep production code from rebinding a constant declared `Final` (`rebindable`:
    /// not declared so); a test module's store or patch of it still runs under the test runner,
    /// so it rebinds the constant for the code of test modules.
    pub fn constant_rebound(&self, fqn: &str, rebindable: bool, asker: Asker) -> bool {
        if rebindable {
            return self.rebound_elsewhere(fqn, asker);
        }
        let fqn = self.canonical(fqn);
        self.rebound_by_tests(&fqn, asker) || self.rebound_by_getattr(&fqn)
    }

    /// Whether the global `fqn` (canonical) of a module may be bound by the module's
    /// `__getattr__`, which another project module loads and may call with the name, `Final`
    /// or not ([`Self::getattr_called`]).
    fn rebound_by_getattr(&self, fqn: &str) -> bool {
        fqn.rsplit_once('.').is_some_and(|(module, _)| {
            self.read(|k| k.note(KeyKind::GrownGlobal, module));
            self.getattr_called.contains(module)
        })
    }

    /// Whether another project module may bind the global `name` of the project module
    /// `module`: it stores into it or deletes it, by name (`cfg.name = v`, `setattr(cfg,
    /// "name", v)`) or under a name heki cannot read (`setattr(cfg, key, v)`). For a read in the
    /// code `asker` names.
    pub fn global_bound_elsewhere(&self, module: &str, name: &str, asker: Asker) -> bool {
        let fqn = format!("{module}.{name}");
        // The stores are kept by the object a name gives (`ProjectDecls::canonical`); a name
        // the module binds to another module's object is looked up both ways.
        let stored = |fqn: &str| {
            (self.split_module(fqn))
                .is_some_and(|(m, _)| self.global_rebound_by_store(m, fqn, asker))
        };
        let canonical = self.canonical(&fqn);
        self.rebound_elsewhere(&fqn, asker)
            || stored(&fqn)
            || (canonical != fqn && stored(&canonical))
    }

    /// Whether some module may bind a name on the project class `class` (canonical) from
    /// outside its body: a name of a class that is no owner is never rebound
    /// ([`Self::rebound_elsewhere_canonical`]), so its names are not asked one by one. Every
    /// call whose targets are checked asks of each class it may run on, along its MRO.
    fn rebound_owner(&self, class: &str) -> bool {
        self.read(|k| k.note(KeyKind::ReboundOwner, class));
        self.rebound_owners.contains(class)
    }

    /// [`Self::rebound_elsewhere`] of `fqn`, canonical as it is (an attribute of a class along
    /// an MRO, of a module's function): a dotted name rebinds it, or a store heki types by its
    /// receiver ([`Self::rebound_by_store`]).
    /// A test module's rebinding counts only when test code asks.
    fn rebound_elsewhere_canonical(&self, fqn: &str, asker: Asker) -> bool {
        self.read(|k| k.note(KeyKind::GrownGlobal, fqn));
        self.rebound_elsewhere.contains(fqn)
            || self.rebound_by_store(fqn, Asker::Production)
            || self.rebound_by_tests(fqn, asker)
            || self.rebound_by_getattr(fqn)
    }

    /// Whether a test module rebinds or deletes `fqn` (canonical), by a dotted name or a store
    /// heki types by its receiver, which only the code of test modules sees.
    pub(super) fn rebound_by_tests(&self, fqn: &str, asker: Asker) -> bool {
        self.read(|k| k.note(KeyKind::GrownGlobal, fqn));
        asker == Asker::Tests
            && (self.rebound_in_tests.contains(fqn) || self.rebound_by_store(fqn, Asker::Tests))
    }

    /// Whether calling the object the project name `fqn` names (a module's function or class,
    /// a class's method read on the class) may run another object than its definition (R1):
    /// the name may hold another object ([`Self::name_holds`]), or the `__init__` constructing
    /// a class runs may be another than its MRO finds ([`Self::lookup_rebound`]). For a call in
    /// the code `asker` names.
    pub fn call_rebound(&self, fqn: &str, asker: Asker) -> bool {
        let fqn = self.canonical(fqn);
        if self.rebinding(&fqn, asker) != Rebinding::None {
            return true;
        }
        self.split_module(&fqn).is_some_and(|(m, rest)| {
            m.classes.contains_key(rest) && self.lookup_rebound(&self.mro(&fqn), "__init__", asker)
        })
    }

    /// What the project name `fqn` (a module's function or class, a class's member read on the
    /// class) holds where code reads it (R1): the object its statement made, unless
    /// [`Self::rebinding`] binds it again; a star import after the definition binds it to the
    /// object another module's name holds, which is that module's definition while its own
    /// name holds nothing else.
    pub(crate) fn name_holds(&self, fqn: &str, asker: Asker) -> NameHolds {
        let fqn = self.canonical(fqn);
        match self.rebinding(&fqn, asker) {
            Rebinding::None => NameHolds::Definition,
            Rebinding::To(other) if self.rebinding(&other, asker) == Rebinding::None => {
                NameHolds::Also(other)
            }
            Rebinding::To(_) | Rebinding::Unknown => NameHolds::Unknown,
        }
    }

    /// Whether the project name `fqn` holds the object its statement made, and no other
    /// ([`Self::name_holds`]).
    pub(crate) fn holds_definition(&self, fqn: &str, asker: Asker) -> bool {
        self.rebinding(&self.canonical(fqn), asker) == Rebinding::None
    }

    /// Whether the name of the project class `class` holds that class on every path: nothing
    /// binds it again ([`Self::holds_definition`]), and its module binds it to no other object
    /// on some path ([`ModuleDecls::aliases`], [`ModuleDecls::alias_paths`]: `Timeout =
    /// TimeoutError` on Python 3.11 and later, `class Timeout(Exception)` before). An
    /// annotation names the class statement, while the code reads what the path bound.
    pub(crate) fn holds_class_alone(&self, class: &str, asker: Asker) -> bool {
        let class = self.canonical(class);
        self.holds_definition(&class, asker)
            && self.split_module(&class).is_some_and(|(m, rest)| {
                !m.aliases.contains_key(rest) && !m.alias_paths.contains_key(rest)
            })
    }

    /// What binds the project name `fqn` (canonical) again, past its definition
    /// ([`Self::global_rebinding`]). A member read on a class through its name (`C.m`,
    /// `Outer.Inner.m`) is another object when the module global its qualname starts with is,
    /// or when the lookup of a name along the MRO of a class on the way may find another
    /// object than the class bodies bind ([`Self::lookup_rebound`]).
    fn rebinding(&self, fqn: &str, asker: Asker) -> Rebinding {
        let Some((m, rest)) = self.split_module(fqn).filter(|(_, rest)| !rest.is_empty()) else {
            return Rebinding::None;
        };
        let Some((owner, _)) = rest.rsplit_once('.') else {
            return self.global_rebinding(m, fqn, rest, asker);
        };
        let class_of = |qualname: &str| format!("{}.{qualname}", m.module_name);
        let member_rebound = || {
            rest.match_indices('.').any(|(at, _)| {
                let class = class_of(&rest[..at]);
                let name = rest[at + 1..].split('.').next().unwrap_or_default();
                self.is_project_class(&class) && self.lookup_rebound(&self.mro(&class), name, asker)
            })
        };
        let top = rest.split('.').next().unwrap_or(rest);
        let rebound = self.is_project_class(&class_of(owner))
            && (member_rebound()
                || self.global_rebinding(m, &class_of(top), top, asker) != Rebinding::None);
        if rebound {
            Rebinding::Unknown
        } else {
            Rebinding::None
        }
    }

    /// What binds the module global `name` of `m` (`fqn`, canonical), a definition of the
    /// module, again past its statement: the module binds it to another object
    /// ([`ModuleDecls::rebound_definitions`]: a store, a deletion, `globals()` or `exec`, a
    /// store of its `__code__`), another module stores into it or deletes it, by name (`lib.f =
    /// g`, `setattr(lib, "f", g)`) or under a name heki cannot read (`setattr(lib, name, g)`),
    /// or replaces its code (`lib.f.__code__ = ...`), or a star import after its statement
    /// binds it ([`Self::late_star_binding`]: to the object it names, or to one heki cannot
    /// name).
    fn global_rebinding(&self, m: &ModuleDecls, fqn: &str, name: &str, asker: Asker) -> Rebinding {
        if m.rebound_definitions.contains(name)
            || self.rebound_elsewhere_canonical(fqn, asker)
            || self.rebound_elsewhere_canonical(&format!("{fqn}.__code__"), asker)
            || self.global_rebound_by_store(m, fqn, asker)
        {
            return Rebinding::Unknown;
        }
        match self.late_star_binding(m, name) {
            StarBinding::Unbound => Rebinding::None,
            StarBinding::BoundOrUnbound { .. } | StarBinding::Open => Rebinding::Unknown,
            // A star import binding the name to the definition itself (a module importing it
            // from here) leaves it.
            StarBinding::Bound { target, .. } => match self.object_named(&target, asker) {
                object if object == fqn => Rebinding::None,
                object => Rebinding::To(object),
            },
        }
    }

    /// Whether what looking `name` up along `mro` (canonical classes) finds may be another
    /// object than the class bodies bind (R1): a project class before the first whose body
    /// binds the name, or that one, binds it again: its module stores it on the class object or
    /// on `self` outside the body (`ClassDecl::rebound_attrs`), its class body binds it again
    /// or replaces the method's code ([`ModuleDecls::rebound_definitions`]), or another module
    /// stores into it, deletes it, or replaces its code ([`Self::rebound_elsewhere`]); or the
    /// project gives a project class of `mro` other bases (`__bases__`), or its instances
    /// another class (`__class__`); or the lookup reaches a base that names only the class a
    /// type checker reads ([`Self::declared_only_base`]) before a class binding the name. For a
    /// read or a call in the code `asker` names.
    pub(crate) fn lookup_rebound(&self, mro: &[String], name: &str, asker: Asker) -> bool {
        let mut found = false;
        for c in mro.iter() {
            let Some((m, qualname, decl)) = self
                .split_module(c)
                .and_then(|(m, q)| Some((m, q, m.classes.get(q)?)))
            else {
                if !found && self.declared_only_base(c) {
                    return true;
                }
                continue;
            };
            let stored = |attr: &str| self.bound_on_class(c, attr, asker);
            let rebinds_name = || {
                stored(name)
                    || (!m.rebound_definitions.is_empty()
                        && m.rebound_definitions
                            .contains(format!("{qualname}.{name}").as_str()))
                    || (self.rebound_owner(c)
                        && self.rebound_elsewhere_canonical(&format!("{c}.{name}.__code__"), asker))
            };
            if (!found && rebinds_name())
                || stored("__bases__")
                || stored("__class__")
                || self.swap_rebinds(c, decl, name, asker)
            {
                return true;
            }
            // A `def` some paths through the body pass none of leaves the next class's binding.
            found |= decl.members.contains(name) && decl.defined_on(name) == DefinedOn::Every;
        }
        false
    }

    /// Whether a store in a method of the project class `class` (canonical, `decl`) giving the
    /// receiver a new subclass of its own class ([`ClassDecl::own_class_swaps`]) may bind `name`
    /// for a lookup on the receiver, for a read in the code `asker` names. The new class
    /// derives from the receiver's class alone, so its MRO is that class's MRO behind it: it
    /// binds only the names its namespace binds, and `__class__`, unless creating it may run
    /// code that binds more. Creating it runs the `__init_subclass__` found along the
    /// receiver's MRO and the receiver's metaclass, so every name stays bound when a class the
    /// receiver may be (`class`, a subclass, or a class along the MRO of one) defines
    /// `__init_subclass__` in its body or code binds it after the body, has a metaclass heki
    /// does not know, or has a base outside the project other than a plain one. So does one
    /// defining or binding `__setattr__` or `__class__`, which run on the store instead of
    /// setting the class, and a family past [`DISPATCH_CLASS_LIMIT`].
    fn swap_rebinds(&self, class: &str, decl: &ClassDecl, name: &str, asker: Asker) -> bool {
        if decl.own_class_swaps.is_empty() {
            return false;
        }
        if decl.own_class_swaps.contains(name) {
            return true;
        }
        self.swap_runs_code(class, asker)
    }

    /// Whether giving an instance of the project class `class` (canonical) a new subclass of its
    /// own class may run code that binds names on the new class, as [`Self::swap_rebinds`]
    /// lists, for a read in the code `asker` names: a walk over `class` and its subclasses that
    /// reads the MRO of each, and stops at the first class past [`DISPATCH_CLASS_LIMIT`], so each
    /// lookup asking it costs at most that many classes.
    fn swap_runs_code(&self, class: &str, asker: Asker) -> bool {
        let hooks = ["__init_subclass__", "__setattr__", "__class__"];
        let runs_code = |c: &String| {
            if !self.is_project_class(c) {
                return !PLAIN_BASES.contains(&c.as_str());
            }
            self.class(c).is_none_or(|d| {
                d.custom_metaclass
                    || (hooks.iter())
                        .any(|h| d.code_attrs.contains(*h) || self.bound_on_class(c, h, asker))
            })
        };
        let budget = Budget::unmetered("heki_effect::resolver::ProjectDecls::swap_runs_code");
        let mut visited = 0;
        let found = reach(
            &budget,
            [class],
            |c, out| out.extend(self.direct_subclasses(c, asker).iter().map(String::as_str)),
            |c| {
                visited += 1;
                match visited > DISPATCH_CLASS_LIMIT || self.mro(c).iter().any(runs_code) {
                    true => Visit::Stop(()),
                    false => Visit::Expand,
                }
            },
        );
        found != Answer::Known(None)
    }

    /// Whether a call of `method` looked up `on` an instance or a class object of `class` may
    /// run another object than the class bodies bind ([`Self::instance_lookup_rebound`],
    /// [`Self::lookup_rebound`]): its targets are then not every implementation it can run,
    /// and what it returns is open ([`crate::types::Obj::open`]). The MRO is read from `class`,
    /// or from past `class` itself with `skip_self` (`super()`). For a call in the code `asker`
    /// names.
    pub(crate) fn rebound_on(
        &self,
        (class, on): (&str, LookupOn),
        skip_self: bool,
        method: &str,
        asker: Asker,
    ) -> bool {
        let mro = self.mro(&self.canonical(class));
        let mro = &mro[usize::from(skip_self).min(mro.len())..];
        match on {
            LookupOn::Instance => self.instance_lookup_rebound(mro, method, asker),
            LookupOn::Class => self.lookup_rebound(mro, method, asker),
        }
    }

    /// [`Self::lookup_rebound`] for a lookup on an instance: also when code binds the name on an
    /// instance through a receiver typed with a class of `mro`, which may hold it, and the lookup
    /// finds a plain method under it ([`Self::bound_on_instances`], [`Self::plain_method`]).
    /// The method question is asked once, and only when such a store exists: a walk of the MRO
    /// per class of it would be quadratic in its depth.
    pub(crate) fn instance_lookup_rebound(&self, mro: &[String], name: &str, asker: Asker) -> bool {
        let bound_on_instances = || {
            mro.iter().any(|c| {
                (self.split_module(c))
                    .and_then(|(m, q)| m.classes.get(q))
                    .is_some_and(|decl| self.bound_on_instances(c, decl, name, asker))
            })
        };
        self.lookup_rebound(mro, name, asker)
            || (bound_on_instances() && mro.first().is_some_and(|m| self.plain_method(m, name)))
    }

    /// Whether the base `base` of an MRO ([`Self::mro`]) names only the class a type checker
    /// reads ([`Self::declared_mro`]): a name its module binds only under `if TYPE_CHECKING:`,
    /// or the class object of a class or a subclass its module's `__getattr__` serves. At run
    /// time the module may serve another class under it.
    fn declared_only_base(&self, base: &str) -> bool {
        self.follow(base, Chase::Bases)
            .is_some_and(|found| found.declared_only)
    }

    /// Whether another project module may change what the module global `fqn` holds: grow it
    /// or rebind it, or only rebind it when it holds `display` and that is a tuple or a
    /// string. For a read in the code `asker` names.
    pub fn changed_elsewhere(&self, fqn: &str, display: &SmallDisplay, asker: Asker) -> bool {
        if display.is_immutable() {
            self.rebound_elsewhere(fqn, asker)
        } else {
            self.grown_elsewhere(fqn, asker)
        }
    }

    /// For every project protocol, the project classes implementing it structurally: those
    /// whose members (along their project MRO) include every member the protocol and its
    /// protocol bases define, without a project base that implements it too (CHA reaches the
    /// subclasses from there). An explicit subclass is one of them.
    fn protocol_implementations(&self) -> FxHashMap<String, ImplementedBy> {
        let mut protocols = Vec::new();
        let mut classes = Vec::new();
        let mut in_tests = FxHashSet::default();
        for m in self.modules.values() {
            for q in m.classes.keys() {
                let fqn = format!("{}.{q}", m.module_name);
                if self.protocol_classes.contains(&fqn) {
                    protocols.push(fqn);
                } else {
                    if m.test_module {
                        in_tests.insert(fqn.clone());
                    }
                    classes.push(fqn);
                }
            }
        }
        let mut out = FxHashMap::default();
        if protocols.is_empty() {
            return out;
        }
        // The members of each class along its project MRO (protocols: their protocol bases).
        let closure = |fqn: &str, only_protocols: bool| -> FxHashSet<&str> {
            let mut names = FxHashSet::default();
            for c in self.mro(fqn).iter() {
                if let Some(d) = self.class(c)
                    && (!only_protocols || self.protocol_classes.contains(c))
                {
                    names.extend(d.members.iter().map(String::as_str));
                }
            }
            names
        };
        let members: FxHashMap<&str, FxHashSet<&str>> = classes
            .iter()
            .map(|c| (c.as_str(), closure(c, false)))
            .collect();
        for p in &protocols {
            let mut required = closure(p, true);
            required.retain(|n| !IMPLICIT_MEMBERS.contains(n));
            if required.is_empty() {
                let unlisted = ImplementedBy {
                    every: None,
                    production: None,
                };
                out.insert(p.clone(), unlisted);
                continue;
            }
            // A class naming the protocol as a base implements it whatever its methods take.
            // Decided once per class: the roots below ask again for each class along an MRO.
            let implementers: FxHashSet<&str> = (classes.iter())
                .map(String::as_str)
                .filter(|c| {
                    (members.get(c)).is_some_and(|m| required.iter().all(|n| m.contains(n)))
                        && (self.mro(c).iter().any(|b| b == p)
                            || required.iter().all(|n| self.takes_protocol_calls(p, c, n)))
                })
                .collect();
            let satisfies = |c: &str| implementers.contains(c);
            // The implementers that no other implementer the code sees covers. Production code
            // sees no test class, so a production class under a test base that implements the
            // protocol too is a root of its own there.
            let roots = |seen: &dyn Fn(&str) -> bool| -> Vec<String> {
                let mut roots: Vec<String> = (classes.iter())
                    .filter(|c| seen(c) && satisfies(c))
                    .filter(|c| {
                        (self.mro(c).iter().skip(1)).all(|b| b == p || !seen(b) || !satisfies(b))
                    })
                    .cloned()
                    .collect();
                roots.sort();
                roots
            };
            let found = roots(&|_| true);
            let production = roots(&|c| !in_tests.contains(c));
            let listed = |found: Vec<String>| (found.len() <= CHA_CANDIDATE_LIMIT).then_some(found);
            let entry = ImplementedBy {
                every: listed(found),
                production: listed(production),
            };
            out.insert(p.clone(), entry);
        }
        out
    }

    /// Whether the member `name` of the class `class` can take every call the member `name` of
    /// the project protocol `protocol` is declared to take, when both are methods: it binds every
    /// such call ([`FunctionDecl::takes_calls_of`]), each of its parameters a call binds to one
    /// of the protocol's method takes every class that one is declared with, and it returns only
    /// classes the protocol's method is declared to return ([`Self::takes_declared`]). Anything
    /// else, or a definition whose parameters may not be those it binds, is taken to.
    fn takes_protocol_calls(&self, protocol: &str, class: &str, name: &str) -> bool {
        let method = |class: &str| {
            let key = self.mro_method(class, name)?;
            let decl = self.function_decl(&key)?;
            Some((key, decl))
        };
        let (Some((declared, d)), Some((own, o))) = (method(protocol), method(class)) else {
            return true;
        };
        let plain = |f: &FunctionDecl| {
            f.is_method
                && f.called_as_defined
                && !(f.is_staticmethod || f.is_classmethod || f.is_property)
                && !(f.definitions_differ || f.overloaded)
        };
        if !plain(d) || !plain(o) {
            return true;
        }
        if !o.takes_calls_of(d) {
            return false;
        }
        let (Some(given), Some(taken)) = (
            self.method_signature_classes(&declared),
            self.method_signature_classes(&own),
        ) else {
            return true;
        };
        // The parameters a call binds to each other: by position, and by name.
        let shared = usize::from(d.positional_params.min(o.positional_params));
        let by_name =
            (d.keyword_only(true)).filter_map(|(at, name, _)| Some((at, o.keyword_param(name)?)));
        let param = |classes: &SignatureClasses, at: usize| classes.params.get(at).cloned();
        (1..shared)
            .map(|at| (at, at))
            .chain(by_name)
            .all(|(at, own_at)| {
                let (taken, given) = (param(taken, own_at), param(given, at));
                self.takes_declared_classes(&taken.unwrap_or_default(), &given.unwrap_or_default())
            })
            && self.takes_declared_classes(&given.returns, &taken.returns)
    }

    /// [`ModuleDecls::signature_classes`] of the project function `key`.
    fn method_signature_classes(&self, key: &FuncKey) -> Option<&SignatureClasses> {
        self.modules
            .get(&key.module)?
            .signature_classes(&key.qualname)
    }

    /// Whether what an annotation naming the classes `taken` declares may hold every object one
    /// naming the classes `given` declares: each of `given` is taken by one of `taken`
    /// ([`Self::takes_declared`]). An annotation naming no class takes and gives anything.
    fn takes_declared_classes(&self, taken: &[Box<str>], given: &[Box<str>]) -> bool {
        taken.is_empty()
            || given
                .iter()
                .all(|g| taken.iter().any(|t| self.takes_declared(t, g)))
    }

    /// Whether a parameter declared with the class `taken` takes every argument declared with the
    /// class `given`: `false` only when heki knows an instance of `given` that is no instance of
    /// `taken`, also where other instances of `given` are (a `Mapping` that is no `dict`, an
    /// `object`, a project class with a subclass deriving from `taken`). `taken` is then a builtin
    /// class of [`CONCRETE_BUILTINS`] or a project class that is not a protocol, `given` is not
    /// `taken`, does not derive from it and does not promote to it ([`NUMERIC_PROMOTIONS`]), and
    /// is `object`, a builtin class of [`CONCRETE_BUILTINS`], an ABC of [`ABSTRACT_CONTAINERS`], or
    /// a project class with no base outside the project.
    fn takes_declared(&self, taken: &str, given: &str) -> bool {
        let (taken, given) = (self.canonical(taken), self.canonical(given));
        let decided_taker = CONCRETE_BUILTINS.contains(&taken.as_str())
            || (self.is_project_class(&taken) && !self.is_protocol(&taken));
        if taken == given
            || !decided_taker
            || NUMERIC_PROMOTIONS.contains(&(given.as_str(), taken.as_str()))
        {
            return true;
        }
        if given == "builtins.object"
            || CONCRETE_BUILTINS.contains(&given.as_str())
            || ABSTRACT_CONTAINERS.contains(&given.as_str())
        {
            return false;
        }
        if !self.is_project_class(&given) {
            return true;
        }
        let mro = self.mro(&given);
        let outside = |b: &String| !self.is_project_class(b) && b != "builtins.object";
        mro.contains(&taken) || mro.iter().any(outside)
    }

    /// The project classes implementing the project protocol `class` structurally whose
    /// instances the code `asker` names may hold (`Self::protocol_implementations`); `None`
    /// when `class` is no protocol or too many do.
    pub fn protocol_implementers(&self, class: &str, asker: Asker) -> Option<&[String]> {
        self.protocol(class)?.listed(asker)
    }

    /// Whether `class` is a project protocol that declares the member `name` itself or through
    /// its protocol bases: an access through a value typed with it is an access of the
    /// protocol's member, whatever class implements it.
    pub fn protocol_declares(&self, class: &str, name: &str) -> bool {
        // Whether the class is a protocol decides, not its implementations, which any module
        // can change (`Self::protocol`).
        self.is_protocol(class)
            && self.mro(class).iter().any(|c| {
                self.class(c).is_some_and(|d| d.members.contains(name)) && self.is_protocol(c)
            })
    }

    /// Whether the canonical project class `class` is a protocol (PEP 544): one of its bases
    /// is `typing.Protocol` or `typing_extensions.Protocol` (also `Protocol[T]`), through
    /// re-exports. A project module re-exporting it (a compatibility module importing it from
    /// `typing` or `typing_extensions`) decides, so the answer is a class fact of the class.
    pub fn is_protocol(&self, class: &str) -> bool {
        self.read(|k| k.note(KeyKind::ClassFact, class));
        self.protocol_classes.contains(class)
    }

    /// [`Self::protocol_classes`]: the classes with a base [`PROTOCOL_BASES`] lists, through
    /// re-exports.
    fn declared_protocols(&self) -> FxHashSet<String> {
        let mut out = FxHashSet::default();
        for m in self.modules.values() {
            for (q, c) in &m.classes {
                if c.bases
                    .iter()
                    .any(|b| PROTOCOL_BASES.contains(&self.canonical(b).as_str()))
                {
                    out.insert(format!("{}.{q}", m.module_name));
                }
            }
        }
        out
    }

    /// `Some` when the project class `class` is a protocol: with the project classes
    /// implementing it structurally, which [`ImplementedBy::listed`] gives for the code that
    /// asks.
    pub(crate) fn protocol(&self, class: &str) -> Option<&ImplementedBy> {
        self.read(|k| k.note(KeyKind::Protocol, class));
        self.protocols.get(class)
    }

    /// The frozen project classes, and the project classes a PEP 681 `dataclass_transform`
    /// builds: through a decorator function carrying it, or through a base class or metaclass
    /// carrying it (the classes deriving from it, or using it or a subclass of it as their
    /// metaclass, and their subclasses). Frozen are `ClassDecl::is_frozen`
    /// (`@dataclass(frozen=True)`, `NamedTuple`), and the classes a
    /// `dataclass_transform(frozen_default=True)` builds unless they pass `frozen=False`.
    ///
    /// The fields a built class declares itself are keyword-only as the `kw_only=` its
    /// transform's decorator call or its class statement passes says, or as the transform's
    /// `kw_only_default` says when it passes none. A class keyword of a base may also apply to a
    /// class deriving from it (the runtime decides): one other than the default leaves the
    /// setting unknown.
    fn transform_builds(&self) -> (FxHashSet<String>, FxHashMap<String, Built>) {
        let mut frozen = FxHashSet::default();
        let mut built: FxHashMap<String, Built> = FxHashMap::default();
        let mut build = |class: String, kw_only: Option<bool>, t: &Transform| {
            let mut specifiers: Vec<String> = (t.field_specifiers.iter())
                .map(|s| self.canonical(s))
                .collect();
            specifiers.sort();
            specifiers.dedup();
            match built.entry(class) {
                std::collections::hash_map::Entry::Vacant(e) => {
                    e.insert(Built {
                        kw_only,
                        field_specifiers: specifiers.into(),
                    });
                }
                std::collections::hash_map::Entry::Occupied(mut e) => {
                    let setting = e.get_mut();
                    if setting.kw_only != kw_only {
                        setting.kw_only = None;
                    }
                    setting.field_specifiers =
                        common_specifiers(&setting.field_specifiers, &specifiers);
                }
            }
        };
        let mut transforms = Vec::new();
        let mut metaclass_users = Vec::new();
        for m in self.modules.values() {
            for (q, c) in &m.classes {
                let fqn = || format!("{}.{q}", m.module_name);
                // Whether a decorator function carrying a transform builds the class frozen.
                let mut decorated: Option<bool> = None;
                for dec in &c.decorators {
                    let Symbol::Function(_, d) = self.symbol(&self.canonical(&dec.head)) else {
                        continue;
                    };
                    let Some(t) = &d.transform else {
                        continue;
                    };
                    let frozen = dec.frozen.unwrap_or(t.frozen_default);
                    decorated = Some(decorated.unwrap_or(false) || frozen);
                    build(fqn(), dec.kw_only.or(t.kw_only_default), t);
                }
                if c.is_frozen || decorated == Some(true) {
                    frozen.insert(fqn());
                }
                if let Some(t) = &c.transform {
                    transforms.push((fqn(), t));
                }
                if let Some(meta) = &c.metaclass {
                    metaclass_users.push((fqn(), self.canonical(meta)));
                }
            }
        }
        for (t, transform) in transforms {
            let mut built_by = self.subclasses_of(&t, Asker::Tests);
            let users: Vec<String> = metaclass_users
                .iter()
                .filter(|(_, meta)| *meta == t || built_by.binary_search(meta).is_ok())
                .map(|(fqn, _)| fqn.clone())
                .collect();
            for u in users {
                built_by.extend(self.subclasses_of(&u, Asker::Tests));
                built_by.push(u);
            }
            for b in built_by {
                let mro = self.mro(&b);
                // The first `frozen=` class keyword along the MRO decides.
                let keyword = mro.iter().find_map(|c| self.class(c)?.frozen_keyword);
                if keyword.unwrap_or(transform.frozen_default) {
                    frozen.insert(b.clone());
                }
                let default = transform.kw_only_default;
                let keyword = |c: &String| {
                    self.class(c)
                        .map_or(PassedFlag::Absent, |d| d.kw_only_keyword)
                };
                let inherited = (mro.iter().skip(1).map(keyword))
                    .all(|k| k.is_absent() || k.or(None) == default);
                let own = mro.first().map_or(PassedFlag::Absent, keyword);
                let kw_only = match own {
                    PassedFlag::Absent if !inherited => None,
                    own => own.or(default),
                };
                build(b, kw_only, transform);
            }
        }
        (frozen, built)
    }

    /// What the class object of the project class `class` holds for the class-body names its
    /// annotations declare as instance fields.
    fn field_defaults(&self, class: &str) -> FieldDefaults {
        self.read(|k| k.note(KeyKind::ClassFact, class));
        if self.built.contains_key(class) {
            return FieldDefaults::Replaced;
        }
        match self.class(class).and_then(|d| d.dataclass) {
            Some(Dataclass::Defaults) => FieldDefaults::Kept,
            Some(Dataclass::Slots) => FieldDefaults::Replaced,
            None => FieldDefaults::NoFields,
        }
    }

    pub fn module(&self, name: &str) -> Option<&ModuleDecls> {
        self.read(|k| k.note(KeyKind::Module, name));
        self.modules.get(name).map(Arc::as_ref)
    }

    /// Whether importing `name` (`pkg.config`) loads the project's module of that name: the
    /// project has it, and the packages along the name lead the import to it before any
    /// directory outside the project ([`Self::search_under`] its package).
    pub fn holds_module(&self, name: &str) -> bool {
        self.module(name).is_some()
            && name
                .rsplit_once('.')
                .is_none_or(|(package, _)| self.search_under(package) != Search::Anywhere)
    }

    /// Whether every module whose name starts with `head` (`pkg.parser.`) is one of the
    /// project's: the import looks for the rest of the name under the package `head` names
    /// before its last dot only in directories of the project ([`Self::search_under`]), and no
    /// project module changes the `__path__` of a package the rest of the name may go through.
    pub fn holds_modules_starting_with(&self, head: &str) -> bool {
        // The key of `package` that `search_under` notes changes with the path of any package
        // under it (`KeyKind::PackagePath`).
        head.rsplit_once('.').is_some_and(|(package, _)| {
            self.search_under(package) == Search::Project
                && self
                    .changed_paths
                    .range::<str, _>((Bound::Included(head), Bound::Unbounded))
                    .next()
                    .is_none_or(|(below, _)| !below.starts_with(head))
        })
    }

    /// Where an import looks for the modules directly under `package`, from the packages along
    /// its name: Python finds `a.b.c` on the `__path__` of `a.b`, which it found on the path of
    /// `a`, and `a` on `sys.path`, where heki takes the project's own top-level names to be found
    /// in the project. A regular package of the project is found before anything after the
    /// project's directories; a directory without `__init__.py` is a namespace package, with a
    /// portion in each directory of its parent's path, in that order. A module that is not a
    /// package is not followed (binding `__path__` makes it one).
    fn search_under(&self, package: &str) -> Search {
        let mut search = Search::ProjectFirst;
        for name in dotted_prefixes(package) {
            match self.module(name) {
                Some(m) if !m.is_package => return Search::Anywhere,
                Some(_) => search = Search::Project,
                None => {}
            }
            self.read(|k| k.note(KeyKind::PackagePath, name));
            search = match self.changed_paths.get(name) {
                None => search,
                Some(PathChange::Appended) => search.max(Search::ProjectFirst),
                Some(PathChange::Replaced) => return Search::Anywhere,
            };
        }
        search
    }

    /// Longest project-module prefix of `fqn` and the remaining dotted part. A whole name that
    /// is a module is its package's attribute when the package binds it to something else
    /// ([`FromImport::Attribute`]): `pkg.parse` after `from pkg import parse` is the function
    /// `pkg/__init__.py` imports with `from .parse import parse`. A longer name keeps the
    /// module (`pkg.parse.parse` is what `from pkg.parse import parse` binds, which takes the
    /// module `pkg.parse` itself).
    fn split_module<'s>(&self, fqn: &'s str) -> Option<(&ModuleDecls, &'s str)> {
        let mut found = None;
        let module = module_prefix(fqn, |prefix| {
            found = self.module(prefix);
            found.is_some()
        })?;
        if module.len() == fqn.len()
            && let Some((package, name)) = fqn.rsplit_once('.')
            && self.from_import(package, name) == FromImport::Attribute
            && let Some(package) = self.module(package)
        {
            return Some((package, name));
        }
        Some((found?, fqn.get(module.len() + 1..).unwrap_or("")))
    }

    /// What `from package import name` binds, and `name` read on the module `package`, when
    /// the project has the module `package.name`. Python takes the attribute `name` of
    /// `package` once its `__init__.py` has run and imports the submodule only when there is
    /// none; the first import of a submodule binds it on its package, and a later binding in
    /// the package's body replaces it. So the package's last binding of `name` decides: none,
    /// or an import of the submodule itself, leaves the submodule; an import, alias, or star
    /// import whose object is read through the submodule (`from .parse import parse`, `parse =
    /// parse.parse` after `from . import parse`, `from .parse import *`) is bound after the
    /// submodule was loaded, for good; any other binding holds only until something first
    /// imports the submodule. A star import of a module whose own binding is an import of the
    /// submodule leaves the submodule too, also when an `__all__` heki cannot read may leave
    /// the name unbound.
    pub fn from_import(&self, package: &str, name: &str) -> FromImport {
        let Some(decls) = self.module(package) else {
            return FromImport::Submodule;
        };
        if decls.unread {
            return FromImport::Open;
        }
        // An import the package's body binds again (`try: from ._speedups import parse` with a
        // fallback, or a later assignment) holds whichever binding ran last.
        if !decls.aliases.contains_key(name)
            && decls.imports.contains_key(name)
            && decls.fixed_import(name).is_none()
        {
            return FromImport::Open;
        }
        // The object the package's binding names: its import or alias, or the one a star
        // import takes the name from when the package binds it no other way.
        let star;
        let bound = match decls.imports.get(name).or_else(|| decls.aliases.get(name)) {
            Some(target) => Some(target.as_str()),
            None if decls.binds(name) => return FromImport::Open,
            None => match self.star_binding(decls, name) {
                StarBinding::Unbound => None,
                StarBinding::Bound { origin, .. } | StarBinding::BoundOrUnbound { origin, .. }
                    if past_module(&origin, package, name) == Some("") =>
                {
                    return FromImport::Submodule;
                }
                StarBinding::Bound { target, .. } => {
                    star = target;
                    Some(star.as_str())
                }
                StarBinding::BoundOrUnbound { .. } | StarBinding::Open => {
                    return FromImport::Open;
                }
            },
        };
        match bound.map(|target| past_module(target, package, name)) {
            Some(Some("")) => FromImport::Submodule,
            Some(Some(rest)) if rest.starts_with('.') => FromImport::Attribute,
            Some(_) => FromImport::Open,
            None => FromImport::Submodule,
        }
    }

    /// What the star imports of the module `m` bind `name` to, for a name `m` binds no other
    /// way ([`ModuleDecls::binds`]). `from s import *` binds the names `s` lists in its
    /// `__all__` ([`ModuleDecls::exports`]), and without one the public names (no leading
    /// underscore) the namespace of `s` holds, those its own star imports bind among them.
    /// Through an `__all__` heki cannot read (built at run time, changed in place), it binds
    /// any name the namespace may hold to an object heki cannot name. A star import of a
    /// module outside the project binds names only the catalog describes; it leaves open a
    /// name another star import binds. The answer is kept for the life of the indexes.
    pub(crate) fn star_binding(&self, m: &ModuleDecls, name: &str) -> StarBinding {
        if m.star_imports.is_none() || m.binds(name) {
            return StarBinding::Unbound;
        }
        let key = (m.module_name.clone(), name.to_owned());
        self.kept(&self.star_bindings, key, || {
            let mut held = FxHashMap::default();
            held.insert(m.module_name.clone(), Holds::No);
            self.stars_bind(m, name, &mut held, 0)
        })
    }

    /// What the star imports of `m` that run after the statement of its module-level definition
    /// `name` bind the name to ([`ModuleDecls::late_stars`]), as [`Self::stars_bind`] reads
    /// them, except that a module outside the project may bind it to any object (open). The
    /// answer is kept for the life of the indexes.
    fn late_star_binding(&self, m: &ModuleDecls, name: &str) -> StarBinding {
        let Some(&from) = m.late_stars.as_deref().and_then(|late| late.get(name)) else {
            return StarBinding::Unbound;
        };
        let key = (m.module_name.clone(), name.to_owned());
        self.kept(&self.late_star_bindings, key, || {
            let stars = m.star_imports.as_deref().unwrap_or_default();
            let mut held = FxHashMap::default();
            held.insert(m.module_name.clone(), Holds::No);
            let late = stars.get(from as usize..).unwrap_or_default();
            match self.sources_bind(late, name, &mut held, 0) {
                (_, true) => StarBinding::Open,
                (binding, false) => binding,
            }
        })
    }

    /// Whether `from source import *`, a star import of the module `importer`, may bind `name`:
    /// a module outside the project may bind any name; one of the project binds what
    /// [`Self::star_binding`] reads through it.
    pub fn star_import_may_bind(&self, importer: &str, source: &str, name: &str) -> bool {
        let mut held = FxHashMap::default();
        held.insert(importer.to_owned(), Holds::No);
        !matches!(
            self.star_import_binds(source, name, &mut held, 1),
            StarSource::Nothing
        )
    }

    /// [`Self::star_binding`] for the star imports of `m`, which `depth` star imports nest;
    /// `held` keeps what [`Self::module_holds`] answered so far, and `No` for the modules it is
    /// still answering, so a star import back into one of them binds nothing more: each module
    /// is read once.
    fn stars_bind(
        &self,
        m: &ModuleDecls,
        name: &str,
        held: &mut FxHashMap<String, Holds>,
        depth: usize,
    ) -> StarBinding {
        let sources = m.star_imports.as_deref().unwrap_or_default();
        match self.sources_bind(sources, name, held, depth) {
            (StarBinding::Bound { .. } | StarBinding::BoundOrUnbound { .. }, true) => {
                StarBinding::Open
            }
            (binding, _) => binding,
        }
    }

    /// What the star imports of the modules `sources` bind `name` to, as [`Self::stars_bind`]
    /// reads them, past the modules outside the project; and whether one of them imports such
    /// a module.
    fn sources_bind(
        &self,
        sources: &[String],
        name: &str,
        held: &mut FxHashMap<String, Holds>,
        depth: usize,
    ) -> (StarBinding, bool) {
        let mut outside = false;
        let mut binding = StarBinding::Unbound;
        for source in sources {
            let (target, origin, always) =
                match self.star_import_binds(source, name, held, depth + 1) {
                    StarSource::Nothing => continue,
                    StarSource::Anything => {
                        outside = true;
                        continue;
                    }
                    StarSource::Binds(Some((target, origin))) => (target, origin, true),
                    StarSource::MayBind(target, origin) => (target, origin, false),
                    StarSource::Binds(None) => return (StarBinding::Open, outside),
                };
            binding = match binding {
                StarBinding::Unbound if always => StarBinding::Bound { target, origin },
                StarBinding::Unbound => StarBinding::BoundOrUnbound { target, origin },
                StarBinding::Bound { origin: kept, .. }
                | StarBinding::BoundOrUnbound { origin: kept, .. }
                    if kept != origin =>
                {
                    return (StarBinding::Open, outside);
                }
                // Whichever ran last, the name holds the object of `origin`, and it stays
                // unbound only when no star import binds it for certain.
                StarBinding::BoundOrUnbound { .. } if always => {
                    StarBinding::Bound { target, origin }
                }
                kept => kept,
            };
        }
        (binding, outside)
    }

    /// What `from source import *` binds `name` to ([`Self::stars_bind`]), `source` nested
    /// `depth` star imports deep.
    fn star_import_binds(
        &self,
        source: &str,
        name: &str,
        held: &mut FxHashMap<String, Holds>,
        depth: usize,
    ) -> StarSource {
        let Some(s) = self.module(source) else {
            return StarSource::Anything;
        };
        if s.unread {
            return StarSource::Binds(None);
        }
        let read_there = || format!("{source}.{name}");
        let listed = match s.exports.as_deref() {
            Some(names) if names.iter().any(|n| n == name) => true,
            Some(_) => return StarSource::Nothing,
            // An `__all__` heki cannot read may list the name or not.
            None if s.binds("__all__") => {
                return match self.module_holds(s, name, held, depth) {
                    Holds::No => StarSource::Nothing,
                    Holds::Yes(origin) | Holds::YesOrNo(origin) => {
                        StarSource::MayBind(read_there(), origin)
                    }
                    Holds::Maybe => StarSource::Binds(None),
                };
            }
            None if name.starts_with('_') => return StarSource::Nothing,
            None => false,
        };
        match self.module_holds(s, name, held, depth) {
            Holds::Yes(origin) => StarSource::Binds(Some((read_there(), origin))),
            // A listed name the module does not bind is the submodule the import loads.
            Holds::No if listed => StarSource::Binds(Some((read_there(), read_there()))),
            Holds::No => StarSource::Nothing,
            Holds::YesOrNo(origin) if !listed => StarSource::MayBind(read_there(), origin),
            // A listed name the module may leave unbound is its object or the submodule.
            Holds::YesOrNo(_) | Holds::Maybe => StarSource::Binds(None),
        }
    }

    /// Whether the namespace of the module `s`, nested `depth` star imports deep, holds `name`
    /// once its body has run ([`Self::stars_bind`]).
    fn module_holds(
        &self,
        s: &ModuleDecls,
        name: &str,
        held: &mut FxHashMap<String, Holds>,
        depth: usize,
    ) -> Holds {
        if s.binds(name) {
            // An import the module does not bind again holds the object it imports.
            let origin = s.fixed_import(name).cloned();
            return Holds::Yes(origin.unwrap_or_else(|| format!("{}.{name}", s.module_name)));
        }
        if s.star_imports.is_none() {
            return Holds::No;
        }
        if let Some(holds) = held.get(&s.module_name) {
            return holds.clone();
        }
        if depth == MAX_STAR_IMPORT_DEPTH {
            return Holds::Maybe;
        }
        held.insert(s.module_name.clone(), Holds::No);
        let holds = match self.stars_bind(s, name, held, depth) {
            StarBinding::Unbound => Holds::No,
            StarBinding::Bound { origin, .. } => Holds::Yes(origin),
            StarBinding::BoundOrUnbound { origin, .. } => Holds::YesOrNo(origin),
            StarBinding::Open => Holds::Maybe,
        };
        held.insert(s.module_name.clone(), holds.clone());
        holds
    }

    /// The direct project subclasses of the canonical class `class` whose instances the code
    /// `asker` names may hold: production code runs without the tests, so a class only a test
    /// module defines never reaches it through a base. A fact that production and test code read
    /// alike, where one more class can only make the answer more cautious, asks for every
    /// subclass ([`Asker::Tests`]).
    fn direct_subclasses(&self, class: &str, asker: Asker) -> &[String] {
        self.read(|k| k.note(KeyKind::Subclasses, class));
        let listed = match asker {
            Asker::Production => {
                (self.production_subclasses.list(class)).or_else(|| self.subclasses.list(class))
            }
            Asker::Tests => self.subclasses.list(class),
        };
        listed.unwrap_or(&[])
    }

    /// Chase re-exports (`pkg.Foo` where `pkg/__init__.py` does `from .sub import Foo`).
    pub fn canonical(&self, fqn: &str) -> String {
        self.chase(fqn, Chase::Reexports)
    }

    /// [`Self::canonical`] for a value read through the name (a constant, a small display):
    /// `None` when a module on the way binds the name it re-exports again
    /// ([`ModuleDecls::fixed_import`]).
    pub fn canonical_value(&self, fqn: &str) -> Option<String> {
        self.follow(fqn, Chase::Values).map(|found| found.name)
    }

    /// `fqn` chased as `how` says (at most `MAX_ALIAS_CHASE` steps).
    fn chase(&self, fqn: &str, how: Chase) -> String {
        self.follow(fqn, how)
            .map_or_else(|| fqn.to_owned(), |found| found.name)
    }

    /// [`Self::chase`]: `None` only for [`Chase::Values`]. A module alias names the object it
    /// bound (`_orig = fetch`, then `fetch = _patched`), so a definition the module binds again
    /// stays that definition past it ([`Followed::definition`]).
    fn follow(&self, fqn: &str, how: Chase) -> Option<Followed> {
        let aliases = matches!(how, Chase::Objects(_) | Chase::Types | Chase::Declared);
        let values = how == Chase::Values;
        let mut cur = fqn.to_owned();
        let mut aliased_in: Option<String> = None;
        let mut declared_only = false;
        for _ in 0..MAX_ALIAS_CHASE {
            let Some((m, rest)) = self.split_module(&cur) else {
                break;
            };
            if rest.is_empty() {
                break;
            }
            let (first, tail) = match rest.split_once('.') {
                Some((f, t)) => (f, Some(t)),
                None => (rest, None),
            };
            if how == Chase::Types && tail.is_none() && m.type_names.contains_key(first) {
                break;
            }
            // `imports` holds the names an import binds once the module has run
            // (`ModuleImport::rebound_at`): a class or function of the same name is shadowed by
            // it.
            let bound_elsewhere;
            let target = match m.imports.get(first) {
                Some(_) if values && m.fixed_import(first).is_none() => return None,
                // Another binding of the name on another path: one of them ([`Self::named_on_paths`]).
                Some(_) if m.alias_paths.contains_key(first) => break,
                Some(target) => {
                    aliased_in = None;
                    target
                }
                None => {
                    if aliases {
                        let rebound_definition = (m.aliases.contains_key(first)
                            || m.alias_paths.contains_key(first))
                            && (m.classes.contains_key(first) || m.functions.contains_key(first));
                        if rebound_definition
                            && aliased_in.as_deref() == Some(m.module_name.as_str())
                        {
                            return Some(Followed {
                                name: cur,
                                definition: true,
                                declared_only,
                            });
                        }
                    }
                    match m.aliases.get(first) {
                        Some(target)
                            if aliases
                                && !self.alias_rebound(&m.module_name, first, how.asker()) =>
                        {
                            aliased_in = Some(m.module_name.clone());
                            target
                        }
                        Some(_) => break,
                        // A name the module binds no other way is what its star imports bind,
                        // else what its `__getattr__` serves or its `if TYPE_CHECKING:` import
                        // binds.
                        None => match self.star_binding(m, first) {
                            StarBinding::Bound { target, .. } => {
                                aliased_in = None;
                                bound_elsewhere = target;
                                &bound_elsewhere
                            }
                            StarBinding::BoundOrUnbound { .. } | StarBinding::Open if values => {
                                return None;
                            }
                            StarBinding::Unbound => match self.unbound_name(m, first, how) {
                                Some((target, declared)) => {
                                    aliased_in = None;
                                    declared_only |= declared;
                                    bound_elsewhere = target;
                                    &bound_elsewhere
                                }
                                None => break,
                            },
                            StarBinding::BoundOrUnbound { .. } | StarBinding::Open => break,
                        },
                    }
                }
            };
            let next = match tail {
                Some(t) => format!("{target}.{t}"),
                None => target.clone(),
            };
            if next == cur {
                break;
            }
            cur = next;
        }
        Some(Followed {
            name: cur,
            definition: false,
            declared_only,
        })
    }

    /// What the name `name`, which no statement of `m` binds nor a star import, is for the chase
    /// `how`, and whether that names only the class a type checker reads
    /// ([`Followed::declared_only`]): what the module's `__getattr__` serves under it
    /// ([`Self::served_by_getattr`]), a class object that may be a subclass only for the chases
    /// reading names as a type checker does; and for those, what its `if TYPE_CHECKING:` import
    /// binds, first for an annotation.
    fn unbound_name(&self, m: &ModuleDecls, name: &str, how: Chase) -> Option<(String, bool)> {
        let checked = || {
            m.type_checking_binding(name)
                .filter(|_| how.reads_type_checking())
                .map(|target| (target.clone(), true))
        };
        if how.reads_annotations()
            && let Some(found) = checked()
        {
            return Some(found);
        }
        let served = match self.served_by_getattr(m, name) {
            Some(Ty::Ref(target)) => Some((target, false)),
            Some(Ty::Class(class)) if how.reads_type_checking() => Some((class, true)),
            _ => None,
        };
        served.or_else(checked)
    }

    /// What the `__getattr__` of `m` serves under `name` ([`ModuleDecls::getattr_exports`],
    /// or what the hook a factory made serves, [`GetattrExports::made_by`]), unless another
    /// module may make it serve another object ([`Self::getattr_open`]).
    fn served_by_getattr(&self, m: &ModuleDecls, name: &str) -> Option<Ty> {
        let exports = m.getattr_exports.as_deref()?;
        let module = &m.module_name;
        self.read(|k| k.note(KeyKind::GrownGlobal, &format!("{module}.__getattr__")));
        if self.getattr_open.contains(module) {
            return None;
        }
        match exports.made_by.as_deref() {
            None => exports.served.get(name).cloned(),
            // Python calls the hook only for a name the module does not bind.
            Some(_) if m.binds(name) => None,
            Some(made) => self.made_hook(m, made)?.serves(name).map(|(ty, _)| ty),
        }
    }

    /// How `m` lists the names its `__getattr__` serves ([`ModuleDecls::lazy_listing`]), with
    /// those names: the hook's own, or what the hook a factory makes serves under the call's
    /// arguments (a key of the table it takes, a literal name it decides). `None` for a module
    /// whose hook another module may make serve other names ([`Self::getattr_open`]). A listing
    /// of a table another module rebinds or changes, and the literal `__all__` when another
    /// module changes it, are left out ([`Self::table_changed_elsewhere`]): the module's own
    /// display no longer fixes what they hold.
    pub fn lazy_listing<'p>(&'p self, m: &'p ModuleDecls) -> Option<LazyModule<'p>> {
        let listing = m.lazy_listing.as_deref()?;
        if self.getattr_open.contains(&m.module_name) {
            return None;
        }
        let made = (m.getattr_exports.as_deref()).and_then(|e| e.made_by.as_deref());
        let served = match made {
            None => listing.served.to_vec(),
            Some(made) => self.made_hook(m, made)?.served_names(),
        };
        let fixed = |table: &str| {
            let fqn = format!("{}.{table}", m.module_name);
            !self.table_changed_elsewhere(m, &fqn, Asker::Production)
        };
        let listings = (listing.listings.iter())
            .filter(|l| fixed(&l.table))
            .collect();
        let all = listing.all.filter(|_| fixed("__all__"));
        Some(LazyModule {
            listing,
            listings,
            all,
            served,
        })
    }

    /// The hook the call `made` makes for `m` ([`MadeHook`]), the factory's module read through
    /// [`Self::module`], when the call binds the parameters the hook depends on as it needs:
    /// the table to a table of `m`, and each guard of a store to a false literal. The factory
    /// is the function its fqn names in its module, not followed through re-exports: following
    /// names reads what modules serve, which this decides.
    fn made_hook<'p>(
        &'p self,
        m: &'p ModuleDecls,
        made: &'p MadeBy,
    ) -> Option<getattr_exports::Instance<'p>> {
        let (fm, qualname) = self.split_module(&made.factory)?;
        let hook =
            (fm.hook_factories.as_deref()?.get(qualname)?.iter()).find(|h| h.item == made.item)?;
        getattr_exports::Instance::of(m, made, hook)
    }

    /// [`Self::getattr_open`]: the modules with a `__getattr__` heki follows that another
    /// module stores into under a name heki cannot read (`setattr(module, key, v)`, which may
    /// bind a name the hook serves), or one of whose hook's globals another module rebinds or
    /// stores into (its table, the function it calls, the hook itself).
    fn getattr_hooks_changed(&self) -> FxHashSet<String> {
        // Built once for every reader of the declarations: asks as production code.
        let touched = |fqn: &str| {
            self.rebound_elsewhere.contains(fqn)
                || self.rebound_by_getattr(fqn)
                || self.call_rebound(fqn, Asker::Production)
                || (self.split_module(fqn))
                    .is_some_and(|(m, _)| self.global_stored_elsewhere(m, fqn, Asker::Production))
        };
        // The hook's own name and the factories it calls are among its globals (another module
        // may replace their code), and a store under a name heki cannot read touches every
        // global of the module.
        // A hook whose names only a listing reads ([`ModuleDecls::lazy_listing`]) counts too.
        // There the hook's own module binding a name behind the IR is the listing's to decide
        // (a hook caching what it serves binds only names missing from the module): only
        // another module's binding or store counts.
        let touched_elsewhere = |fqn: &str| {
            self.rebound_elsewhere.contains(fqn)
                || self.rebound_elsewhere.contains(&format!("{fqn}.__code__"))
                || self.rebound_by_getattr(fqn)
                || (self.split_module(fqn))
                    .is_some_and(|(m, _)| self.global_stored_elsewhere(m, fqn, Asker::Production))
        };
        (self.modules.values())
            .filter(|m| {
                let listed = (m.lazy_listing.as_deref())
                    .is_some_and(|listing| listing.globals.iter().any(|g| touched_elsewhere(g)));
                let Some(exports) = m.getattr_exports.as_deref() else {
                    return listed;
                };
                let made = (exports.made_by.as_deref()).and_then(|made| self.made_hook(m, made));
                listed
                    || exports.globals.iter().any(|g| touched(g))
                    || made.is_some_and(|made| made.globals().iter().any(|g| touched(g)))
            })
            .map(|m| m.module_name.clone())
            .collect()
    }

    /// Whether another module rebinds or deletes the module alias `name` of `module`
    /// ([`ModuleDecls::aliases`]), for a read in the code `asker` names: it is then no longer the
    /// object its module binds.
    fn alias_rebound(&self, module: &str, name: &str, asker: Asker) -> bool {
        self.rebound_elsewhere_canonical(&format!("{module}.{name}"), asker)
    }

    /// The object the name `fqn` stands for: through re-exports, as [`Self::canonical`], and
    /// through the module aliases it names (`pkg.model._set` for `_set = object.__setattr__` in
    /// `pkg.model`). The name itself stays the alias's: only values are the object. For a read in
    /// the code `asker` names.
    pub fn object_named(&self, fqn: &str, asker: Asker) -> String {
        self.named_through(fqn, Chase::Objects(asker))
    }

    /// The class the name `fqn` names in an annotation: [`Self::object_named`], read as a type
    /// checker reads it ([`Chase::Declared`]).
    fn declared_class(&self, fqn: &str) -> String {
        self.named_through(fqn, Chase::Declared)
    }

    /// The name `fqn` chased as `how` says, also past the class body binding it to another
    /// name ([`Self::class_aliased`]).
    fn named_through(&self, fqn: &str, how: Chase) -> String {
        let named = self.chase(fqn, how);
        self.class_aliased(&named, how.asker())
            .map_or(named, |target| self.chase(&target, how))
    }

    /// The name `Class.attr` stands for when the class body defining `attr` binds it last to one
    /// (`Holder.REQUIRE` of `REQUIRE = staticmethod(require)`, [`Self::class_alias`]); a `def`
    /// of the name before that binding no longer holds it.
    fn class_aliased(&self, fqn: &str, asker: Asker) -> Option<String> {
        let (class, attr) = fqn.rsplit_once('.')?;
        let (m, qualname) = self.split_module(class)?;
        if !m.classes.contains_key(qualname) {
            return None;
        }
        self.class_alias(class, attr, asker)
            .map(|(named, _)| named.to_owned())
    }

    /// The value the name `fqn` gives when its module or class body binds it last to different
    /// objects on different paths ([`ModuleDecls::alias_paths`], [`Self::class_aliases`]): one
    /// of them, each through [`Self::object_named`], a definition of the module or class as the
    /// object its statement made. For a read in the code `asker` names.
    pub(crate) fn named_on_paths(&self, fqn: &str, asker: Asker) -> Option<Ty> {
        let Followed {
            name: named,
            definition,
            ..
        } = self.follow(fqn, Chase::Objects(asker))?;
        if definition {
            return None;
        }
        let (m, rest) = self.split_module(&named)?;
        if let Some(objects) = m.alias_paths.get(rest) {
            let objects = objects.iter().map(|o| {
                let definition = o
                    .strip_prefix(m.module_name.as_str())
                    .and_then(|o| o.strip_prefix('.'))
                    .is_some_and(|q| m.classes.contains_key(q) || m.functions.contains_key(q));
                if definition {
                    o.clone()
                } else {
                    self.object_named(o, asker)
                }
            });
            // Another module storing the name may leave anything there.
            return Ty::one_of(objects)
                .filter(|_| !self.alias_rebound(&m.module_name, rest, asker));
        }
        let (class, attr) = named.rsplit_once('.')?;
        if !self.is_project_class(class) {
            return None;
        }
        let alias = self.class_aliases(class, attr, asker)?;
        if alias.defined.is_none() && alias.names.len() == 1 {
            return None;
        }
        let names = alias
            .names
            .iter()
            .map(|(name, _)| self.object_named(name, asker));
        Ty::one_of(names.chain(alias.defined))
    }

    /// The value the name `fqn` gives: a project global holding an instance is that instance,
    /// a module alias the object it names, a name bound to different objects on different paths
    /// one of them ([`Self::named_on_paths`]), anything else the object of that name. For a read
    /// in the code `asker` names.
    pub(crate) fn named_ty(&self, fqn: &str, asker: Asker) -> Ty {
        if let Some(t) = self.named_on_paths(fqn, asker) {
            return t;
        }
        let fqn = self.object_named(fqn, asker);
        let Symbol::Global(t) = self.symbol(&fqn) else {
            return Ty::Ref(fqn);
        };
        // `symbol` joins the stores of production code: test code also sees those of tests.
        let t = match asker {
            Asker::Production => Some(t),
            Asker::Tests => {
                (self.split_module(&fqn)).and_then(|(m, name)| self.global_type(m, name, asker))
            }
        };
        t.and_then(|t| self.declared_ty(&t)).unwrap_or(Ty::Ref(fqn))
    }

    /// The value of the number or boolean constant `fqn` (`pkg.settings.PAUSE`), through
    /// re-exports ([`Self::canonical_value`]), unless another module rebinds it.
    pub fn literal_constant(&self, fqn: &str, asker: Asker) -> Option<LiteralValue> {
        let fqn = self.canonical_value(fqn)?;
        let (m, rest) = self.split_module(&fqn)?;
        let constant = m.literal_constants.get(rest)?;
        (!self.constant_rebound(&fqn, constant.rebindable, asker))
            .then(|| literal_value(&constant.value))
            .flatten()
    }

    /// Whether the module constant `fqn` names a file ([`ModuleDecls::file_constants`]),
    /// through re-exports, unless another module rebinds it.
    pub fn file_constant(&self, fqn: &str, asker: Asker) -> bool {
        self.canonical_value(fqn).is_some_and(|fqn| {
            self.split_module(&fqn)
                .is_some_and(|(m, rest)| m.file_constants.contains(rest))
                && !self.constant_rebound(&fqn, true, asker)
        })
    }

    /// The value of the string constant `fqn` (`pkg.keys.KEY`, `pkg.model.Model.KEY`), through
    /// re-exports and aliases ([`Self::constant_value`]).
    pub fn str_constant(&self, fqn: &str, asker: Asker) -> Option<&str> {
        self.constant_value(fqn, asker)?.text()
    }

    /// The texts of the items of the tuple constant `fqn` (`pkg.keys.RECORDS`), through
    /// re-exports and aliases ([`Self::constant_value`]), when each item is a string constant.
    pub fn str_tuple(&self, fqn: &str, asker: Asker) -> Option<Vec<&str>> {
        self.tuple_texts(self.constant_value(fqn, asker)?, asker)
    }

    /// The texts of the items of `value` when it is a tuple of string constants.
    fn tuple_texts<'s>(&'s self, value: &'s StrValue, asker: Asker) -> Option<Vec<&'s str>> {
        let StrValue::Tuple(items) = value else {
            return None;
        };
        (items.iter())
            .map(|item| match item {
                StrValue::Alias(fqn) => self.str_constant(fqn, asker),
                item => item.text(),
            })
            .collect()
    }

    /// What the constant `fqn` is bound to, a text or a tuple, through re-exports
    /// ([`Self::canonical_value`]) and constants bound to other constants (at most
    /// `MAX_ALIAS_CHASE` steps).
    fn constant_value(&self, fqn: &str, asker: Asker) -> Option<&StrValue> {
        let mut cur = self.canonical_value(fqn)?;
        for _ in 0..MAX_ALIAS_CHASE {
            let (m, rest) = self.split_module(&cur)?;
            let constant = m.str_constants.get(rest)?;
            if self.constant_rebound(&cur, constant.rebindable, asker) {
                return None;
            }
            match &constant.value {
                StrValue::Alias(next) => cur = self.canonical_value(next)?,
                value => return Some(value),
            }
        }
        None
    }

    /// The value of the class-level string constant `attr` read on an instance of the project
    /// class `class` or on the class object (`self.KEY`, `cls.KEY`, `Model.KEY`): the
    /// definition of `attr` the MRO finds first must be a constant. Read on anything but the
    /// class object the code names, the object may be of a subclass, and the MRO of each must
    /// find the same definition: a subclass defining `attr` again, or listing a base that
    /// defines it before `class` (`class Child(Other, Model)`), reads its own value. A class
    /// that code stores `attr` on (`Child.KEY = "x"`, in its module or another) defines it too:
    /// its own value then hides the inherited constant. A field (`KEY: Final[str] = "x"` in a
    /// dataclass) is no constant on an instance, which holds the value it was given, and on a
    /// class object only while the default stays its class attribute along the way: no class
    /// with `slots=True` or built by a `dataclass_transform`. An instance of a protocol is one
    /// of its structural implementations, which define the name themselves: each must hold the
    /// same constant. A store or patch of a test module counts only for the code of test
    /// modules (`asker`): there the class it stores on defines `attr`, and a constant it
    /// rebinds is none.
    ///
    /// The answer is kept for the life of the indexes: a read of it while recording reads
    /// what computing it read.
    pub fn class_str_constant(
        &self,
        class: &str,
        attr: &str,
        read: ConstantRead,
        asker: Asker,
    ) -> Option<String> {
        let key = (class.to_owned(), attr.to_owned(), read, asker);
        self.kept(&self.class_constants, key, || {
            self.find_class_str_constant(class, attr, read, asker)
        })
    }

    /// The answer `cache` keeps for `key`, or `compute`'s, then kept with what computing it
    /// read of the declarations while recording; a read of a kept answer while recording reads
    /// what computing it read.
    fn kept<K: Eq + std::hash::Hash, T: Clone>(
        &self,
        cache: &KeptAnswers<K, T>,
        key: K,
        compute: impl FnOnce() -> T,
    ) -> T {
        let recording = self.recorder.on();
        // An answer kept without its reads is computed again while recording, to record them.
        let shard = cache.shard(&key);
        let known = shard
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&key)
            .filter(|k| !recording || k.reads.is_some())
            .cloned();
        if let Some(known) = known {
            if let Some(reads) = known.reads.filter(|_| recording) {
                self.replay(reads);
            }
            return known.value;
        }
        let (value, reads) = if recording {
            // What this computation reads, apart from what the recording read before.
            let before = self.recorder.swap(Recorded::default());
            let value = compute();
            let reads = Arc::new(self.recorder.swap(before).into_keys());
            self.replay(Arc::clone(&reads));
            (value, Some(reads))
        } else {
            (compute(), None)
        };
        let known = Kept {
            value: value.clone(),
            reads,
        };
        shard
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(key, known);
        value
    }

    /// What attribute `attr` of an instance of the project class `class` gives a queue
    /// (`crate::capacity`): what the declarations record of every store an instance may hold,
    /// with the attributes and globals the records name followed, in terms of parameters only.
    pub fn attr_capacity(&self, class: &str, attr: &str) -> CapacityOf {
        self.capacity(CapacityOf {
            attrs: BTreeSet::from([(class.to_owned(), attr.to_owned())]),
            ..CapacityOf::default()
        })
    }

    /// What the module global `fqn` gives a queue, as [`Self::attr_capacity`].
    pub fn global_capacity(&self, fqn: &str) -> CapacityOf {
        self.capacity(CapacityOf {
            globals: BTreeSet::from([fqn.to_owned()]),
            ..CapacityOf::default()
        })
    }

    /// `start` resolved through the declarations ([`crate::capacity::resolve_in_decls`], which
    /// keeps the answer of each attribute and global until the indexes change).
    fn capacity(&self, start: CapacityOf) -> CapacityOf {
        crate::capacity::resolve_in_decls(self, start)
    }

    /// The answer kept for an attribute or a global (`name`, a `CapacityOf` naming only it), with
    /// what computing it read. One kept without its reads is no answer while recording: it is
    /// computed again, to record them.
    pub(crate) fn known_capacity(
        &self,
        name: &CapacityOf,
    ) -> Option<(CapacityOf, Option<Arc<DeclKeys>>)> {
        let recording = self.recorder.on();
        self.capacities
            .shard(name)
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(name)
            .filter(|k| !recording || k.reads.is_some())
            .map(|k| (k.value.clone(), k.reads.clone()))
    }

    pub(crate) fn keep_capacity(
        &self,
        name: CapacityOf,
        value: CapacityOf,
        reads: Option<Arc<DeclKeys>>,
    ) {
        self.capacities
            .shard(&name)
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(name, Kept { value, reads });
    }

    /// Run `f`, and return with its result what it read of these declarations while recording
    /// (`None` when not recording), apart from what the recording read before.
    pub(crate) fn reads_of<T>(&self, f: impl FnOnce() -> T) -> (T, Option<DeclKeys>) {
        if !self.recorder.on() {
            return (f(), None);
        }
        let before = self.recorder.swap(Recorded::default());
        let out = f();
        let reads = self.recorder.swap(before).into_keys();
        (out, Some(reads))
    }

    /// Add what computing a kept answer read to the recording.
    pub(crate) fn replay(&self, reads: Arc<DeclKeys>) {
        self.recorder.with(|recorded| recorded.replayed.push(reads));
    }

    /// What the classes whose stores an instance of `class` may hold record of `attr`
    /// (`ClassDecl::attr_capacities`): `class`, its project subclasses, and the project classes
    /// along their MROs. A class defining the attribute without a record, or whose attribute
    /// another module stores, adds an unknown capacity.
    pub(crate) fn stored_attr_capacities(&self, class: &str, attr: &str) -> Vec<CapacityOf> {
        let class = self.canonical(class);
        let mut instances = self.subclasses_of(&class, Asker::Tests);
        instances.push(class);
        let family: BTreeSet<String> = instances
            .iter()
            .flat_map(|c| self.mro(c).to_vec())
            .filter(|c| self.is_project_class(c))
            .collect();
        let mut out = Vec::new();
        for c in &family {
            let decl = self.class(c).expect("a project class has a declaration");
            let defined = decl.members.contains(attr) || decl.rebound_attrs.contains(attr);
            // Built once for every reader of the declarations: asks as production code.
            let elsewhere = self.rebound_elsewhere(&format!("{c}.{attr}"), Asker::Production);
            match decl.attr_capacities.get(attr) {
                Some(stored) if !elsewhere => out.push(stored.clone()),
                None if !defined && !elsewhere => {}
                _ => out.push(CapacityOf::unknown()),
            }
        }
        out
    }

    /// What the module of the global `fqn` records of it (`ModuleDecls::global_capacities`);
    /// unknown without a record, or when another module rebinds it.
    pub(crate) fn stored_global_capacity(&self, fqn: &str) -> CapacityOf {
        let fqn = self.canonical(fqn);
        // Built once for every reader of the declarations: asks as production code.
        let stored = self
            .split_module(&fqn)
            .and_then(|(m, rest)| m.global_capacities.get(rest))
            .filter(|_| !self.rebound_elsewhere(&fqn, Asker::Production));
        stored.cloned().unwrap_or_else(CapacityOf::unknown)
    }

    /// [`Self::class_str_constant`], computed.
    fn find_class_str_constant(
        &self,
        class: &str,
        attr: &str,
        read: ConstantRead,
        asker: Asker,
    ) -> Option<String> {
        let defines = |c: &str| {
            self.class(c)
                .is_some_and(|d| d.members.contains(attr) || d.rebound_attrs.contains(attr))
                || self.rebound_elsewhere(&format!("{c}.{attr}"), asker)
        };
        let class = self.canonical(class);
        let owner = self.mro(&class).iter().find(|m| defines(m))?.clone();
        let fqn = format!("{owner}.{attr}");
        let value = self.str_constant(&fqn, asker)?;
        let defaults = self.field_defaults(&owner);
        let field = self.declares_field(&fqn) && defaults != FieldDefaults::NoFields;
        if field && (read == ConstantRead::Instance || defaults == FieldDefaults::Replaced) {
            return None;
        }
        let mut family = vec![class.clone()];
        if read != ConstantRead::Class {
            family.extend(self.subclasses_of(&class, asker));
        }
        for c in &family {
            let mro = self.mro(c);
            let at = mro.iter().position(|m| defines(m))?;
            // A class with `slots=True` (or built by a transform) ahead of the owner replaces
            // the field's default with its own class attribute.
            let replaced = || {
                mro[..at]
                    .iter()
                    .any(|m| self.field_defaults(m) == FieldDefaults::Replaced)
            };
            if mro[at] != *owner || field && replaced() {
                return None;
            }
        }
        if read != ConstantRead::Class
            && let Some(implementers) = self.protocol(&class)
        {
            let same = |i: &String| {
                self.class_str_constant(i, attr, read, asker).as_deref() == Some(value)
            };
            if !implementers.listed(asker)?.iter().all(same) {
                return None;
            }
        }
        Some(value.to_owned())
    }

    /// Whether the class-level string constant `fqn` declares a field where its class's
    /// annotations declare instance fields (`StrConstant::declares_field`).
    fn declares_field(&self, fqn: &str) -> bool {
        self.split_module(fqn)
            .and_then(|(m, rest)| m.str_constants.get(rest))
            .is_some_and(|c| c.declares_field)
    }

    pub(crate) fn symbol(&self, fqn: &str) -> Symbol<'_> {
        let Some((m, rest)) = self.split_module(fqn) else {
            return Symbol::External;
        };
        if rest.is_empty() {
            return match fqn.rsplit_once('.') {
                Some((package, name)) if self.from_import(package, name) == FromImport::Open => {
                    Symbol::Unknown
                }
                _ => Symbol::Module,
            };
        }
        if m.unread {
            return Symbol::Unread;
        }
        let definition = m.definition_path(rest);
        if let Some(c) = m.classes.get(definition.as_ref()) {
            return Symbol::Class(c);
        }
        if let Some(f) = m.functions.get(definition.as_ref()) {
            let key = FuncKey {
                module: m.module_name.clone(),
                qualname: definition.into_owned(),
            };
            return Symbol::Function(key, f);
        }
        if let Some(t) = self.global_type(m, rest, Asker::Production) {
            return Symbol::Global(t);
        }
        // A name the module does not bind is bound where heki does not read the module: a
        // submodule it does not index (a compiled extension) or a name a star import of a
        // module outside the project binds, which only the catalog describes. A star import of
        // a project module binds what `canonical` reads through it, unless that is an object
        // heki cannot name.
        let head = rest.split('.').next().unwrap_or(rest);
        if m.unknown_globals.contains(head)
            || m.classes.contains_key(head)
            || m.functions.contains_key(head)
            || self.star_binding(m, head) != StarBinding::Unbound
        {
            Symbol::Unknown
        } else {
            Symbol::External
        }
    }

    /// Whether `name`, given as a module's name (`importlib.import_module(name)`,
    /// `sys.modules[name]`), is one heki can take for a module: a project module, or a name
    /// outside the project's definitions (a module outside the project, or one under a project
    /// package that heki does not index), not a class, function, or global of a project module.
    pub(crate) fn names_module(&self, name: &str) -> bool {
        matches!(self.symbol(name), Symbol::Module | Symbol::External)
    }

    /// Whether `fqn` is a name under a project module heki could not read.
    fn under_unread(&self, fqn: &str) -> bool {
        self.split_module(fqn).is_some_and(|(m, _)| m.unread)
    }

    /// Whether `fqn` names a project module or something under one.
    pub(crate) fn in_project_module(&self, fqn: &str) -> bool {
        self.split_module(fqn).is_some()
    }

    /// The target of a call to `fqn`, a name no project definition holds: the external function
    /// the catalog may list, or nothing heki knows when `fqn` is under a project module it could
    /// not read (that module, not the catalog's, is what the name refers to).
    pub(crate) fn outside(&self, fqn: String) -> Callee {
        if self.under_unread(&fqn) {
            Callee::Unresolved
        } else {
            Callee::External(fqn)
        }
    }

    /// The catalog entry of `symbol`, a name the project's code reaches; none for a name under
    /// a project module heki could not read ([`Self::outside`]).
    pub fn catalog<'k>(
        &self,
        kb: &'k EffectiveEcosystemKb,
        symbol: &str,
    ) -> Option<&'k EcosystemEntry> {
        if self.under_unread(symbol) {
            return None;
        }
        kb.lookup(symbol)
    }

    /// The instance the library module variable `fqn` holds for a read or a call of its member
    /// `member` (`sys.stdout.write`), or, with no member, as the value passed on
    /// (`logger.add(sys.stderr)`): one of the class its stub annotation declares
    /// (`typing.TextIO`), followed once. The one rule of a module variable outside the project,
    /// for result types, call targets, and argument classes alike. `None`, the variable staying
    /// the object it names, under a project module; when the catalog names `fqn.member` in any
    /// of its tables (`os.environ.copy`, `unittest.mock.patch.dict`), which answers first as for
    /// any name; and when a project module stores
    /// the variable's name through a receiver of no class heki knows (`sys.stdout = Tee()`),
    /// or through a value that may be any module (`setattr(m, "stdout", Tee())` with
    /// `m = sys.modules["sys"]`), which may bind it to an object of another class. Only a store
    /// naming the variable counts: no real code rebinds `sys.modules` or `sys.stdout` under a
    /// name known only at run time (`setattr(obj, name, v)`), which stores many attributes of
    /// many objects.
    pub(crate) fn followed_module_variable(
        &self,
        fqn: &str,
        member: Option<&str>,
        types: &LibraryTypes<'_>,
    ) -> Option<crate::types::Obj> {
        let named = member.is_some_and(|member| {
            let name = format!("{fqn}.{member}");
            !self.under_unread(&name) && types.ecosystem().names_symbol(&name)
        });
        if self.in_project_module(fqn) || named {
            return None;
        }
        let declared = crate::stub_types::module_variable(types, fqn)?;
        let (_, name) = fqn.rsplit_once('.')?;
        let rebound = self.attr_stored_untyped_by_name(name) || self.global_stored_any_module(name);
        (!rebound).then_some(declared)
    }

    fn class(&self, fqn: &str) -> Option<&ClassDecl> {
        match self.symbol(fqn) {
            Symbol::Class(c) => Some(c),
            _ => None,
        }
    }

    /// The declaration of the project class `fqn`.
    pub fn class_decl(&self, fqn: &str) -> Option<&ClassDecl> {
        self.class(&self.canonical(fqn))
    }

    /// The bases the `class` statement of `class` names, chased as [`Self::mro`] chases them.
    pub fn direct_bases(&self, class: &str) -> Vec<String> {
        let decl = self.class(&self.canonical(class));
        let bases = decl.into_iter().flat_map(|d| &d.bases);
        bases.map(|b| self.chase(b, Chase::Reexports)).collect()
    }

    /// The method resolution order of `class` ([`Self::mro`]): `class` first, then its bases,
    /// each external one standing for itself.
    pub fn mro_of(&self, class: &str) -> Vec<String> {
        self.mro(class).to_vec()
    }

    /// The bases of the other `class` statements of the project class `class`
    /// ([`ClassDecl::other_bases`]).
    pub fn other_bases(&self, class: &str) -> &[Vec<String>] {
        self.class(class).map_or(&[], |c| &c.other_bases)
    }

    /// What the merged pydantic configuration of `class` gives `regex_engine`
    /// ([`Self::model_setting_of`]). `model_bases` are the library classes that make a model.
    pub fn model_regex_engine(&self, class: &str, model_bases: &[String]) -> MergedSetting<'_> {
        self.model_setting_of(class, model_bases, |d| &d.regex_engine)
    }

    /// What the merged pydantic configuration of `class` gives the key `pick` reads. Pydantic
    /// builds a model's configuration from the configurations of its direct bases in the order
    /// the class statement names them, a later base overriding an earlier one, then from the
    /// class's own body and keywords, and keeps the result as the class's `model_config`. So the
    /// value is that of the first class setting the key in a depth-first walk over the bases
    /// that tries a class's last base first. A class of the standard library carries no
    /// configuration, and another library class may carry any.
    fn model_setting_of<B: AsRef<str>>(
        &self,
        class: &str,
        model_bases: &[B],
        pick: impl Fn(&ClassDecl) -> &ModelSetting,
    ) -> MergedSetting<'_> {
        let is_model_base = |c: &str| model_bases.iter().any(|b| b.as_ref() == c);
        let budget = Budget::unmetered("heki_effect::resolver::ProjectDecls::model_setting_of");
        let names = std::cell::RefCell::new(vec![self.canonical(class)]);
        let mut ids: FxHashMap<String, usize> = FxHashMap::default();
        ids.insert(names.borrow()[0].clone(), 0);
        let next = |id: usize, out: &mut Vec<usize>| {
            // Only a project class is expanded (`visit`), so it has a declaration.
            let class = names.borrow()[id].clone();
            for base in self.class(&class).iter().flat_map(|d| d.bases.iter().rev()) {
                let base = self.chase(base, Chase::Reexports);
                let id = *ids.entry(base).or_insert_with_key(|base| {
                    names.borrow_mut().push(base.clone());
                    names.borrow().len() - 1
                });
                out.push(id);
            }
        };
        let visit = |id: usize| {
            let c = &names.borrow()[id];
            if is_model_base(c) {
                return Visit::Prune;
            }
            // Pydantic reads a plain base's configuration as the attribute `model_config`: the
            // first class along the base's own MRO that binds it, bases not merged.
            if id != 0 && !self.mro(c).iter().any(|m| is_model_base(m)) {
                return self.plain_base_setting(c, &pick);
            }
            self.read(|k| k.note(KeyKind::ClassFact, c));
            // Every other base outside the project is plain (above), so a class without a
            // declaration here is the one being built or a model of the project.
            match self.class(c).map_or(&ModelSetting::Open, &pick) {
                ModelSetting::Unset => Visit::Expand,
                ModelSetting::Literal(v) => Visit::Stop(MergedSetting::Set(Some(v))),
                ModelSetting::Open => Visit::Stop(MergedSetting::Open),
            }
        };
        // Unmetered: the walk ends, visiting each base once.
        let merged = (reach(&budget, [0], next, visit).open_means(Some(MergedSetting::Open)))
            .unwrap_or(MergedSetting::Set(None));
        // Without a model base the class is a model only through a library class, whose own
        // configuration heki does not read.
        match merged {
            MergedSetting::Open => MergedSetting::Open,
            _ if !self.mro(class).iter().any(|c| is_model_base(c)) => MergedSetting::NotAModel,
            merged => merged,
        }
    }

    /// What a base that is no pydantic model gives a model's configuration: the key from the
    /// first class along the base's MRO whose body binds `model_config`, whatever the bases of
    /// that class bind. A library class ahead of it may bind it to anything.
    fn plain_base_setting<'a>(
        &'a self,
        base: &str,
        pick: &impl Fn(&ClassDecl) -> &ModelSetting,
    ) -> Visit<MergedSetting<'a>> {
        for m in self.mro(base).iter() {
            self.read(|k| k.note(KeyKind::ClassFact, m));
            let Some(decl) = self.class(m) else {
                if m.starts_with("builtins.") || heki_env::is_stdlib_module(m) {
                    continue;
                }
                return Visit::Stop(MergedSetting::Open);
            };
            // Only a binding of the class's own namespace (`ClassDecl::body_attrs`): neither an
            // annotation without a value nor a store on `self` gives the class the attribute.
            if !decl.body_binds("model_config") {
                continue;
            }
            return match pick(decl) {
                ModelSetting::Unset => Visit::Prune,
                ModelSetting::Literal(v) => Visit::Stop(MergedSetting::Set(Some(v))),
                ModelSetting::Open => Visit::Stop(MergedSetting::Open),
            };
        }
        Visit::Prune
    }

    pub fn is_project_class(&self, fqn: &str) -> bool {
        self.class(fqn).is_some()
    }

    /// Whether an `isinstance` test of `classes` is decided by the MRO of the object's class
    /// alone ([`crate::InstanceTest::nominal`]): each is a project class whose MRO holds only
    /// project classes naming no metaclass, builtin classes (`Exception`, `dict`), whose
    /// metaclass is `type`, and `Generic`, whose metaclass is `type` too (it only takes type
    /// arguments, `class Failure(Exception, Generic[T])`).
    pub(crate) fn nominal_classes(&self, classes: &[String]) -> bool {
        classes.iter().all(|class| {
            self.is_project_class(class)
                && self.mro(class).iter().all(|c| {
                    c.starts_with("builtins.")
                        || GENERIC_BASES.contains(&c.as_str())
                        || self.class(c).is_some_and(|d| d.metaclass.is_none())
                })
        })
    }

    /// Whether the module of the project class `class` may add attributes heki cannot name to
    /// its instances (`setattr(self, name, v)`, `self.__dict__.update(other)`), past the copies
    /// of the namespaces of instances of the class family ([`ClassDecl::adds_unnamed_attrs`]).
    pub fn adds_unnamed_attrs(&self, class: &str) -> bool {
        self.class(class).is_some_and(|c| c.adds_unnamed_attrs)
    }

    /// The names the project class `class` declares itself: its members (class-body names and
    /// the attributes its methods set or annotate on `self`), the attributes its module stores
    /// on instances through other receivers, and those stored on the class object outside the
    /// class body. Empty for a name that is no project class.
    pub fn declared_names(&self, class: &str) -> Vec<&str> {
        let names = self.class(class).into_iter().flat_map(|c| {
            (c.members.iter().map(String::as_str))
                .chain(c.attr_types.keys().map(String::as_str))
                .chain(c.attr_stores.iter().map(|(name, _)| &**name))
                .chain(c.rebound_attrs.iter().map(String::as_str))
        });
        names.collect()
    }

    /// Whether the canonical project class `class` is a `TypedDict`.
    pub fn is_typed_dict(&self, class: &str) -> bool {
        self.read(|k| k.note(KeyKind::ClassFact, class));
        self.typed_dicts.contains(class)
    }

    /// Whether `x op= y` changes `x`, an instance of `class`, in place and gives it back
    /// ([`crate::types::changes_in_place`]): an instance of a project `TypedDict` is a plain
    /// dict, and its class body binds no method. An instance of another project class runs the
    /// in-place method of the first class outside the project along its MRO (`class
    /// Imports(dict[str, set[str]])` updates itself on `|=`), unless a class it may be (R2)
    /// binds the method in the project, whose own writes are then the method's, or a base
    /// outside the project that may define it comes first.
    pub(crate) fn operator_changes_in_place(&self, class: &str, op: BinOpKind) -> bool {
        let canonical = self.canonical(class);
        if self.is_typed_dict(&canonical) {
            return crate::types::changes_in_place(TYPED_DICT_INSTANCE, op);
        }
        if !self.is_project_class(&canonical) {
            return crate::types::changes_in_place(class, op);
        }
        // A base subscripting a `typing` alias (`Dict[str, int]`) is the builtin at run time.
        let in_place = |c: &str| match c.strip_prefix("typing.").and_then(typing_alias) {
            Some(builtin) => crate::types::changes_in_place(&format!("builtins.{builtin}"), op),
            None => crate::types::changes_in_place(c, op),
        };
        let inherited = match self.special_method_owner(&canonical, op.in_place_method()) {
            MethodOwner::Project => return false,
            MethodOwner::Library(owner) => in_place(&owner),
            MethodOwner::Object | MethodOwner::Builtin => true,
        };
        let mro = self.declared_mro(&canonical);
        let mut outside = (mro.iter())
            .filter(|c| !self.is_project_class(c) && !PLAIN_BASES.contains(&c.as_str()));
        inherited && outside.next().is_some_and(|c| in_place(c))
    }

    /// What a value of the project `TypedDict` `class` holds at the constant key `key` gives, when
    /// a class body along its MRO declares it: the key's annotation. A subclass cannot declare
    /// the key again with another type (PEP 589), so a value with more keys, open classes
    /// included, holds the same.
    pub(crate) fn typed_dict_item(
        &self,
        class: &str,
        key: impl FnOnce() -> Option<String>,
    ) -> Option<Ty> {
        let class = self.canonical(class);
        if !self.is_typed_dict(&class) {
            return None;
        }
        let key = key()?;
        let declares = |c: &String| {
            self.is_typed_dict(c) && self.class(c).is_some_and(|d| d.members.contains(&key))
        };
        if !self.mro(&class).iter().any(declares) {
            return None;
        }
        self.member_type(&class, &key, false)
            .and_then(|t| self.declared_ty(&t))
    }

    /// The keys a value of the project `TypedDict` `class` holds, sorted: the names the class
    /// bodies along its MRO declare ([`ClassDecl::members`]; a `TypedDict` body declares its keys
    /// and nothing else). `None` when such a value may hold keys none of them names or heki
    /// cannot list them: the class is open (a value of a `TypedDict` with more keys, such as a
    /// subclass, is a value of it), which only PEP 728's `closed=True` (or `extra_items=Never`)
    /// on the class or the first base that sets `closed=` prevents; a class along the MRO passes
    /// `extra_items=` of another type or another keyword, names a metaclass, binds a name of its
    /// body to code (a method, a call: [`ClassDecl::code_attrs`]), or is no project `TypedDict`
    /// (besides `TypedDict` and `Generic` themselves).
    pub(crate) fn typed_dict_keys(&self, class: &str) -> Option<Vec<String>> {
        if !self.is_typed_dict(class) {
            return None;
        }
        let mro = self.mro(class);
        // The first `closed=` class keyword along the MRO decides.
        let closed = mro.iter().find_map(|c| self.class(c)?.closed_keyword);
        if !closed.unwrap_or(false) {
            return None;
        }
        let mut keys = BTreeSet::new();
        for c in mro.iter() {
            if TYPED_DICT_KEYLESS_BASES.contains(&c.as_str()) {
                continue;
            }
            let decl = self.class(c).filter(|_| self.is_typed_dict(c))?;
            let binds_code = decl.members.iter().any(|m| decl.code_attrs.contains(m));
            if decl.opens_typed_dict_keys || decl.custom_metaclass || binds_code {
                return None;
            }
            keys.extend(decl.members.iter().cloned());
        }
        Some(keys.into_iter().collect())
    }

    /// The small display the module global `fqn` of a project module holds
    /// (`ModuleDecls::small_globals`), through re-exports ([`Self::canonical_value`]), when no
    /// other module changes it
    /// ([`Self::changed_elsewhere`]).
    pub fn small_global(&self, fqn: &str, asker: Asker) -> Option<&SmallDisplay> {
        let fqn = self.canonical_value(fqn)?;
        let (m, rest) = self.split_module(&fqn)?;
        let display = m.small_globals.get(rest)?;
        (!self.changed_elsewhere(&fqn, display, asker)).then_some(display)
    }

    /// The small display attribute `attr` of an instance of the project class `class` holds:
    /// `class` and its project subclasses store it at least once and only ever small displays
    /// that none of them grows (`ClassDecl::attr_displays`; the kinds and the longest one).
    pub fn small_attr(&self, class: &str, attr: &str) -> Option<SmallDisplay> {
        let class = self.canonical(class);
        let mut family = self.subclasses_of(&class, Asker::Tests);
        family.push(class);
        let mut out: Option<SmallDisplay> = None;
        for c in &family {
            match self.class(c)?.attr_displays.get(attr) {
                Some(Some(d)) => {
                    let merged = out.get_or_insert_with(|| SmallDisplay {
                        kinds: Vec::new(),
                        len: 0,
                    });
                    merged.len = merged.len.max(d.len);
                    for k in &d.kinds {
                        if !merged.kinds.contains(k) {
                            merged.kinds.push(*k);
                        }
                    }
                }
                Some(None) => return None,
                None => {}
            }
        }
        out
    }

    /// The small tuple or string attribute `attr` of the project class `class` holds for good,
    /// read on an instance or on the class object: the body of the first class along the MRO
    /// defining it binds it to the display (`ClassDecl::attr_displays`), every class an
    /// instance may be of finds that binding first and has no base outside the project but a
    /// plain one ([`PLAIN_BASES`]), and no code of the project stores or deletes the name
    /// through a class along their MROs or an instance of one. That is: no store in the
    /// module, through `self`, the class object or another receiver of the class
    /// (`ClassDecl::rebound_attrs`, [`Self::attr_store`]), none in another module through a
    /// receiver of the class or the class object ([`Self::attr_stored_elsewhere`],
    /// [`Self::rebound_elsewhere`]), none through a receiver of no class heki knows
    /// ([`Self::attr_stored_untyped`]), and none under a name heki cannot read
    /// ([`Self::stores_any_attr`]). The module's stores into an attribute the class annotates
    /// with more than a bare container class (a field, `tuple[str, ...]`) are left to the
    /// annotation ([`ClassDecl::attr_stores`]), so such an attribute is no constant. Reading it
    /// runs no hook ([`Self::attr_read`]), `__getattr__` included, since a body may bind the
    /// name on some paths only (`if enabled: TABLES = ...`), also none code binds after the class
    /// body (`Store.__getattribute__ = redirect`, [`Self::bound_after_body`]), and an instance of a
    /// protocol is one of its structural implementations, which define the name themselves. A
    /// list or another container code may change in place is none: it may grow through any
    /// alias (`holder.rows.append(x)`), which the declarations do not follow.
    pub fn class_constant_display(
        &self,
        class: &str,
        attr: &str,
        asker: Asker,
    ) -> Option<SmallDisplay> {
        let class = self.canonical(class);
        if self.attr_stored_untyped(attr)
            || self.protocol(&class).is_some()
            || self.attr_read(&class, attr).runs_hook(true)
            || self.bound_after_body(&self.value_classes(&class), "__getattribute__", asker)
        {
            return None;
        }
        let defines = |c: &str| {
            self.read(|k| k.note(KeyKind::ClassFact, c));
            self.class(c)
                .is_some_and(|d| d.members.contains(attr) || d.rebound_attrs.contains(attr))
                || self.rebound_elsewhere(&format!("{c}.{attr}"), asker)
        };
        let owner = self.mro(&class).iter().find(|m| defines(m))?.clone();
        let display = (self.class(&owner)?.attr_displays.get(attr)?.clone())
            .filter(SmallDisplay::is_immutable)?;
        let mut family = self.subclasses_of(&class, asker);
        family.push(class);
        let mut along = BTreeSet::new();
        // A base outside the project may define the name, or store it on the instance wherever
        // it stands along the MRO (`argparse.Namespace(TABLES=rows)`).
        let outside = |m: &String| !self.is_project_class(m) && !PLAIN_BASES.contains(&m.as_str());
        for member in &family {
            let mro = self.mro(member);
            if mro.iter().any(outside) || mro.iter().find(|m| defines(m)) != Some(&owner) {
                return None;
            }
            along.extend(mro.iter().filter(|m| self.is_project_class(m)).cloned());
        }
        let stored = |c: &String| {
            self.class(c).is_none_or(|d| {
                d.rebound_attrs.contains(attr)
                    || self.attr_store(c, d, attr).is_some()
                    || d.attr_types
                        .get(attr)
                        .is_some_and(|t| !t.is_bare_container())
                    || self.stores_any_attr(c, d)
                    || self.attr_stored_elsewhere(c, attr)
                    || self.rebound_elsewhere(&format!("{c}.{attr}"), asker)
            })
        };
        (!along.iter().any(stored)).then_some(display)
    }

    /// The most items attribute `attr` of an instance of the project class `class` may hold
    /// once constructing it ran a check, when a class an instance may be of has one that
    /// construction is not proven to skip, capping it at [`heki_ir::SMALL_MAX`] or fewer (the
    /// tightest counts) or at a value heki does not read, which may be that small too
    /// ([`heki_ir::SMALL_MAX`] then): a pydantic `Field(max_length=N)` the first class along its
    /// MRO declaring the field binds (`ClassDecl::field_len_caps`), or a test the first
    /// `__post_init__` along its MRO passes at every return (`ClassDecl::init_len_caps`). Only
    /// construction checks it: a list may grow through any alias afterwards, and assigning the
    /// attribute again is not validated.
    pub fn validated_len(&self, class: &str, attr: &str, asker: Asker) -> Option<u32> {
        let cap = self.checked_len(class, attr, asker).may_be_small?;
        (cap.small()).or((cap == CheckedLen::Unread).then_some(heki_ir::SMALL_MAX))
    }

    /// [`ConstructionCaps`] of attribute `attr` over the classes an instance of `class` may be
    /// of.
    fn checked_len(&self, class: &str, attr: &str, asker: Asker) -> ConstructionCaps {
        let class = self.canonical(class);
        let mut family = self.subclasses_of(&class, asker);
        family.push(class);
        // `None` once a class has no held cap.
        let mut held = Some(None);
        let mut may_be_small = None;
        for member in &family {
            let caps = self.construction_caps(member, attr);
            held = (held.zip(caps.held)).map(|(h, c): (Option<CheckedLen>, _)| {
                h.into_iter().chain([c]).reduce(CheckedLen::either)
            });
            may_be_small = (may_be_small.into_iter())
                .chain(caps.may_be_small)
                .reduce(CheckedLen::both);
        }
        ConstructionCaps {
            held: held.flatten(),
            may_be_small,
        }
    }

    /// [`ConstructionCaps`] of attribute `attr` of an instance of exactly the class `class`.
    /// Construction is proven to skip a check only when every class along the MRO is a project
    /// class or one of the standard library ([`runs_no_subclass_check`]): a field specifier's cap
    /// when no class along it is a pydantic model or dataclass or has a decorator heki does not
    /// know, and a `__post_init__` test when the `__init__` construction runs is `object`'s or
    /// one of a class's own that names neither `__init__` nor `__post_init__` ([`InitStep`]).
    /// It is proven to run a field specifier's cap on a pydantic model, or on a pydantic
    /// dataclass that declares the field when its generated `__init__` is the one construction
    /// runs, for a field with no default pydantic leaves unvalidated
    /// (`Field(default_factory=load, max_length=3)`); and a `__post_init__` test when the
    /// `__init__` construction runs is one a dataclass generates and no `__init__` of a class's
    /// own comes before it.
    fn construction_caps(&self, class: &str, attr: &str) -> ConstructionCaps {
        let mro = self.mro(class);
        let decls: Vec<Option<&ClassDecl>> = (mro.iter())
            .map(|c| {
                self.read(|k| k.note(KeyKind::ClassFact, c));
                self.class(c)
            })
            .collect();
        let first = |has: &dyn Fn(&ClassDecl) -> bool| decls.iter().flatten().find(|d| has(d));
        let field = first(&|d| d.attr_types.contains_key(attr) || d.members.contains(attr));
        let post_init = first(&|d| d.members.contains("__post_init__"));
        let steps: Vec<Option<InitStep>> = (decls.iter().zip(mro.iter()))
            .map(|(d, c)| match d {
                Some(d) => d.init_step.as_deref().copied(),
                None => (!runs_no_subclass_check(c)).then_some(InitStep::Open),
            })
            .collect();
        // The `__init__` construction runs: the first step along the MRO that does not pass on.
        let init = (steps.iter().enumerate())
            .find(|(_, s)| !matches!(s, None | Some(InitStep::NamesInit)))
            .map(|(at, s)| (at, *s));
        // The dataclass whose generated `__init__` construction runs, unless an `__init__` of a
        // class's own may run it or not.
        let generated = match init {
            Some((at, s @ Some(InitStep::StdDataclass | InitStep::PydanticDataclass)))
                if !steps[..at].contains(&Some(InitStep::NamesInit)) =>
            {
                s
            }
            _ => None,
        };
        let open = steps.contains(&Some(InitStep::Open));
        let post_run = if generated.is_some() {
            CheckRun::Runs
        } else if !open && matches!(init, None | Some((_, Some(InitStep::Own)))) {
            CheckRun::Skipped
        } else {
            CheckRun::May
        };
        let pydantic = Some(InitStep::PydanticDataclass);
        let field_run = if mro.iter().any(|c| PYDANTIC_MODELS.contains(&c.as_str()))
            || generated == pydantic
                && field.is_some_and(|d| d.init_step.as_deref().copied() == pydantic)
        {
            CheckRun::Runs
        } else if open || steps.contains(&pydantic) {
            CheckRun::May
        } else {
            CheckRun::Skipped
        };
        let field_cap = |held: bool| {
            field.and_then(|d| {
                let caps = (d.field_len_caps.iter())
                    .filter(|(_, _, defaulted)| !(held && *defaulted))
                    .map(|(a, cap, _)| (&**a, *cap));
                len_cap(caps.chain(self.imported_metadata_cap(d, attr)), attr)
            })
        };
        let post_cap = post_init
            .and_then(|d| len_cap(d.init_len_caps.iter().map(|(a, cap)| (&**a, *cap)), attr));
        let counted = |counts: fn(CheckRun) -> bool, field_cap: Option<CheckedLen>| {
            [
                field_cap.filter(|_| counts(field_run)),
                post_cap.filter(|_| counts(post_run)),
            ]
            .into_iter()
            .flatten()
            .reduce(CheckedLen::both)
        };
        ConstructionCaps {
            held: counted(|r| r == CheckRun::Runs, field_cap(true)),
            may_be_small: counted(|r| r != CheckRun::Skipped, field_cap(false)),
        }
    }

    /// The cap a validator in the `Annotated[...]` metadata of a type an import names may give
    /// the field `attr` of the class `decl` annotated with that name, at a length heki does not
    /// read ([`Self::metadata_type_name`]); a name the module itself binds is in
    /// `ClassDecl::field_len_caps` ([`len_caps`]).
    fn imported_metadata_cap<'d>(
        &self,
        decl: &'d ClassDecl,
        attr: &'d str,
    ) -> Option<(&'d str, CheckedLen)> {
        match decl.attr_types.get(attr)? {
            Ty::Inst(o) if self.metadata_type_name(&o.class) => Some((attr, CheckedLen::Unread)),
            _ => None,
        }
    }

    /// [`Self::validated_len`] of a cap heki reads where the attribute keeps for good the value
    /// construction checked, in every class an instance of `class` may be of: the first class along its MRO
    /// annotating the field gives an immutable sequence (`tuple[str, ...]`, `frozenset`, `str`,
    /// `bytes`), so no alias grows it, and no store rebinds it after construction. That is: a
    /// class along its MRO is frozen (`@dataclass(frozen=True)`, a `NamedTuple`) or its pydantic
    /// configuration is (`model_config = ConfigDict(frozen=True)`, `class Config: frozen =
    /// True`), and no code stores the field past its `__setattr__` (`object.__setattr__`); or no
    /// code of the project stores the field at all, the class's own methods included
    /// ([`Self::stored_outside_constructor`], [`Self::attr_store`]).
    pub fn held_len(&self, class: &str, attr: &str, asker: Asker) -> Option<u32> {
        let cap = self.checked_len(class, attr, asker).held?.small()?;
        let class = self.canonical(class);
        let mut family = self.subclasses_of(&class, asker);
        family.push(class);
        let immutable = |member: &String| {
            let ty = self.mro(member).iter().find_map(|c| {
                self.read(|k| k.note(KeyKind::ClassFact, c));
                self.class(c)?.attr_types.get(attr)
            });
            matches!(ty, Some(Ty::Inst(o)) if IMMUTABLE_SEQUENCES.contains(&o.class.as_str()))
        };
        let unstored = |member: &String| {
            let mro = self.mro(member);
            let frozen = mro.iter().any(|c| {
                self.read(|k| k.note(KeyKind::ClassFact, c));
                self.frozen.contains(c)
            }) || self.model_setting_of(member, PYDANTIC_MODELS, |d| &d.model_frozen)
                == MergedSetting::Set(Some("True"));
            if frozen {
                // Only a store past the class's `__setattr__` rebinds the field.
                return !self.attr_stored_past_guard(attr)
                    && !mro
                        .iter()
                        .any(|c| self.attr_stored_elsewhere_past_guard(c, attr));
            }
            !self.stored_outside_constructor(member, attr)
                && mro.iter().all(|c| {
                    self.class(c).is_none_or(|d| {
                        !d.rebound_attrs.contains(attr)
                            && self.attr_store(c, d, attr).is_none()
                            && !self.stores_any_attr(c, d)
                    })
                })
        };
        (family.iter())
            .all(|m| immutable(m) && unstored(m))
            .then_some(cap)
    }

    /// The module-relative qualname of the project class `fqn` (`Outer.Inner`).
    pub fn class_qualname<'f>(&self, fqn: &'f str) -> Option<&'f str> {
        let (m, rest) = self.split_module(fqn)?;
        m.classes.contains_key(rest).then_some(rest)
    }

    /// Why attribute `attr` of an instance of `class` is read-only (`MUT108`, `MUT120`): the
    /// first class along the MRO that has it as a field of a frozen class, or declares it
    /// `Final` / `ReadOnly` with no class before it along the MRO declaring it again without
    /// them (PEP 705: a subclass may redeclare a `ReadOnly` key as a mutable one, and a value of
    /// the subclass then lets code change it); or, when `class` is a read-only view, the class
    /// along its MRO that defines the property. A field of a frozen class stays one in every
    /// subclass: the frozen class's `__setattr__` keeps rejecting it.
    pub fn readonly_attr(&self, class: &str, attr: &str) -> Option<ReadOnlyAttr> {
        let mro = self.mro(class);
        let mut redeclared = false;
        let declared = mro.iter().find_map(|c| {
            let decl = self.class(c)?;
            self.read(|k| k.note(KeyKind::ClassFact, c));
            let kind = if self.frozen.contains(c) && decl.container_fields.contains(attr) {
                ReadOnlyKind::Frozen
            } else if !redeclared && decl.readonly_attrs.contains(attr) {
                ReadOnlyKind::Declared
            } else {
                redeclared |= decl.members.contains(attr);
                return None;
            };
            let class = c.clone();
            Some(ReadOnlyAttr {
                class,
                kind,
                holds_container: true,
                typed_read_only: false,
            })
        });
        declared.or_else(|| {
            if !self.is_readonly_view(&mro) {
                return None;
            }
            let (c, decl) = mro
                .iter()
                .find_map(|c| Some((c, self.class(c).filter(|d| d.members.contains(attr))?)))?;
            let access = decl.container_properties.get(attr);
            Some(ReadOnlyAttr {
                class: c.clone(),
                kind: ReadOnlyKind::View,
                holds_container: access.is_some(),
                typed_read_only: access == Some(&ParamAccess::ReadOnly),
            })
        })
    }

    /// Whether the class whose MRO is `mro` is a read-only view: a project class, a protocol or
    /// not, that defines, with every project class along its MRO, nothing but properties without
    /// a setter or deleter (`@property` getters), at least one; no plain attribute, method, or
    /// `__setattr__`, no metaclass heki does not know, and no other base than those defining no
    /// attribute ([`NO_ATTRIBUTE_BASES`]). Code holding a value through such a class can only
    /// read it.
    fn is_readonly_view(&self, mro: &[String]) -> bool {
        let mut getters = false;
        let views = mro.iter().all(|c| {
            self.read(|k| k.note(KeyKind::ClassFact, c));
            let Some(decl) = self.class(c) else {
                return NO_ATTRIBUTE_BASES.contains(&c.as_str());
            };
            getters |= decl.only_getters;
            !decl.custom_metaclass && (decl.only_getters || decl.members.is_empty())
        });
        views && getters
    }

    /// Whether a project class along the MRO of `class` names a metaclass other than `type` and
    /// `abc.ABCMeta` (`metaclass=Meta`, also one heki cannot resolve) or has a base heki names
    /// no class for (`ClassDecl::custom_metaclass`). Python creates every
    /// subclass with it too, and it may replace any attribute of the class with a descriptor
    /// (`setattr(cls, f"_attr_{name}", property(...))` in its `__init__`), so writing an
    /// attribute of an instance may run code heki does not see.
    pub fn has_custom_metaclass(&self, class: &str) -> bool {
        self.mro(class).iter().any(|c| {
            self.read(|k| k.note(KeyKind::ClassFact, c));
            self.class(c).is_some_and(|decl| decl.custom_metaclass)
        })
    }

    /// Whether a true `isinstance` test of the project class `class` may pass for a value of a
    /// class that does not derive from it. `abc.ABCMeta` passes the classes registered with the
    /// class, which code heki does not see may register (a library, a plugin, a test), and those
    /// a `__subclasshook__` accepts. So the test is open when the metaclass of the class is
    /// `abc.ABCMeta` or derives from it, or may decide the test in code heki does not read. A
    /// class along its MRO is outside the project and no builtin, `object`, `Generic` or
    /// `NamedTuple` ([`PLAIN_BASES`]), and it, or a class the stubs `kb` bundles list along its
    /// MRO, is of a module [`ABC_MODULES`] names or names `abc.ABCMeta` or a metaclass deriving
    /// from it in its stub definition (a protocol too), or the stubs do not hold it. Or one names a
    /// metaclass heki cannot read ([`ClassDecl::custom_metaclass`]: one it cannot resolve, a
    /// base it names no class for, unpacked keywords), or one along whose MRO a class is a class
    /// outside the project but `type` and `object` (`abc.ABCMeta` too), or a project class naming
    /// a metaclass of its own or binding `__instancecheck__` (also after its body). A metaclass
    /// that only makes instances (`__call__` of a singleton) or checks subclasses leaves the
    /// test to `type`.
    pub fn instance_test_open(&self, class: &str, kb: &EffectiveEcosystemKb) -> bool {
        let class = self.canonical(class);
        self.read(|k| k.note(KeyKind::ClassFact, &class));
        let decides = |m: &String| {
            self.read(|k| k.note(KeyKind::ClassFact, m));
            let plain = matches!(
                m.as_str(),
                "type" | "builtins.type" | "object" | "builtins.object"
            );
            self.class(m).map_or(!plain, |d| {
                d.custom_metaclass
                    || d.members.contains("__instancecheck__")
                    || d.rebound_attrs.contains("__instancecheck__")
            })
        };
        let stubs = kb.stubs();
        let ordinary =
            |b: &str| b.starts_with("builtins.") || (b != "abc.ABC" && PLAIN_BASES.contains(&b));
        let abc_meta = |m: &str| {
            m == "abc.ABCMeta"
                || (stubs.class_mro(m)).is_some_and(|mro| mro.contains(&"abc.ABCMeta"))
        };
        let abc_made = |b: &str| {
            let module = b.rsplit_once('.').map_or("", |(m, _)| m);
            (!ordinary(b) && ABC_MODULES.contains(&module))
                || stubs.metaclass(b).is_some_and(abc_meta)
        };
        // The stubs list a class's bases up to `object`, with no protocol base, and a builtin's
        // bases as the classes it is registered with. A class's metaclass row names the metaclass
        // its definition names, or the one of a protocol.
        let outside = |c: &str| {
            let along = stubs.class_mro(c).unwrap_or_default();
            let along = along
                .into_iter()
                .take_while(|b| !b.starts_with("builtins."));
            !ordinary(c)
                && (!stubs.holds_class(c)
                    || [c, stubs.canonical(c)]
                        .into_iter()
                        .chain(along)
                        .any(abc_made))
        };
        self.is_project_class(&class)
            && self.mro(&class).iter().any(|c| {
                self.read(|k| k.note(KeyKind::ClassFact, c));
                let Some(decl) = self.class(c) else {
                    return outside(c);
                };
                match decl.metaclass.as_deref() {
                    None => decl.custom_metaclass,
                    Some(meta) => {
                        decl.unpacks_keywords
                            || decl.bases.iter().any(|b| is_unknown_base(b))
                            || self.mro(&self.canonical(meta)).iter().any(decides)
                    }
                }
            })
    }

    /// Whether the metaclass the class statement of `decl` names may run code heki does not
    /// read when the class is called or its fields are read ([`ClassDecl::custom_metaclass`]),
    /// where a metaclass carrying a `dataclass_transform` builds the class as R8 says: unless the
    /// statement's only such cause is `metaclass=M` (no unpacked keywords, no unknown base), and M
    /// carries a transform or derives from a class carrying one, every class along M's MRO is a
    /// project class or `type`, `abc.ABCMeta`, `object`, and none defines or rebinds `__call__`
    /// (which runs instead of the generated constructor) or has a metaclass of its own (which may
    /// add one), and no code binds `__call__` on a class object after its body
    /// ([`Self::bound_after_body`]).
    pub(crate) fn metaclass_runs_code(&self, decl: &ClassDecl) -> bool {
        if !decl.custom_metaclass {
            return false;
        }
        let Some(meta) = decl.metaclass.as_deref() else {
            return true;
        };
        if decl.unpacks_keywords || decl.bases.iter().any(|b| is_unknown_base(b)) {
            return true;
        }
        let mut carries_transform = false;
        let mro = self.mro(&self.canonical(meta));
        for c in mro.iter() {
            self.read(|k| k.note(KeyKind::ClassFact, c));
            let Some(d) = self.class(c) else {
                let plain = [
                    "type",
                    "builtins.type",
                    "abc.ABCMeta",
                    "object",
                    "builtins.object",
                ];
                if plain.contains(&c.as_str()) {
                    continue;
                }
                return true;
            };
            if d.custom_metaclass || d.members.contains("__call__") {
                return true;
            }
            carries_transform |= d.transform.is_some();
        }
        // A store on a class object after its body (`cls.__call__ = hook` in a helper handed
        // the metaclass) replaces the construction like a `__call__` the body defines. Built
        // once for every reader of the declarations: asks as production code.
        !carries_transform || self.bound_after_body(&mro, "__call__", Asker::Production)
    }

    /// Whether storing or deleting `attr` on an instance of the project class `class` may run
    /// code instead of changing the instance's own attribute: a class along its MRO defines
    /// `__setattr__` or `__delattr__`, binds `attr` to a property (`ClassDecl::properties`), or
    /// has a metaclass other than `type` ([`Self::has_custom_metaclass`]), which may install a
    /// descriptor; or `__setattr__` or `__delattr__` may be bound on a class along it after its
    /// body ([`Self::bound_after_body`]).
    pub fn attr_write_runs_code(&self, class: &str, attr: &str) -> bool {
        self.attr_write_hook(class, attr, EVERY_STORE).is_some()
    }

    /// What may run code when the code `asker` names stores or deletes `attr` on an instance of
    /// the project class `class` ([`Self::attr_write_runs_code`]): [`WriteHook::OnClass`] when
    /// the class's metaclass, a class along its MRO, or a store on one after its body that
    /// `asker` sees ([`Self::bound_on_class`]) binds it,
    /// [`WriteHook::Open`] when only a store through a receiver that may be a class object binds
    /// one on some class ([`Self::bound_on_classes`]): a parameter, which the callers may hand
    /// any class, or the class object of another class, which [`Self::bound_on_classes`] keeps
    /// as a store on any class.
    pub fn attr_write_hook(&self, class: &str, attr: &str, asker: Asker) -> Option<WriteHook> {
        let names = ATTR_HOOKS;
        let mro = self.mro(class);
        let on_class = self.has_custom_metaclass(class)
            || mro.iter().any(|c| {
                self.read(|k| k.note(KeyKind::ClassFact, c));
                self.class(c).is_some_and(|decl| {
                    decl.properties.contains(attr)
                        || names
                            .iter()
                            .any(|n| decl.members.contains(*n) || self.bound_on_class(c, n, asker))
                })
            });
        if on_class {
            return Some(WriteHook::OnClass);
        }
        let open = mro.iter().any(|c| self.class(c).is_some())
            && names.iter().any(|n| self.bound_on_classes(n, asker));
        open.then_some(WriteHook::Open)
    }

    /// Whether `class` is a project class and every class a value of it may be under R2
    /// ([`Self::value_classes`], each once) is a project class that binds none of `names`, in
    /// its body or after it ([`Self::bound_after_body`]), and has no metaclass heki does not
    /// know, and every base of one outside the project is a plain base or one `known_base`
    /// accepts: the classes whose code runs on such a value are the project's, which heki
    /// reads, as their bodies and the code heki reads leave them, and those `known_base` stands
    /// for.
    pub fn binds_none_of(
        &self,
        class: &str,
        names: &[&str],
        known_base: impl Fn(&str) -> bool,
    ) -> bool {
        let class = self.canonical(class);
        self.binds_none_among(&class, &self.value_classes(&class), names, known_base)
    }

    /// [`Self::binds_none_of`] of the canonical `class`, with `classes` the classes an instance of
    /// it may be.
    fn binds_none_among(
        &self,
        class: &str,
        classes: &[String],
        names: &[&str],
        known_base: impl Fn(&str) -> bool,
    ) -> bool {
        let known = |c: &str| PLAIN_BASES.contains(&c) || known_base(c);
        // A class outside the project runs code heki does not read.
        self.is_project_class(class)
            && classes.iter().all(|c| {
                self.read(|k| k.note(KeyKind::ClassFact, c));
                self.class(c).is_some_and(|d| {
                    let one = std::slice::from_ref(c);
                    !d.custom_metaclass
                        && names.iter().all(|n| !d.members.contains(*n))
                        && !names
                            .iter()
                            .any(|n| self.bound_after_body(one, n, EVERY_STORE))
                        && d.bases.iter().all(|b| {
                            let base = self.canonical(b);
                            self.is_project_class(&base) || known(&base)
                        })
                })
            })
    }

    /// Whether storing or deleting `attr` on a value of the class `class` changes that
    /// instance's own attribute, or raises, on every class the value may be under R2: no class
    /// along their MROs defines `__setattr__` or `__delattr__`, binds `attr` to a property or to
    /// anything that may be a descriptor (`ClassDecl::code_attrs`), or has a metaclass heki does
    /// not know, and every class outside the project is a plain base or one whose `__setattr__`
    /// the ecosystem catalog says stores on the instance (`catalog_stores`: R3,
    /// `pydantic.BaseModel`); and nothing may bind a hook on one after its body
    /// ([`Self::bound_after_body`]). A strict form of [`Self::attr_write_runs_code`]'s question,
    /// for an exact claim.
    pub fn attr_store_on_instance(
        &self,
        class: &str,
        attr: &str,
        catalog_stores: impl Fn(&str) -> bool,
    ) -> bool {
        self.binds_none_of(class, &["__setattr__", "__delattr__"], &catalog_stores)
            && !self.value_classes(class).iter().any(|c| {
                self.read(|k| k.note(KeyKind::ClassFact, c));
                self.class(c)
                    .is_some_and(|d| d.properties.contains(attr) || d.code_attrs.contains(attr))
            })
    }

    /// Whether storing or deleting each of `attrs` on a value of the project class `class` runs
    /// no code on every class it may be under R2: as [`Self::attr_store_on_instance`], except
    /// that a class body may bind the name to a function it defines that no decorator replaces
    /// (a method, which an instance's own attribute shadows) or that is a getter without a
    /// setter or deleter (`FunctionDecl::is_property`: a `property` raises, a cached property's
    /// value is the instance's own attribute).
    pub(crate) fn attr_write_runs_no_code(
        &self,
        class: &str,
        attrs: &[&str],
        catalog_stores: impl Fn(&str) -> bool,
    ) -> bool {
        let class = self.canonical(class);
        let classes = self.value_classes(&class);
        self.writes_run_no_code_among(&class, &classes, attrs, catalog_stores)
    }

    /// [`Self::attr_write_runs_no_code`] of the canonical `class`, with `classes` the classes an
    /// instance of it may be.
    fn writes_run_no_code_among(
        &self,
        class: &str,
        classes: &[String],
        attrs: &[&str],
        catalog_stores: impl Fn(&str) -> bool,
    ) -> bool {
        let plain_function = |c: &str, attr: &str| {
            self.own_method(c, attr)
                .and_then(|k| self.function_decl(&k))
                .is_some_and(|f| f.called_as_defined || f.is_property)
        };
        let hooks = &["__setattr__", "__delattr__"];
        self.binds_none_among(class, classes, hooks, &catalog_stores)
            && classes.iter().all(|c| {
                self.read(|k| k.note(KeyKind::ClassFact, c));
                self.class(c).is_some_and(|d| {
                    attrs.iter().all(|attr| {
                        !d.properties.contains(*attr)
                            && (!d.code_attrs.contains(*attr) || plain_function(c, attr))
                    })
                })
            })
    }

    /// Whether storing each of `attrs` on a value of the project class `class` binds the
    /// instance's own attribute to the value itself and runs no code of the project, on every
    /// class it may be under R2: as [`Self::attr_write_runs_no_code`], and when one of those
    /// classes derives from a base the catalog says stores on the instance (`catalog_stores`),
    /// none of them configures it: binds a model configuration ([`ClassDecl::configures_model`])
    /// or passes class keywords (`ClassDecl::passes_keywords`). With `validate_assignment`,
    /// `pydantic.BaseModel` stores a validated conversion and runs the project's validators,
    /// which may keep the value.
    pub(crate) fn attr_write_stores_value(
        &self,
        class: &str,
        attrs: &[&str],
        catalog_stores: impl Fn(&str) -> bool,
    ) -> bool {
        let class = self.canonical(class);
        let classes = self.value_classes(&class);
        self.writes_store_values_among(&class, &classes, attrs, catalog_stores)
    }

    /// [`Self::attr_write_stores_value`] of the canonical `class`, with `classes` the classes an
    /// instance of it may be.
    fn writes_store_values_among(
        &self,
        class: &str,
        classes: &[String],
        attrs: &[&str],
        catalog_stores: impl Fn(&str) -> bool,
    ) -> bool {
        if !self.writes_run_no_code_among(class, classes, attrs, &catalog_stores) {
            return false;
        }
        let decls = || classes.iter().filter_map(|c| self.class(c));
        let catalog_base = |d: &ClassDecl| {
            d.bases.iter().any(|b| {
                let base = self.canonical(b);
                !self.is_project_class(&base) && catalog_stores(&base)
            })
        };
        !decls().any(catalog_base) || decls().all(|d| !d.passes_keywords && !d.configures_model())
    }

    /// Whether reading `attr` on a value of the class `class` finds the value an instance
    /// stores there, as [`Self::plain_attr`] decides for project classes, with the classes
    /// outside the project along the MROs of every class the value may be (R2) plain bases or
    /// ones whose `__setattr__` the catalog says stores on the instance, which install no
    /// descriptor and define no `__getattribute__` (`catalog_stores`: `pydantic.BaseModel`).
    pub fn attr_read_finds_stored(
        &self,
        class: &str,
        attr: &str,
        catalog_stores: impl Fn(&str) -> bool,
    ) -> bool {
        let read = self.attr_read(class, attr);
        read.declared
            && !read.runs_hook(true)
            && read.code_binders.is_empty()
            && self.binds_none_of(class, &["__getattribute__", "__getattr__"], catalog_stores)
    }

    /// Whether a call of the class `class` may give an existing instance, or run a metaclass
    /// `__call__` that returns anything (an instance of a subclass): what the call makes is not
    /// decided by the class body. For a call in the code `asker` names.
    pub(crate) fn construction_is_open(&self, class: &str, asker: Asker) -> bool {
        self.may_reuse_instances(class, asker) || self.has_custom_metaclass(class)
    }

    /// What a call constructing an instance of the project class `class` keeps of it
    /// ([`Constructor`]), from the `__init__` the call runs, that of the first class along the
    /// MRO defining one, and every one it reaches through `super().__init__(...)`:
    /// - [`Constructor::Unknown`] when the class may give an existing instance
    ///   ([`Self::may_reuse_instances`]) or has a metaclass other than `type` or `abc.ABCMeta`, or
    ///   a base heki names no class for ([`Self::has_custom_metaclass`], whose `__call__` may run
    ///   anything); when the classes along the MRO up to one whose `__init__` the call runs may
    ///   bind another `__init__` than their bodies do ([`Self::lookup_rebound`]); when such an
    ///   `__init__` is a project function a decorator replaces; or when a star import of the
    ///   module of a [`PlainInit`] may bind a builtin it reads (`super`, `list`).
    /// - [`Constructor::HandsToInit`] when one of them is a project `__init__` that is no
    ///   [`PlainInit`], or a store of theirs may run code of the project (a property's setter, a
    ///   descriptor, `__setattr__`, [`Self::attr_write_stores_value`]): what keeps the instance
    ///   is what the first one does with its first parameter.
    /// - [`Constructor::KeepsNothing`] otherwise: every one is a [`PlainInit`], `object`'s, or
    ///   that of a class outside the project, which keeps nothing of the instance (a dataclass's
    ///   or a pydantic model's construction runs only such an `__init__`). Its containers are
    ///   those of the first one, when every one is a [`PlainInit`], no later one stores an
    ///   attribute the first makes a container for (it may rebind it), and no class along the MRO
    ///   has a class decorator (which may generate another `__init__`), `__init_subclass__`, or a
    ///   `dataclass_transform`. A base's `__init__` replacing the instance's namespace makes every
    ///   attribute shared. A read of one of the attributes finds its container when reading it
    ///   finds what the instance stores ([`Self::attr_read_finds_stored`]).
    ///
    /// `asker` is the code of the call ([`Asker`]). A call of the class by name (`exact`) makes an
    /// instance of exactly that class: the stores are judged on the classes along its MRO, not on
    /// its subclasses, which a call of a class object that may be one (`cls(...)`) may make.
    pub(crate) fn constructor(
        &self,
        class: &str,
        exact: bool,
        catalog_stores: impl Fn(&str) -> bool,
        asker: Asker,
    ) -> Constructor<'_> {
        if self.construction_is_open(class, asker) {
            return Constructor::Unknown;
        }
        let mro = self.mro(class);
        let decls: Vec<Option<&ClassDecl>> = (mro.iter())
            .map(|c| {
                self.read(|k| k.note(KeyKind::ClassFact, c));
                self.class(c)
            })
            .collect();
        // From the class at `from` on, the first class defining `__init__`: a project class's
        // own, or one outside the project other than a plain base; `None` when only
        // `object.__init__` is left.
        let next_init = |from: usize| {
            (from..decls.len()).find(|&i| match decls[i] {
                Some(d) => d.members.contains("__init__"),
                None => !PLAIN_BASES.contains(&mro[i].as_str()),
            })
        };
        let star_bound = |c: &str, init: &PlainInit| {
            let module = self.split_module(c).map(|(m, _)| m);
            (init.builtins.iter()).any(|name| {
                module.is_some_and(|m| {
                    !m.binds(name)
                        && (m.star_imports.iter().flatten())
                            .any(|source| self.star_import_may_bind(&m.module_name, source, name))
                })
            })
        };
        let mut from = 0;
        let mut first: Option<&PlainInit> = None;
        let mut stores: Vec<&str> = Vec::new();
        // Every `__init__` the call runs is a project one, and none rebinds a container of the
        // first.
        let mut all_plain = true;
        loop {
            let found = next_init(from);
            let reached = found.map_or(mro.len(), |i| i + 1);
            if self.lookup_rebound(&mro[from..reached], "__init__", asker) {
                return Constructor::Unknown;
            }
            let Some(i) = found else { break };
            let Some(d) = decls[i] else {
                all_plain = false;
                break;
            };
            let Some(init) = d.plain_init.as_deref() else {
                let decl =
                    (self.own_method(&mro[i], "__init__")).and_then(|k| self.function_decl(&k));
                // A static or class method `__init__` is not handed the instance, and its
                // call ends the chain.
                if decl
                    .as_ref()
                    .is_some_and(|f| f.called_as_defined && (f.is_staticmethod || f.is_classmethod))
                {
                    all_plain = false;
                    break;
                }
                let as_defined = decl.is_some_and(|f| f.called_as_defined);
                return if as_defined {
                    Constructor::HandsToInit
                } else {
                    Constructor::Unknown
                };
            };
            if star_bound(&mro[i], init) {
                return Constructor::Unknown;
            }
            if let Some(first) = first {
                let rebinds = |(a, _): &(Box<str>, _)| init.stores.binary_search(a).is_ok();
                all_plain &= !first.containers.iter().any(rebinds);
            }
            first = first.or(Some(init));
            stores.extend(init.stores.iter().map(|a| &**a));
            if !init.calls_next {
                break;
            }
            from = i + 1;
        }
        if !stores.is_empty() {
            let class = self.canonical(class);
            let classes: Vec<String> = if exact {
                (mro.iter())
                    .filter(|c| self.is_project_class(c))
                    .cloned()
                    .collect()
            } else {
                self.value_classes(&class)
            };
            if !self.writes_store_values_among(&class, &classes, &stores, &catalog_stores) {
                return Constructor::HandsToInit;
            }
        }
        let changes_construction = |d: &ClassDecl| {
            !d.decorators.is_empty()
                || d.transform.is_some()
                || d.members.contains("__init_subclass__")
        };
        let containers = match first {
            Some(first)
                if all_plain && !decls.iter().flatten().any(|d| changes_construction(d)) =>
            {
                &*first.containers
            }
            _ => &[],
        };
        Constructor::KeepsNothing { containers }
    }

    /// [`Self::value_classes_for`] the code of a test module, which may hold an instance of any
    /// project subclass.
    pub fn value_classes(&self, class: &str) -> Vec<String> {
        self.value_classes_for(class, Asker::Tests)
    }

    /// The project classes whose bodies may supply an attribute of a value of the class `class`
    /// in the code `asker` names under assumption R2 (a value typed `class` is an instance of
    /// it or of a project subclass, one outside the test modules for the code of other
    /// modules, [`Self::direct_subclasses`]): the project classes along its MRO, every such
    /// subclass, and the project classes along the MROs of a subclass's other bases (a mixin it
    /// also derives from), each once. For a builtin container or a container ABC, those of
    /// every class of its family a value may be ([`Self::implementers`]): a `dict` may be an
    /// instance of a project subclass of `OrderedDict`, a `Mapping` one of a project subclass
    /// of `UserDict`.
    pub fn value_classes_for(&self, class: &str, asker: Asker) -> Vec<String> {
        let class = self.canonical(class);
        match ContainerFamily::level_of(&class) {
            Some((kind, level)) => self.implementers(kind, level, asker).classes.clone(),
            None => self.own_value_classes(&class, asker),
        }
    }

    /// [`Self::value_classes_for`] of the canonical `class` by its own hierarchy.
    fn own_value_classes(&self, class: &str, asker: Asker) -> Vec<String> {
        let class = class.to_owned();
        let mut seen = FxHashSet::default();
        let mut out = Vec::new();
        let mut add = |c: String, seen: &mut FxHashSet<String>| {
            if self.is_project_class(&c) && seen.insert(c.clone()) {
                out.push(c);
            }
        };
        for c in self.mro(&class).iter() {
            add(c.clone(), &mut seen);
        }
        let subclasses = self.subclasses_of(&class, asker);
        for sub in &subclasses {
            add(sub.clone(), &mut seen);
        }
        // A base already seen needs no walk: the MRO of each class along an MRO is part of it,
        // and a subclass's own bases are walked as its turn comes. So each class's MRO is
        // linearized once, whatever the depth of the hierarchy below `class`.
        for sub in &subclasses {
            self.read(|k| k.note(KeyKind::ClassFact, sub));
            let bases = self.class(sub).map(|d| d.bases.clone()).unwrap_or_default();
            for base in bases.iter().map(|b| self.canonical(b)) {
                if !seen.contains(&base) && self.is_project_class(&base) {
                    for c in self.mro(&base).iter() {
                        add(c.clone(), &mut seen);
                    }
                }
            }
        }
        out
    }

    /// The project classes a value of the family `kind` at `level` may be an instance of under
    /// R2 ([`FamilyMembers`]): those whose declared bases reach, through project classes, a
    /// class of the family the level admits ([`FamilyLevel::admits`]: the builtin and the
    /// standard-library classes deriving from it, or also the ABC, the narrower ABCs, and the
    /// standard-library classes CPython registers with it), or registered with one of those
    /// classes or with a project class among them (`Mapping.register(C)`, `@Mapping.register`),
    /// with the project classes along their MROs; `open` when a `register` names a class heki
    /// cannot, or one of them binds `__subclasshook__`. A base outside the project and the table
    /// stands for itself. For the code `asker` names ([`Self::value_classes_for`]).
    pub fn implementers(
        &self,
        kind: ContainerKind,
        level: FamilyLevel,
        asker: Asker,
    ) -> &FamilyMembers {
        self.read(|k| k.note(KeyKind::ClassFact, family_key(kind, level)));
        (self.families.get(&(kind, level, asker))).unwrap_or(&NO_MEMBERS)
    }

    /// Whether the instances of the project class `class` hold items as a builtin `list`,
    /// `dict`, or `set` does: its MRO reaches one of them or a standard-library class deriving
    /// from one (`collections.defaultdict`), not only an ABC of the family.
    pub fn holds_items(&self, class: &str) -> bool {
        const KINDS: [ContainerKind; 3] =
            [ContainerKind::Dict, ContainerKind::List, ContainerKind::Set];
        let holder =
            |f: &ContainerFamily| KINDS.contains(&f.kind) && FamilyLevel::Builtin.admits(f.role);
        self.is_project_class(class)
            && (self.mro(class).iter()).any(|c| ContainerFamily::of(c).is_some_and(holder))
    }

    /// The instance of a library container class an instance of the project class `class` is,
    /// for the library methods it inherits, among them `method`: the container base of the
    /// first class along its MRO that subscripts one ([`ClassDecl::container_base`], `class
    /// Imports(defaultdict[str, set[str]])`). `None` without one, and when a class an instance
    /// of `class` may be ([`Self::value_classes`]) binds, in its body or by a store after it
    /// ([`Self::lookup_rebound`]), how an item is read or iterated (`__getitem__`,
    /// `__missing__`, `__iter__`) or `method`: by a `def`, an assignment, an alias, or a
    /// decorator's result, its items or the method's result may be other objects than the
    /// arguments name. A store through a receiver that may be any class object (a class
    /// decorator's `cls.__missing__ = f`) may bind one on it too ([`Self::bound_after_body`]).
    /// For a read or a call in the code `asker` names.
    pub(crate) fn library_view(
        &self,
        class: &str,
        method: &str,
        asker: Asker,
    ) -> Option<crate::types::Obj> {
        self.container_view(
            class,
            &["__getitem__", "__missing__", "__iter__", method],
            asker,
        )
    }

    /// The first class outside the project along the MRO of `class` a type checker reads
    /// (`collections.abc.Sequence` for `class Rows(Base, Sequence[Row])`): the library class an
    /// instance takes the methods no project class along it defines from.
    pub(crate) fn library_base(&self, class: &str) -> Option<String> {
        let mro = self.declared_mro(class);
        mro.iter().find(|c| !self.is_project_class(c)).cloned()
    }

    /// [`Self::library_view`] for `method`, one of [`STORED_READS`], when the first class outside
    /// the project along the MRO of `class` is a builtin container or a standard-library class
    /// deriving from one that keeps its methods (`collections.OrderedDict`): that method reads
    /// the items the instance stores without calling a method of the instance, so only a
    /// binding of `method` itself makes it give other objects than the arguments name.
    pub(crate) fn stored_view(
        &self,
        class: &str,
        method: &str,
        asker: Asker,
    ) -> Option<crate::types::Obj> {
        let base = self.library_base(class)?;
        let family = ContainerFamily::of(&base)?;
        let builtin = matches!(family.role, FamilyRole::Builtin | FamilyRole::Derived);
        if !builtin || !STORED_READS.contains(&method) {
            return None;
        }
        self.container_view(class, &[method], asker)
    }

    /// [`Self::library_view`] for the library method `method` a call reaches on an instance of
    /// the project class `class` past the class's own bindings ([`ReachedMethod`]): `super()`
    /// in a method of the class finds the method past it, and a library class called with the
    /// instance first (`dict.get(self, key)`) runs its own. The method the class or a subclass
    /// binds is then not the one that runs. Only a method that reads the items the instance
    /// stores without calling a method of the instance ([`STORED_READS`] of a builtin container
    /// or a standard-library class deriving from one) gets the container: one that runs a
    /// special method (`ChainMap.get` runs `self[key]`, `dict.__getitem__` runs `__missing__`)
    /// may run what a subclass in another module binds, which a module's return facts do not
    /// see. Past the class, a class the lookup may find the method in first binds it
    /// ([`Self::binds_beyond`]). A class that does not derive from the library class it is
    /// handed to gets none (the call raises), and so does a project class called the same way
    /// (`Base.get(self, key)`), whose own `get` runs.
    pub(crate) fn reached_view(
        &self,
        class: &str,
        reached: ReachedMethod<'_>,
        method: &str,
        asker: Asker,
    ) -> Option<crate::types::Obj> {
        let class = self.canonical(class);
        if !self.is_project_class(&class) {
            return None;
        }
        let library = match reached {
            ReachedMethod::PastClass => self.library_base(&class)?,
            ReachedMethod::OfLibrary(library) => {
                let mro = self.declared_mro(&class);
                (!self.is_project_class(library) && mro.iter().any(|c| c == library))
                    .then(|| library.to_owned())?
            }
        };
        let reads_stored = ContainerFamily::of(&library).is_some_and(|f| {
            matches!(f.role, FamilyRole::Builtin | FamilyRole::Derived)
                && STORED_READS.contains(&method)
        });
        let past = matches!(reached, ReachedMethod::PastClass);
        if !reads_stored || past && self.binds_beyond(&class, method, asker) {
            return None;
        }
        self.container_view(&class, &[], asker)
    }

    /// The container base [`Self::library_view`] reads, `None` when a class an instance of
    /// `class` may be binds one of `names`.
    fn container_view(
        &self,
        class: &str,
        names: &[&str],
        asker: Asker,
    ) -> Option<crate::types::Obj> {
        let class = self.canonical(class);
        if !self.is_project_class(&class) {
            return None;
        }
        let mro = self.declared_mro(&class);
        let base = (mro.iter()).find_map(|c| self.class(c)?.container_base.as_deref())?;
        if !names.is_empty() && self.binds_any(&class, names, asker) {
            return None;
        }
        self.declared_ty(&Ty::Inst(base.clone()))?.obj().cloned()
    }

    /// Whether a class an instance of the project class `class` may be
    /// ([`Self::value_classes`]) binds one of `names`, in its body or by a store after it
    /// ([`Self::lookup_rebound`], [`Self::bound_after_body`]): by a `def`, an assignment
    /// (`__iter__ = iter_rows`), an alias, or a decorator's result. The answer is kept per class,
    /// so the loops over a base in each of its subclasses walk them once.
    pub(crate) fn binds_any(&self, class: &str, names: &[&str], asker: Asker) -> bool {
        self.binds_among(class, names, false, asker)
    }

    /// [`Self::binds_any`] for `method` among the classes a lookup of it past the project class
    /// `class` may reach (`super().method()` in a method of the class): those along its MRO
    /// after it, and those along the MRO of a subclass that its other bases put after it. A
    /// subclass comes before the class in the MRO of each of its instances, so what it or the
    /// class binds is never found there.
    pub(crate) fn binds_beyond(&self, class: &str, method: &str, asker: Asker) -> bool {
        self.binds_among(class, &[method], true, asker)
    }

    /// [`Self::binds_any`], among the classes past `class` only where `past` says so
    /// ([`Self::binds_beyond`]).
    fn binds_among(&self, class: &str, names: &[&str], past: bool, asker: Asker) -> bool {
        let class = self.canonical(class);
        let key = (class.clone(), names.join(" "), past, asker);
        self.kept(&self.binds, key, || {
            let budget = Budget::unmetered("heki_effect::resolver::ProjectDecls::binds_any");
            let binds = |c: &String| {
                budget.take(1);
                self.read(|k| k.note(KeyKind::ClassFact, c));
                self.class(c).is_none_or(|d| {
                    (names.iter()).any(|n| {
                        d.members.contains(*n)
                            || self.lookup_rebound(std::slice::from_ref(c), n, asker)
                    })
                })
            };
            let mut classes = self.value_classes(&class);
            if past {
                let before = self.subclasses_of(&class, Asker::Tests);
                classes.retain(|c| *c != class && before.binary_search(c).is_err());
            }
            let after_body = |n: &&str| self.bound_after_body(&classes, n, asker);
            classes.iter().any(binds) || names.iter().any(after_body)
        })
    }

    /// Whether `class` is a nominal container ABC ([`ContainerFamily::nominal_abc`]) whose
    /// family the project leaves closed: a value of it is an instance of a builtin of the
    /// family, of another class outside the project that implements it, or of a project
    /// implementer ([`Self::implementers`]).
    pub(crate) fn established_abc(&self, class: &str) -> bool {
        ContainerFamily::nominal_abc(class).is_some_and(|(kind, level)| {
            self.implementers(kind, level, Asker::Tests).open.is_none()
        })
    }

    /// [`Self::implementers`] of every family and level.
    fn family_members(&self) -> FxHashMap<(ContainerKind, FamilyLevel, Asker), FamilyMembers> {
        // What each class is registered with: the receivers named by a class of the table or
        // of the project (a `register` of another object is no ABC's).
        let mut registered: FxHashMap<String, BTreeSet<String>> = FxHashMap::default();
        for m in self.modules.values() {
            for (receiver, classes) in &m.abc_registrations {
                let receiver = self.canonical(receiver);
                if ContainerFamily::of(&receiver).is_some() || self.is_project_class(&receiver) {
                    let classes = classes.iter().map(|c| {
                        if c == "*" {
                            c.clone()
                        } else {
                            self.canonical(c)
                        }
                    });
                    registered.entry(receiver).or_default().extend(classes);
                }
            }
        }
        let mut out = FxHashMap::default();
        for kind in [ContainerKind::List, ContainerKind::Dict, ContainerKind::Set] {
            for level in FamilyLevel::EVERY {
                let registrations = (level != FamilyLevel::Builtin).then_some(&registered);
                // A class of the table no project class derives from, and that nothing is
                // registered with, adds no member.
                let roots = ContainerFamily::within(kind, level).filter(|c| {
                    self.subclasses.contains_key(*c)
                        || registrations.is_some_and(|r| r.contains_key(*c))
                });
                let roots: Vec<String> = roots.map(str::to_owned).collect();
                for asker in [Asker::Production, Asker::Tests] {
                    let members = self.members_from(roots.iter().cloned(), registrations, asker);
                    out.insert((kind, level, asker), members);
                }
            }
        }
        out
    }

    /// The project classes a value of one of `roots` may be in the code `asker` names
    /// ([`Self::own_value_classes`]), and, with `registered`, those of the classes registered
    /// with one of them or with one of those. One walk visits each class at most twice: as one
    /// whose values it lists (a root or a registered class) and as a member.
    fn members_from(
        &self,
        roots: impl Iterator<Item = String>,
        registered: Option<&FxHashMap<String, BTreeSet<String>>>,
        asker: Asker,
    ) -> FamilyMembers {
        let budget = Budget::unmetered("heki_effect::resolver::ProjectDecls::members_from");
        let mut names: Vec<String> = roots.collect();
        let mut ids: FxHashMap<String, usize> = (names.iter().cloned())
            .enumerate()
            .map(|(i, c)| (c, i))
            .collect();
        let starts: Vec<(usize, bool)> = (0..names.len()).map(|i| (i, true)).collect();
        let mut open = None;
        let mut members: FxHashSet<usize> = FxHashSet::default();
        // A node is a class and whether its values are listed from it (a root or a registered
        // class) or it is a member of the list.
        let next = |(id, lists): (usize, bool), out: &mut Vec<(usize, bool)>| {
            let class = names[id].clone();
            let mut next: Vec<(String, bool)> = Vec::new();
            if lists {
                next.extend(
                    self.own_value_classes(&class, asker)
                        .into_iter()
                        .map(|c| (c, false)),
                );
            }
            for r in registered.and_then(|r| r.get(&class)).into_iter().flatten() {
                if r == "*" {
                    open.get_or_insert_with(|| FamilyOpen::Register(class.clone()));
                } else {
                    next.push((r.clone(), true));
                }
            }
            for (c, lists) in next {
                let id = *ids.entry(c).or_insert_with_key(|c| {
                    names.push(c.clone());
                    names.len() - 1
                });
                out.push((id, lists));
            }
        };
        // Unmetered: the walk ends, visiting every class of the family.
        let _ = reach(&budget, starts, next, |(id, lists)| {
            if !lists {
                members.insert(id);
            }
            Visit::<()>::Expand
        });
        let mut classes: Vec<String> = members.into_iter().map(|id| names[id].clone()).collect();
        classes.sort();
        if registered.is_some() {
            open = open.or_else(|| {
                (classes.iter())
                    .find(|c| {
                        self.class(c)
                            .is_some_and(|d| d.members.contains("__subclasshook__"))
                    })
                    .map(|c| FamilyOpen::SubclassHook(c.clone()))
            });
        }
        FamilyMembers { classes, open }
    }

    /// What reading `attr` on a value of the class `class` may run besides finding it, over
    /// [`Self::value_classes`]: the one reader of the classes a read depends on, for the
    /// attribute loads that do not raise (R7), the plain keys of `OPT113`, and the builtin
    /// methods no project subclass replaces (`MUT110`, `MUT114`). Kept per class and name as
    /// the MRO is ([`Self::forget_class_reads`]): the reads on a class deep in a long chain of
    /// bases walk the chain once.
    pub fn attr_read(&self, class: &str, attr: &str) -> AttrRead {
        self.attr_read_for(class, attr, Asker::Tests)
    }

    /// [`Self::attr_read`] over the classes a value may be in the code `asker` names
    /// ([`Self::value_classes_for`]).
    fn attr_read_for(&self, class: &str, attr: &str, asker: Asker) -> AttrRead {
        let class = self.canonical(class);
        let key = (class.clone(), attr.to_owned(), asker);
        self.kept(&self.attr_reads, key, || {
            self.read_attr(&class, attr, asker)
        })
    }

    /// [`Self::attr_read`] of the canonical `class`.
    fn read_attr(&self, class: &str, attr: &str, asker: Asker) -> AttrRead {
        let mut read = AttrRead {
            bases_known: true,
            ..AttrRead::default()
        };
        for c in self.mro(class).iter() {
            self.read(|k| k.note(KeyKind::ClassFact, c));
            match self.class(c) {
                Some(d) => read.declared |= d.members.contains(attr),
                None => read.bases_known &= PLAIN_BASES.contains(&c.as_str()),
            }
        }
        for c in self.value_classes_for(class, asker) {
            self.read(|k| k.note(KeyKind::ClassFact, &c));
            let Some(d) = self.class(&c) else { continue };
            read.custom_metaclass |= d.custom_metaclass;
            for b in d.bases.iter().map(|b| self.canonical(b)) {
                if b != class
                    && !self.is_project_class(&b)
                    && unread_base(&b)
                    && !read.unread_bases.contains(&b)
                {
                    read.unread_bases.push(b);
                }
            }
            read.getattribute |= d.members.contains("__getattribute__");
            read.getattr |= d.members.contains("__getattr__");
            if d.members.contains(attr) {
                read.binders.push(c.clone());
            }
            if d.code_attrs.contains(attr) {
                read.code_binders.push(c);
            }
        }
        read
    }

    /// Whether reading `attr`, an attribute every object has (`__class__`, `__dict__`), on a
    /// value of the project class `class` runs no code but finding it, on every class the value
    /// may be under R2: none binds the name, defines `__getattribute__`, or has a metaclass heki
    /// does not know, and every base outside the project is a plain base, one defining no
    /// attribute of its instances ([`NO_ATTRIBUTE_BASES`]: the `Protocol` of a protocol along
    /// the MRO), or one `catalog_stores` accepts (a base whose `__setattr__` the catalog says
    /// stores on the instance, R3). A value of a protocol may be of any class that has its
    /// members, which R2 does not cover. Kept per class and name for the life of the indexes,
    /// so the reads of one class's namespace walk its subclasses once; the catalog is fixed
    /// while the indexes are.
    pub(crate) fn object_attr_read_runs_no_code(
        &self,
        class: &str,
        attr: &str,
        catalog_stores: impl Fn(&str) -> bool,
    ) -> bool {
        let class = self.canonical(class);
        self.object_attr_reads
            .ask(self, (class.clone(), attr.to_owned()), || {
                let read = self.attr_read(&class, attr);
                let known_base = |b: &str| NO_ATTRIBUTE_BASES.contains(&b) || catalog_stores(b);
                !self.is_protocol(&class)
                    && read.binders.is_empty()
                    && !read.runs_hook(false)
                    && !self.bound_after_body(
                        &self.value_classes(&class),
                        "__getattribute__",
                        EVERY_STORE,
                    )
                    && (read.bases_known || self.binds_none_of(&class, &[], known_base))
            })
    }

    /// Whether reading `attr` on an instance of the project class `class` (or, under assumption
    /// R2, of a project subclass) reads a plain attribute and runs no code of the project: a
    /// class along its MRO declares it (a field, a slot, or what its body or methods store), no
    /// class a value may be ([`Self::value_classes`]) binds it to a method, property, or other
    /// call in its body or defines `__getattr__` or `__getattribute__`, every base is a project
    /// class (or `object`, `NamedTuple`, `Generic`), and no metaclass heki does not know creates
    /// the class.
    /// Whether a store of `attr` on a value of the class `class` stores it in the instance as far
    /// as the bases go: every class along the MRO of every class the value may be
    /// ([`Self::value_classes`]) is a project class, a plain base, or a library base the
    /// catalog says keeps what its subclasses' code stores in the instance and binds no data
    /// descriptor of the name (`heki_kb::EcosystemEntry::plain_attributes_except`, R3:
    /// `django.db.models.Model`).
    pub fn bases_store_plainly(&self, class: &str, attr: &str, kb: &EffectiveEcosystemKb) -> bool {
        let plain = |c: &String| {
            self.is_project_class(c)
                || PLAIN_BASES.contains(&c.as_str())
                || kb.stores_plainly(c, attr)
        };
        self.value_classes(class)
            .iter()
            .all(|c| self.mro(c).iter().all(plain))
    }

    pub fn plain_attr(&self, class: &str, attr: &str) -> bool {
        let read = self.attr_read(class, attr);
        read.bases_known && read.declared && !read.runs_hook(true) && read.code_binders.is_empty()
    }

    /// Whether reading `attr` on a value of the class `class` runs no code and gives what the
    /// instance holds in it, or the class attribute: as [`Self::plain_attr`], except that a class
    /// body binding the name to an `object()` sentinel ([`Self::object_sentinel`]) binds no
    /// descriptor (`object` defines no `__get__`), and that a base outside the project may be
    /// one whose `__setattr__` the catalog describes as storing on the instance, which installs
    /// no descriptor for the attribute and defines no `__getattribute__` (R3:
    /// `pydantic.BaseModel`). The bases of every class the value may be count, a subclass's
    /// too.
    pub fn plain_sentinel_attr(&self, class: &str, attr: &str, kb: &EffectiveEcosystemKb) -> bool {
        let read = self.attr_read(class, attr);
        let known_base = |b: &str| {
            PLAIN_BASES.contains(&b)
                || kb
                    .lookup(&format!("{b}.__setattr__"))
                    .is_some_and(|e| e.stores_on_instance)
        };
        let bases_known = self
            .mro(class)
            .iter()
            .all(|c| self.is_project_class(c) || known_base(c))
            && self.value_classes(class).iter().all(|c| {
                self.class(c).is_some_and(|d| {
                    d.bases.iter().all(|b| {
                        let b = self.canonical(b);
                        self.is_project_class(&b) || known_base(&b)
                    })
                })
            });
        bases_known
            && read.declared
            && !read.runs_hook(true)
            && read.code_binders.iter().all(|c| {
                self.class(c)
                    .and_then(|d| d.named_attrs.get(attr)?.body.as_deref())
                    .and_then(|name| self.object_sentinel(name))
                    .is_some()
            })
    }

    /// The canonical fqn of the `object()` sentinel the module-level name `fqn` holds: through
    /// re-exports ([`Self::canonical_value`]), one of its module's
    /// [`ModuleDecls::object_sentinels`] that no other module rebinds or deletes.
    pub fn object_sentinel(&self, fqn: &str) -> Option<String> {
        let fqn = self.canonical_value(fqn)?;
        let (m, rest) = self.split_module(&fqn)?;
        // Built once for every reader of the declarations: asks as production code.
        (m.object_sentinels.contains(rest) && !self.rebound_elsewhere(&fqn, Asker::Production))
            .then_some(fqn)
    }

    /// The `object()` sentinels the code of the project class `class` itself puts in the
    /// attributes of its instances ([`ClassDecl::named_attrs`]). Stored where an instance is
    /// known to hold it: the default of a field that the `__init__` a stdlib dataclass
    /// generates stores, a store `self.attr = S` in a method, each storing on the instance
    /// itself (no property, `__setattr__`, or metaclass: [`Self::attr_write_runs_code`]), and
    /// the default of a public field under a base the catalog describes as keeping hashable
    /// defaults (R3: `pydantic.BaseModel`) that validates no default ([`NamedAttr`] and
    /// `Self::may_validate_defaults`). Not stored where the class only annotates a field with the
    /// sentinel as its default under another base, which may or may not store it.
    pub fn held_sentinels(&self, class: &str, kb: &EffectiveEcosystemKb) -> Vec<HeldSentinel> {
        let mut out: Vec<HeldSentinel> = Vec::new();
        let decl = self.class(class);
        for (attr, named) in decl.iter().flat_map(|d| &d.named_attrs) {
            let plain_store = || !self.attr_write_runs_code(class, attr);
            for name in &named.held {
                if let Some(sentinel) = self.object_sentinel(name) {
                    out.push(HeldSentinel {
                        attr: attr.clone(),
                        sentinel,
                        stored: plain_store(),
                    });
                }
            }
            let default = named
                .body
                .as_deref()
                .filter(|_| named.annotated)
                .and_then(|name| self.object_sentinel(name));
            if let Some(sentinel) = default
                && !out
                    .iter()
                    .any(|h| h.attr == *attr && h.sentinel == sentinel)
                && decl.is_some_and(|d| self.may_store_defaults(class, d))
            {
                let kept = !attr.starts_with('_')
                    && !named.validates_default
                    && self.keeps_hashable_defaults(class, kb)
                    && !self.may_validate_defaults(class);
                out.push(HeldSentinel {
                    attr: attr.clone(),
                    sentinel,
                    stored: kept && plain_store(),
                });
            }
        }
        out
    }

    /// Whether code heki does not follow may store the defaults of the class's fields on its
    /// instances: an `__init__` of a stdlib dataclass's own (which the generated one would
    /// have stored), a class a project `dataclass_transform` builds, or a base outside the
    /// project other than `object`, `typing.Generic`, `abc.ABC`, and `NamedTuple`. A class of the
    /// project's own otherwise holds an annotated default only as its class attribute.
    fn may_store_defaults(&self, class: &str, decl: &ClassDecl) -> bool {
        self.read(|k| k.note(KeyKind::ClassFact, class));
        decl.dataclass.is_some() && self.own_method(class, "__init__").is_some()
            || self.built.contains_key(class)
            || self.mro(class).iter().any(|c| {
                !self.is_project_class(c)
                    && !PLAIN_BASES.contains(&c.as_str())
                    && !HOOKLESS_BASES.contains(&c.as_str())
            })
    }

    /// The project classes whose instances an object of the project class `class` may hold in
    /// its attributes, by the attribute types its classes declare (`ClassDecl::typed_attrs`: a
    /// class, the members of a union, the items of a generic container, the structural
    /// implementations of a protocol), each once with the first attribute that holds it. A class
    /// whose own copy is decided otherwise ([`Self::copy_decided_by_class`]) is left out: what a
    /// deep copy makes of it is not its attributes' copies. A walk below several levels of
    /// attributes reads this once per class it reaches. For the code `asker` names, which
    /// decides the implementations of a protocol ([`ImplementedBy::listed`]).
    pub fn classes_in_attributes(&self, class: &str, asker: Asker) -> Vec<(String, String)> {
        let mut seen = FxHashSet::from_iter([self.canonical(class)]);
        let mut out: Vec<(String, String)> = Vec::new();
        let mro = self.mro(class);
        let declared = mro.iter().filter_map(|m| self.class(m));
        for (attr, ty) in declared.flat_map(|d| d.typed_attrs()) {
            for h in self.classes_held_by(ty.members(), asker) {
                if seen.insert(h.clone()) && !self.copy_decided_by_class(&h, CopyDepth::Deep) {
                    out.push((h, attr.to_owned()));
                }
            }
        }
        out
    }

    /// The project classes whose instances a value of `ty` may hold as a generic container, as
    /// an attribute of that type holds them ([`Self::classes_in_attributes`]: the items its type
    /// names, one level), for the members whose class `keep` accepts (the classes a narrowed
    /// value may still be). For the code `asker` names.
    pub(crate) fn classes_in_container(
        &self,
        ty: &Ty,
        keep: impl Fn(&str) -> bool,
        asker: Asker,
    ) -> Vec<String> {
        self.classes_held_by(ty.members().iter().filter(|o| keep(&o.class)), asker)
    }

    /// The project classes whose instances a value typed by one of `members` may be: each
    /// member's class and the classes of its items ([`ty_classes`]), with the structural
    /// implementations of a protocol, each once.
    fn classes_held_by<'o>(
        &self,
        members: impl IntoIterator<Item = &'o Obj>,
        asker: Asker,
    ) -> Vec<String> {
        let mut found = Vec::new();
        for obj in members {
            ty_classes(obj, &mut found);
        }
        let mut held: Vec<String> = Vec::new();
        for t in found.iter().map(|t| self.canonical(t)) {
            held.extend(
                self.protocol_implementers(&t, asker)
                    .into_iter()
                    .flatten()
                    .cloned(),
            );
            held.push(t);
        }
        let mut out: Vec<String> = Vec::new();
        for h in held {
            if self.is_project_class(&h) && !out.contains(&h) {
                out.push(h);
            }
        }
        out
    }

    /// Whether a project class along the MRO of `class` configures the model
    /// ([`ClassDecl::configures_model`]): a field validating its default holds what the
    /// validation returns.
    fn may_validate_defaults(&self, class: &str) -> bool {
        (self.mro(class).iter()).any(|c| self.class(c).is_some_and(ClassDecl::configures_model))
    }

    /// Whether a base of the project class `class` outside the project is one the catalog
    /// describes as building instances that hold a field's hashable default itself
    /// (`EcosystemEntry::keeps_hashable_defaults`).
    fn keeps_hashable_defaults(&self, class: &str, kb: &EffectiveEcosystemKb) -> bool {
        self.mro(class).iter().any(|c| {
            !self.is_project_class(c) && kb.lookup(c).is_some_and(|e| e.keeps_hashable_defaults)
        })
    }

    /// Whether something of the class `class` itself decides what a copy of `depth` makes of
    /// its instances, in place of copying their attributes: a copy hook along its MRO
    /// ([`copy_hooks`]), or a `copyreg` registration of the class ([`Self::copy_registered`]).
    /// Either may keep any value.
    pub fn copy_decided_by_class(&self, class: &str, depth: CopyDepth) -> bool {
        let class = self.canonical(class);
        let hooks = copy_hooks(depth);
        self.mro(&class).iter().any(|c| {
            self.read(|k| k.note(KeyKind::ClassFact, c));
            self.class(c)
                .is_some_and(|d| hooks.iter().any(|h| d.members.contains(*h)))
        }) || self.copy_registered(&class)
    }

    /// Whether a project module registers the class `class` with `copyreg`
    /// (`ModuleDecls::copy_registrations`), or a class heki cannot name: `copy.deepcopy` then
    /// copies an instance whose exact class it is by the registered function.
    pub fn copy_registered(&self, class: &str) -> bool {
        self.read(|k| {
            k.note(KeyKind::ClassFact, class);
            k.note(KeyKind::ClassFact, "*");
        });
        self.copy_registered.contains(class) || self.copy_registered.contains("*")
    }

    /// What `copy.deepcopy` (`depth` deep, without a `memo`) or `copy.copy` (shallow) does with
    /// a value of the project class `class`, an instance of it or, under R2, of a project
    /// subclass ([`CopyMade`]). The copy protocol looks for `__deepcopy__` on the instance (where
    /// `__getattr__` and `__getattribute__` may answer; `copy.copy` looks for `__copy__` on the
    /// class), then for a `copyreg` registration of its exact class, then for `__reduce_ex__` /
    /// `__reduce__`, whose default reads `__getstate__` and makes the copy take the state
    /// through `__setstate__` when the class defines one; with none of them, the copy is a new
    /// instance whose attributes are the original's values, or deep copies of them.
    ///
    /// The answer is kept per class and depth for the life of the indexes, so the copies of
    /// instances of one class walk its subclasses once; the catalog is the project's, fixed while
    /// the indexes are (a change of the configuration loads the project again).
    pub fn copy_of(&self, class: &str, depth: CopyDepth, kb: &EffectiveEcosystemKb) -> CopyMade {
        let class = self.canonical(class);
        self.kept(&self.copies, (class.clone(), depth), || {
            self.find_copy_of(&class, depth, kb)
        })
    }

    /// Whether a replace (`how`, [`replace_protocol`]) of an instance of the project class
    /// `class` calls the class itself, building a new instance of it: for `dataclasses.replace`,
    /// a stdlib dataclass along its MRO gives the class its fields; for `copy.replace`, the first
    /// class along the MRO that has `__replace__` is a stdlib dataclass or a `NamedTuple`, whose
    /// generated method builds the copy. A `__replace__` (or a `NamedTuple`'s `_replace` /
    /// `_make`) a project class defines decides what the call returns, and a base outside the
    /// project may define one.
    pub(crate) fn replace_constructs(&self, class: &str, how: Replace) -> bool {
        let class = self.canonical(class);
        for c in self.mro(&class).iter() {
            self.read(|k| k.note(KeyKind::ClassFact, c));
            let Some(d) = self.class(c) else {
                return false;
            };
            let named_tuple = || (d.bases.iter()).any(|b| NAMED_TUPLE_BASES.contains(&b.as_str()));
            match how {
                Replace::Dataclass if d.dataclass.is_some() => return true,
                Replace::Dataclass => {}
                Replace::Method => {
                    let hooks = ["__replace__", "_replace", "_make"];
                    if hooks.iter().any(|h| d.members.contains(*h)) {
                        return false;
                    }
                    if d.dataclass.is_some() || named_tuple() {
                        return true;
                    }
                }
            }
        }
        false
    }

    /// [`Self::copy_of`] of the canonical `class`, decided.
    fn find_copy_of(&self, class: &str, depth: CopyDepth, kb: &EffectiveEcosystemKb) -> CopyMade {
        let hooks = copy_hooks(depth);
        let hooked = |d: &ClassDecl| hooks.iter().any(|h| d.members.contains(*h));
        if self.copy_decided_by_class(class, depth) {
            return CopyMade::Hooked;
        }
        let mro = self.mro(class);
        // Deep copying an element can publish the new container through the memo.
        // A shallow copy still fills it through a method that can publish it.
        let fill = mro.iter().skip(1).find_map(|c| match (depth, c.as_str()) {
            (CopyDepth::Shallow, "builtins.dict") => Some("__setitem__"),
            (CopyDepth::Shallow, "builtins.list") => Some("append"),
            _ => None,
        });
        // The catalog can also describe a base's copy hook as copying the
        // attributes to this depth (R3).
        let known_base = |c: &str| {
            HOOKLESS_BASES.contains(&c)
                || fill.is_some() && matches!(c, "builtins.dict" | "builtins.list")
                || kb
                    .lookup(&format!("{c}.{}", hooks[0]))
                    .is_some_and(|e| e.copy_sanitizer == Some(depth))
        };
        let mut answer = if fill.is_some() {
            CopyMade::Instance
        } else {
            CopyMade::Attributes
        };
        for c in mro.iter() {
            if !self.is_project_class(c) && !known_base(c) {
                answer = CopyMade::Open;
            }
        }
        for c in self.value_classes(class) {
            self.read(|k| k.note(KeyKind::ClassFact, &c));
            let Some(d) = self.class(&c) else { continue };
            let lookup_hooks = ["__getattr__", "__getattribute__"];
            let unknown_base = d.bases.iter().any(|b| {
                let b = self.canonical(b);
                !self.is_project_class(&b) && !known_base(&b)
            });
            // Shallow copying looks up __copy__ on the class. Pickle hooks
            // such as __reduce_ex__ can also be installed on the instance.
            let runs_code = fill.is_some_and(|insert| {
                let rebuild = ["__new__", "__dict__", "__setattr__", insert];
                self.stores_any_attr(&c, d)
                    || rebuild.iter().any(|name| d.members.contains(*name))
                    || hooks
                        .iter()
                        .chain(&lookup_hooks)
                        .chain(&rebuild)
                        .any(|name| {
                            self.bound_after_body(std::slice::from_ref(&c), name, EVERY_STORE)
                                || *name != "__copy__"
                                    && (self.attr_store(&c, d, name).is_some()
                                        || self.attr_stored_elsewhere(&c, name)
                                        || self.attr_stored_untyped(name))
                        })
            });
            // Restoring state reads the copy's __dict__ at either depth. A
            // descriptor in the class body can publish even an ordinary copy.
            if hooked(d)
                || lookup_hooks.iter().any(|h| d.members.contains(*h))
                || d.body_binds("__dict__")
                || runs_code
                || d.custom_metaclass
                || unknown_base
                || c != class && self.copy_registered(&c)
            {
                answer = CopyMade::Open;
            }
        }
        answer
    }

    /// Whether reading the method `attr` on an instance of the project class `class` (or, under
    /// assumption R2, of a project subclass) finds a method and runs no code of the project, so
    /// the load cannot raise: its MRO finds a project method that no decorator replaces
    /// (`FunctionDecl::called_as_defined`; a property's getter runs on the read), every class a
    /// value may be that binds the name to code binds it to such a method too, and none defines
    /// `__getattribute__` or has a metaclass other than `type`.
    pub fn method_read_runs_no_code(&self, class: &str, attr: &str) -> bool {
        let plain_method = |key: Option<FuncKey>| {
            key.and_then(|k| self.function_decl(&k))
                .is_some_and(|d| d.called_as_defined)
        };
        if !plain_method(self.mro_method(class, attr)) {
            return false;
        }
        let read = self.attr_read(class, attr);
        !read.runs_hook(false)
            && read
                .code_binders
                .iter()
                .all(|c| plain_method(self.own_method(c, attr)))
    }

    /// The class whose `__hash__` the instances of the project class `class` use: the first
    /// class along its MRO whose body defines `__hash__` as a method, or binds `__eq__` without
    /// binding `__hash__` (Python then sets its `__hash__` to `None`). `None` when no project
    /// class before an external base does (heki does not know what an external class defines),
    /// or when a class binds `__hash__` otherwise (`__hash__ = Base.__hash__`).
    pub fn hash_owner(&self, class: &str) -> Option<String> {
        self.mro(class)
            .iter()
            .cloned()
            .find_map(|c| {
                self.read(|k| k.note(KeyKind::ClassFact, &c));
                let binds =
                    |d: &ClassDecl| (d.members.contains("__hash__"), d.members.contains("__eq__"));
                let defines = || {
                    self.methods_of(&c)
                        .iter()
                        .any(|k| k.qualname.rsplit('.').next() == Some("__hash__"))
                };
                match self.class(&c).map(binds) {
                    None => Some(None),
                    Some((true, _)) => Some(defines().then_some(c)),
                    Some((false, true)) => Some(Some(c)),
                    Some((false, false)) => None,
                }
            })
            .flatten()
    }

    /// Whether the instances of the project class `class` hash: `Some(false)` when the first
    /// class along its MRO that decides `__hash__` sets it to `None` (it binds `__eq__` without
    /// `__hash__`, or it is a stdlib `@dataclass` with `eq` on, not frozen and without
    /// `unsafe_hash`), `Some(true)` when that class defines `__hash__` as a method, is a frozen
    /// `@dataclass` with `eq` on (or passes `unsafe_hash=True`) where neither it nor a class after
    /// it along the MRO annotates a field with a container type, or when no class decides it
    /// before `object`. `None` when heki does not know: an external base other than `object`
    /// comes first, a decorator argument is no literal, a class binds `__hash__` otherwise, a
    /// dataclass hashing its fields has a container field of its own or inherits one (its hash
    /// raises when the field holds a list), or a base after it is an external class other than
    /// `object` (whose fields heki does not see).
    pub fn instances_hash(&self, class: &str) -> Option<bool> {
        let mro = self.mro(class);
        for (at, c) in mro.iter().enumerate() {
            self.read(|k| k.note(KeyKind::ClassFact, c));
            let Some(decl) = self.class(c) else {
                return (c == "builtins.object").then_some(true);
            };
            if decl.members.contains("__hash__") {
                let method = (self.methods_of(c).iter())
                    .any(|k| k.qualname.rsplit('.').next() == Some("__hash__"));
                return method.then_some(true);
            }
            match decl.decorators.iter().find_map(|d| d.hash) {
                // The generated `__hash__` hashes the fields the class inherits too.
                Some(DataclassHash::Fields) => {
                    let no_container_field = |b: &String| {
                        self.read(|k| k.note(KeyKind::ClassFact, b));
                        match self.class(b) {
                            Some(d) => d.container_fields.is_empty(),
                            None => b == "builtins.object",
                        }
                    };
                    return mro.iter().skip(at).all(no_container_field).then_some(true);
                }
                Some(DataclassHash::Removed) => return Some(false),
                Some(DataclassHash::Unread) => return None,
                Some(DataclassHash::Inherited) | None => {}
            }
            if decl.members.contains("__eq__") {
                return Some(false);
            }
        }
        Some(true)
    }

    /// [`Self::method_not_overridden_for`] the code of a test module, for which a value may be
    /// an instance of any project subclass.
    pub fn method_not_overridden(
        &self,
        class: &str,
        method: &str,
        by_name: bool,
        kb: &EffectiveEcosystemKb,
    ) -> bool {
        self.method_not_overridden_for(class, method, by_name, kb, Asker::Tests)
    }

    /// Whether `method` of `class` (a builtin container, say) runs on every instance of `class`
    /// the code `asker` names may hold: under R2 a value of type `class` may be an instance of
    /// a project subclass, for the code of a module that is no test module one outside the test
    /// modules. No class a value may be ([`Self::value_classes_for`]) binds `method`, derives
    /// from a class outside the project that may bind it ([`unread_base`],
    /// [`library_base_may_bind`]: `enum.Enum` in `class Color(str, Enum)` binds no `__iter__`),
    /// has a metaclass other than `type` (which may install it), or, when the method is looked
    /// up by name (`xs.sort()`, not the operator or item store that calls it implicitly, which
    /// skips it), defines `__getattribute__`.
    pub fn method_not_overridden_for(
        &self,
        class: &str,
        method: &str,
        by_name: bool,
        kb: &EffectiveEcosystemKb,
        asker: Asker,
    ) -> bool {
        let read = self.attr_read_for(class, method, asker);
        read.binders.is_empty()
            && !(read.unread_bases.iter()).any(|b| library_base_may_bind(kb, b, method))
            && !read.custom_metaclass
            && !(by_name && read.getattribute)
    }

    /// Where the special method `name` that Python looks up on the class of an instance of
    /// `class` comes from, over every class the instance may be under R2 ([`Self::value_classes`]),
    /// the one that may run the most. A class of the project defines it when it binds the name
    /// or has a metaclass heki does not know (which may add it); past them, a builtin type has
    /// the interpreter's own, `object` or a plain base `object`'s (a `NamedTuple` a tuple's, a
    /// `TypedDict` a dict's, [`runtime_builtin`]), and any other class outside the project may
    /// define it, as heki does not read it. Every
    /// base outside the project of a class the instance may be counts, wherever its MRO puts it.
    /// An instance of a nominal container ABC that is no project implementer is taken to run what
    /// the family's builtins run (a `Mapping` a `dict`'s), as R2 takes a `dict` that is a
    /// `defaultdict`; whether the family is closed is the caller's question
    /// ([`Self::established_abc`]).
    pub(crate) fn special_method_owner(&self, class: &str, name: &str) -> MethodOwner {
        let outside = |c: &str| {
            if matches!(c, "object" | "builtins.object")
                || PLAIN_BASES.contains(&c) && runtime_builtin(c).is_none()
            {
                MethodOwner::Object
            } else if c.starts_with("builtins.") || runtime_builtin(c).is_some() {
                MethodOwner::Builtin
            } else {
                MethodOwner::Library(c.to_owned())
            }
        };
        let class = self.canonical(class);
        let mut owner = if self.is_project_class(&class) {
            MethodOwner::Object
        } else if ContainerFamily::nominal_abc(&class).is_some() {
            MethodOwner::Builtin
        } else {
            outside(&class)
        };
        for c in self.value_classes(&class) {
            self.read(|k| k.note(KeyKind::ClassFact, &c));
            let Some(d) = self.class(&c) else { continue };
            if d.custom_metaclass || d.members.contains(name) {
                return MethodOwner::Project;
            }
            for base in d.bases.iter().map(|b| self.canonical(b)) {
                if !self.is_project_class(&base) {
                    owner = owner.max(outside(&base));
                }
            }
        }
        owner
    }

    /// Whether no class a value of the class `class` may be (R2) binds one of the special
    /// methods `names` in the project or through a metaclass heki does not know.
    pub fn special_methods_not_in_project(&self, class: &str, names: &[&str]) -> bool {
        names
            .iter()
            .all(|n| self.special_method_owner(class, n) != MethodOwner::Project)
    }

    /// Whether a property getter of the project (`@property`, a cached property) is named
    /// `attr`: a cached property keeps its value in the instance `__dict__` under its getter's
    /// name, so no other name holds a value a getter of the project computed.
    pub fn names_property(&self, attr: &str) -> bool {
        self.read(|k| k.note(KeyKind::PropertyName, attr));
        self.property_names.contains(attr)
    }

    /// Whether a class a value of the class `class` may be (R2, [`Self::value_classes`]) binds
    /// `attr` to a property getter, so that an instance may keep a value under it.
    pub(crate) fn binds_property(&self, class: &str, attr: &str) -> bool {
        self.value_classes(class).iter().any(|c| {
            self.own_method(c, attr)
                .and_then(|k| self.function_decl(&k))
                .is_some_and(FunctionDecl::reads_as_property)
        })
    }

    /// The classes outside the project that project classes name among their bases
    /// (`unittest.TestCase`), each of which [`Self::subclasses_of`] knows the project subclasses
    /// of; in no order. A name under a project module that no definition holds is none.
    pub fn outside_bases(&self) -> impl Iterator<Item = &str> {
        (self.subclasses.keys())
            .filter(|class| !self.in_project_module(class))
            .map(String::as_str)
    }

    /// Every project class that (transitively) inherits from `class` whose instances the code
    /// `asker` names may hold ([`Self::direct_subclasses`]), sorted.
    pub fn subclasses_of(&self, class: &str, asker: Asker) -> Vec<String> {
        let mut out = Vec::new();
        let mut seen = FxHashSet::default();
        let mut stack = vec![self.canonical(class)];
        while let Some(c) = stack.pop() {
            for sub in self.direct_subclasses(&c, asker) {
                if seen.insert(sub.clone()) {
                    out.push(sub.clone());
                    stack.push(sub.clone());
                }
            }
        }
        out.sort();
        out
    }

    /// The project classes `class` inherits from (its MRO without itself and external bases).
    pub fn ancestors_of(&self, class: &str) -> Vec<String> {
        let class = self.canonical(class);
        self.mro(&class)
            .iter()
            .filter(|c| **c != class && self.is_project_class(c))
            .cloned()
            .collect()
    }

    /// The methods defined directly in the project class `class`.
    pub fn methods_of(&self, class: &str) -> Vec<FuncKey> {
        self.split_module(class)
            .into_iter()
            .flat_map(|(m, rest)| {
                let prefix = format!("{rest}.");
                m.functions
                    .keys()
                    .filter(move |q| {
                        q.strip_prefix(&prefix)
                            .is_some_and(|name| !name.contains('.'))
                    })
                    .map(|q| FuncKey {
                        module: m.module_name.clone(),
                        qualname: q.clone(),
                    })
            })
            .collect()
    }

    /// Whether `sub` derives (transitively) from `base`, both canonical.
    pub(crate) fn is_subclass(&self, sub: &str, base: &str) -> bool {
        self.mro(sub).iter().skip(1).any(|c| c == base)
    }

    /// Whether a key of the namespace of an instance of the project class `source`, or a field
    /// `source` declares, names an attribute an instance of the project class `class` may have
    /// already: `source` is `class` or derives from it, so its instances hold only attributes
    /// of the family of `class`, and a copy of such a namespace or of its fields adds none.
    pub(crate) fn keys_exist_in(&self, source: &str, class: &str) -> bool {
        self.derives_from(source, class)
    }

    /// Whether every instance of `class` is an instance of `base`: `class` is `base` or a project
    /// class deriving from it.
    pub fn derives_from(&self, class: &str, base: &str) -> bool {
        let (class, base) = (self.canonical(class), self.canonical(base));
        class == base || self.is_subclass(&class, &base)
    }

    /// The method resolution order of `class`: Python's C3 linearization of its project bases;
    /// an external base stands for itself (its bases are not known). A hierarchy C3 cannot
    /// linearize (Python rejects the class statement, or a cycle) keeps the depth-first,
    /// left-to-right order.
    fn mro(&self, class: &str) -> Arc<[String]> {
        self.mro_with(class, Chase::Reexports)
    }

    /// [`Self::mro`] with the bases a type checker reads ([`Chase::Bases`]): a base another
    /// module binds only under `if TYPE_CHECKING:` is the class that import names. What a
    /// method call finds along it types the call and is a target of it, never every target: at
    /// run time such a base may be another class ([`Self::lookup_rebound`]).
    fn declared_mro(&self, class: &str) -> Arc<[String]> {
        self.mro_with(class, Chase::Bases)
    }

    /// [`Self::mro`] with the bases chased as `how` says. The answer is kept until an index it
    /// reads is built again ([`Self::forget_class_reads`]): the call sites on a class deep in a
    /// long chain of bases walk the chain once.
    fn mro_with(&self, class: &str, how: Chase) -> Arc<[String]> {
        let class = self.canonical(class);
        let linearize = || -> Arc<[String]> {
            let (order, multiple) = self.depth_first_bases(&class, how);
            // Without multiple inheritance, the depth-first order is the linearization.
            if !multiple {
                return order.into();
            }
            let mut done = FxHashMap::default();
            (self.c3(&class, how, &mut done, &mut Vec::new()))
                .unwrap_or(order)
                .into()
        };
        self.kept(&self.mros, (how, class.clone()), linearize)
    }

    /// [`Self::mro`] by C3: `class` followed by the merge of its bases' linearizations and the
    /// list of its bases. `done` holds the linearizations computed so far, `open` the classes
    /// being linearized (a cycle has none).
    fn c3(
        &self,
        class: &str,
        how: Chase,
        done: &mut FxHashMap<String, Vec<String>>,
        open: &mut Vec<String>,
    ) -> Option<Vec<String>> {
        if let Some(mro) = done.get(class) {
            return Some(mro.clone());
        }
        if open.iter().any(|c| c == class) {
            return None;
        }
        let bases: Vec<String> = self
            .class(class)
            .map(|d| d.bases.iter().map(|b| self.chase(b, how)).collect())
            .unwrap_or_default();
        open.push(class.to_owned());
        let mut seqs: Vec<std::collections::VecDeque<String>> = Vec::new();
        for base in &bases {
            seqs.push(self.c3(base, how, done, open)?.into());
        }
        open.pop();
        seqs.push(bases.into());
        let mut out = vec![class.to_owned()];
        loop {
            seqs.retain(|s| !s.is_empty());
            let Some(head) = seqs
                .iter()
                .map(|s| &s[0])
                .find(|h| !seqs.iter().any(|s| s.iter().skip(1).any(|c| c == *h)))
                .cloned()
            else {
                break;
            };
            for s in &mut seqs {
                if s.front() == Some(&head) {
                    s.pop_front();
                }
            }
            out.push(head);
        }
        if !seqs.is_empty() {
            return None;
        }
        done.insert(class.to_owned(), out.clone());
        Some(out)
    }

    /// Depth-first, left-to-right base order (project and external classes), and whether a
    /// class along it has more than one base.
    fn depth_first_bases(&self, class: &str, how: Chase) -> (Vec<String>, bool) {
        let mut out = Vec::new();
        let mut multiple = false;
        let mut seen = FxHashSet::default();
        let mut stack = vec![class.to_owned()];
        while let Some(c) = stack.pop() {
            if !seen.insert(c.clone()) {
                continue;
            }
            if let Some(decl) = self.class(&c) {
                multiple |= decl.bases.len() > 1;
                for base in decl.bases.iter().rev() {
                    stack.push(self.chase(base, how));
                }
            }
            out.push(c);
        }
        (out, multiple)
    }

    /// Whether calling the class `class` may return an existing instance, or one of another
    /// class, instead of a new one of it: a project class along its MRO binds `__new__`, in its
    /// body or after it ([`Self::lookup_rebound`]; [`Self::bound_after_body`], also a class
    /// decorator's or an `__init_subclass__`'s store on the class it is handed), or it is an
    /// enumeration (`Color("red")` returns a member). For a call in the code `asker` names.
    pub fn may_reuse_instances(&self, class: &str, asker: Asker) -> bool {
        let mro = self.mro(class);
        mro.iter().any(|c| {
            self.read(|k| k.note(KeyKind::ClassFact, c));
            ENUMS.contains(&c.as_str())
                || self.own_method(c, "__new__").is_some()
                || (self.class(c)).is_some_and(|decl| decl.members.contains("__new__"))
        }) || self.bound_after_body(&mro, "__new__", asker)
            || self.lookup_rebound(&mro, "__new__", asker)
    }

    /// The type of the value of a member of the project enumeration `class` (`value`,
    /// `_value_`): the data type the enumeration mixes in (`class Version(str, Enum)`, an
    /// `IntEnum`), which the members' values are instances of. Without one, the enumeration keeps
    /// what its class body binds each member to as the value, so the value is one of those
    /// objects ([`ClassDecl::body_value_kinds`]), provided no class along the MRO may be a data
    /// type (a library class other than the enumerations, a dataclass) and no project class along
    /// it names a metaclass. `None` also when a project class along the MRO binds `__new__`,
    /// which may give the value another class, `_missing_`, which may make a member of any value,
    /// or `value` or `_value_` (also through `self` in a method, as `__init__` may).
    pub(crate) fn enum_value_class(&self, class: &str) -> Option<Ty> {
        const VALUE_HOOKS: &[&str] = &["__new__", "_missing_", "_value_", "value"];
        let mro = self.mro(class);
        let mut is_enum = false;
        let mut keeps_bound_values = true;
        for c in mro.iter() {
            self.read(|k| k.note(KeyKind::ClassFact, c));
            match self.class(c) {
                Some(decl) if VALUE_HOOKS.iter().any(|m| decl.members.contains(*m)) => return None,
                Some(decl) => {
                    keeps_bound_values &= decl.dataclass.is_none() && !decl.custom_metaclass;
                }
                None => {
                    keeps_bound_values &= ENUMS.contains(&c.as_str()) || c == "builtins.object";
                }
            }
            is_enum |= ENUMS.contains(&c.as_str());
        }
        if let Some(data_type) = is_enum.then(|| enum_mixin(&mro))? {
            return Some(Ty::inst(data_type));
        }
        let kinds = &self.class(class)?.body_value_kinds;
        let instance = |k: &BuiltinKind| crate::types::Obj {
            class: format!("builtins.{}", k.name()),
            args: Args::None,
            unlocked: false,
            open: false,
            excluded: Default::default(),
        };
        keeps_bound_values
            .then(|| Ty::of_members(kinds.iter().map(instance)))
            .flatten()
    }

    /// Whether every member of the project enumeration `class` is an `int`: it mixes `int` in
    /// (an `IntEnum`, an `IntFlag`, `class Exit(int, Enum)`).
    pub(crate) fn int_enum(&self, class: &str) -> bool {
        let mro = self.mro(class);
        for c in mro.iter() {
            self.read(|k| k.note(KeyKind::ClassFact, c));
        }
        mro.iter().any(|c| ENUMS.contains(&c.as_str())) && enum_mixin(&mro) == Some("builtins.int")
    }

    /// Whether reading `attr` on the class object of the project enumeration `class` gives one
    /// of its members, an instance of `class`: its own body binds the name to a value, not to a
    /// function, a nested class, or a `__dunder__` or `_sunder_` name, which stay what they are.
    pub(crate) fn enum_member(&self, class: &str, attr: &str) -> bool {
        if enum_reserved_name(attr)
            || !(self.class(class)).is_some_and(|decl| decl.members.contains(attr))
        {
            return false;
        }
        let mro = self.mro(class);
        for c in mro.iter() {
            self.read(|k| k.note(KeyKind::ClassFact, c));
        }
        mro.iter().any(|c| ENUMS.contains(&c.as_str()))
            && self.own_method(class, attr).is_none()
            && self.class(&format!("{class}.{attr}")).is_none()
    }

    /// The MRO of `class` as a [`crate::ClassLine`], one copy shared by every site and fact
    /// naming the class. `resolved`: the caller has just resolved a method on `class`, which
    /// read every declaration its MRO depends on, so a line computed before serves; otherwise
    /// the MRO is computed again, which reads them.
    pub(crate) fn lineage(&self, class: &str, resolved: bool) -> crate::SharedLine {
        if resolved
            && let Some(line) = self
                .lines
                .read()
                .unwrap_or_else(PoisonError::into_inner)
                .get(class)
        {
            return Arc::clone(line);
        }
        let mro = self.mro(class);
        let known = self
            .lines
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&mro[0])
            .filter(|line| *line.mro == *mro)
            .cloned();
        if let Some(line) = known {
            return line;
        }
        let line = Arc::new(crate::ClassLine { mro: mro.to_vec() });
        self.lines
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(line.mro[0].clone(), Arc::clone(&line));
        line
    }

    /// What the body of the project class `class` leaves `name` bound to, which a lookup of the
    /// name along an MRO finds there ([`Self::body_binding`]). A name the body binds on every
    /// path to an attribute of a class of the module (`fetch = Client.fetch`) holds the method
    /// the lookup along that class's MRO finds, without following such names again. A class on
    /// the way that binds the attribute to named objects, or whose module stores it on the class
    /// object, or a base outside the project but `object`, `Generic` and `ABC`, leaves it an
    /// object heki does not name, and so does a `classmethod` or a `staticmethod` found there.
    fn own_binding(&self, class: &str, name: &str) -> Own {
        match self.body_binding(class, name) {
            Own::Member(of, attr) => {
                let mro = self.mro(&of);
                let binding = |c: &String| {
                    // A base outside the project may define the attribute.
                    let replaced = match self.class(c) {
                        Some(d) => {
                            d.rebound_attrs.contains(&attr)
                                || (d.named_attrs.get(&attr)).is_some_and(NamedAttr::names_objects)
                        }
                        None => !HOOKLESS_BASES.contains(&c.as_str()),
                    };
                    match replaced {
                        true => Own::Other,
                        false => self.body_binding(c, &attr),
                    }
                };
                // A class defining the attribute on some paths leaves the next one on the others.
                let mut partly = Vec::new();
                let found = mro.iter().map(binding).find_map(|own| match own {
                    Own::Unbound | Own::Declared(_) => None,
                    Own::Partly(k) => {
                        partly.push(k);
                        None
                    }
                    own => Some(own),
                });
                // Reading the attribute where no class binds it raises: the class body never
                // finishes on those paths.
                let last = match found {
                    Some(own) => own.method(),
                    None => partly.pop(),
                };
                // Read from its class, a `classmethod` is a method bound to that class and a
                // `staticmethod` a plain function: neither binds the instances of this class as
                // the method does.
                let rebinds = |k: &FuncKey| {
                    (self.function_decl(k)).is_none_or(|d| !d.is_classmethod && !d.is_staticmethod)
                };
                match last {
                    Some(k) if !rebinds(&k) || !partly.iter().all(rebinds) => Own::Other,
                    Some(k) if partly.is_empty() => Own::Method(k),
                    Some(k) => Own::Methods(partly.into(), k),
                    None => Own::Other,
                }
            }
            own => own,
        }
    }

    /// What the body of the project class `class` binds `name` to. A name it binds on every
    /// path to another method of its own (`flush = close`, [`NamedAttr::body_method`]) holds that
    /// method, and one it binds to an attribute of a class of the module is that class's member
    /// ([`NamedAttr::body_member`]). Otherwise the class's own `def` counts when no binding the
    /// body runs may replace it ([`ClassDecl::may_replace_method`]), on the paths that run it
    /// ([`ClassDecl::defined_on`]), and the body binds nothing when it runs no binding of the
    /// name (one under `if TYPE_CHECKING:` never runs). Named objects
    /// ([`NamedAttr::names_objects`]) are for the class alias lookup ([`Self::class_aliases`]).
    /// Any other binding (an assignment, a binding on some paths, an import) holds an object
    /// heki does not name.
    fn body_binding(&self, class: &str, name: &str) -> Own {
        self.read(|k| k.note(KeyKind::ClassFact, class));
        let def = self.own_method(class, name);
        let (Some(decl), Some((m, _))) = (self.class(class), self.split_module(class)) else {
            return def.map_or(Own::Unbound, Own::Method);
        };
        let named = decl.named_attrs.get(name);
        if let Some(qualname) = named.and_then(|n| n.body_method.as_deref()) {
            return Own::Method(FuncKey {
                module: m.module_name.clone(),
                qualname: qualname.to_owned(),
            });
        }
        if let Some((of, attr)) = named.and_then(|n| n.body_member.as_ref()) {
            return Own::Member(format!("{}.{of}", m.module_name), attr.clone());
        }
        match named.filter(|n| n.names_objects()) {
            // The class alias lookup gives the `def` on the paths that leave it bound.
            Some(n) if n.body_defined => def.map_or(Own::Named, Own::Method),
            Some(_) => Own::Named,
            None if !decl.may_replace_method(name) => match (def, decl.defined_on(name)) {
                (Some(k), DefinedOn::Every) => Own::Method(k),
                (Some(k), DefinedOn::SomePaths) => Own::Partly(k),
                // The `__init__` a decorator generates where the body runs none
                // ([`ClassDecl::init_step`]) is a function heki does not read.
                _ if name == "__init__" && self.decorator_makes_init(class, decl) => Own::Other,
                (Some(k), DefinedOn::NoPath) => Own::Declared(k),
                (None, _) => Own::Unbound,
            },
            None => Own::Other,
        }
    }

    /// Whether a decorator of the project class `class` (`decl`) gives it an `__init__`: a
    /// stdlib or pydantic `@dataclass` with init on, or a `dataclass_transform` decorator that
    /// builds it ([`ClassDecl::init_step`], `ProjectDecls::built`).
    fn decorator_makes_init(&self, class: &str, decl: &ClassDecl) -> bool {
        match decl.init_step.as_deref() {
            Some(InitStep::StdDataclass | InitStep::PydanticDataclass) => true,
            step => step == Some(&InitStep::Open) && self.built.contains_key(class),
        }
    }

    /// The method `name` defined directly in project class `class`.
    fn own_method(&self, class: &str, name: &str) -> Option<FuncKey> {
        let (m, rest) = self.split_module(class)?;
        let member = format!("{rest}.{name}");
        let qualname = match m.definition_path(&member) {
            Cow::Owned(written) => written,
            Cow::Borrowed(_) => member,
        };
        m.functions.contains_key(&qualname).then(|| FuncKey {
            module: m.module_name.clone(),
            qualname,
        })
    }

    pub(crate) fn function_calls_items(&self, key: &FuncKey) -> &[CalledItem] {
        self.module(&key.module)
            .map_or(&[], |m| m.calls_items(&key.qualname))
    }

    pub fn function_decl(&self, key: &FuncKey) -> Option<&FunctionDecl> {
        self.module(&key.module)?
            .functions
            .get(&key.qualname)
            .map(Box::as_ref)
    }

    /// [`SparseDecls::default_globals`] of the function `key`: the parameters whose default is a
    /// bare name of a global of its module, with that name.
    pub(crate) fn default_globals(&self, key: &FuncKey) -> &[(u8, Box<str>)] {
        let all = (self.module(&key.module))
            .and_then(|m| m.sparse.as_deref())
            .map_or(&[][..], |s| &s.default_globals);
        all.binary_search_by(|d| (*d.qualname).cmp(key.qualname.as_str()))
            .map_or(&[], |i| &all[i].params)
    }

    /// Whether the signature of the function `key` returns the type of its one parameter
    /// ([`SparseDecls::identity_typed`]): heki reads a call of it as passing on its argument.
    pub fn identity_typed(&self, key: &FuncKey) -> bool {
        (self.module(&key.module))
            .and_then(|m| m.sparse.as_deref())
            .is_some_and(|s| {
                (s.identity_typed
                    .binary_search(&key.qualname.as_str().into()))
                .is_ok()
            })
    }

    /// What the attribute `attr` of the instance `obj` holds when the class annotates it with a
    /// type parameter (`obj: T` in `class Site(Generic[T])`) and the instance's annotation gives
    /// the argument at its position (`Site[Schema]`, [`Args::TypeArgs`]).
    pub(crate) fn type_argument(&self, obj: &crate::types::Obj, attr: &str) -> Option<Ty> {
        let Args::TypeArgs(args) = &obj.args else {
            return None;
        };
        let decl = self.class(&obj.class)?;
        let (_, at) = decl.param_attrs.iter().find(|(a, _)| &**a == attr)?;
        match args.get(usize::from(*at))? {
            Elem::Of(t) => Some(t.clone()),
            Elem::Empty | Elem::Unknown => None,
        }
    }

    /// The declared type of reading `attr` on an instance of `class`, from the first class along
    /// the MRO (past `class` itself with `skip_self`, for `super()`) that declares it: the
    /// return annotation of a property getter (with or without a setter; another function of a
    /// name some project property has gives none), or the Priority 3 attribute type. Overriding
    /// subclasses do not count for an annotation, as for a type checker; an inferred type joins
    /// what the project's code stores into the instances of every class whose code may store
    /// into the instance ([`Self::stored_attr_type`]). A bare container annotation (`list`)
    /// gives its class only: with the items of that join where `__init__` or `__post_init__`
    /// establishes the attribute and the join is an instance of the class. An attribute only
    /// other methods store (`setUp`, `connect`) has the same join where a read before they run
    /// finds nothing ([`Self::found_before_stores`]). The getter's module is a declaration read
    /// like any other (`KeyKind::Module`).
    pub(crate) fn member_type(&self, class: &str, attr: &str, skip_self: bool) -> Option<Ty> {
        self.read(|k| k.note(KeyKind::PropertyName, attr));
        let property = self.property_names.contains(attr);
        for c in self.mro(class).iter().skip(usize::from(skip_self)) {
            if property && let Some(key) = self.own_method(c, attr) {
                return self.function_decl(&key)?.property_type.clone();
            }
            let Some(decl) = self.class(c) else {
                continue;
            };
            let store = || self.attr_store(c, decl, attr);
            let established = || matches!(store(), Some(AttrStore::Established(_)));
            if let Some(t) = decl.attr_types.get(attr) {
                if !t.is_bare_container() {
                    return Some(t.clone());
                }
                let stored = established().then(|| self.stored_attr_type(class, attr));
                return Some(t.holding_stored(stored.flatten()));
            }
            let typed = match store() {
                Some(AttrStore::Established(_)) => true,
                Some(AttrStore::Of(_)) => !self.found_before_stores(class, attr),
                Some(AttrStore::Open) | None => false,
            };
            if typed {
                return self.stored_attr_type(class, attr);
            }
        }
        None
    }

    /// The join of what the project's code stores in `attr` of the instances of the classes
    /// whose code may store into an instance of `class` ([`Self::instance_family`],
    /// [`Self::join_family`]). The answer is kept for the life of the indexes, as
    /// [`Self::class_str_constant`]'s.
    fn stored_attr_type(&self, class: &str, attr: &str) -> Option<Ty> {
        let class = self.canonical(class);
        let key = (class.clone(), attr.to_owned());
        self.kept(&self.attr_joins, key, || {
            let family = self.instance_family(&class);
            self.join_family(&family, attr)
        })
    }

    /// The classes whose code may store into an instance of the project class `class`:
    /// `class`, its project subclasses, and the project classes along their MROs, sorted. One
    /// walk visits each class at most twice, as an instance's class and as a base, however many
    /// subclasses share its bases.
    pub(crate) fn instance_family(&self, class: &str) -> Vec<String> {
        let budget = Budget::unmetered("heki_effect::resolver::ProjectDecls::instance_family");
        let mut names = vec![self.canonical(class)];
        let mut ids: FxHashMap<String, usize> = FxHashMap::default();
        ids.insert(names[0].clone(), 0);
        let mut found: FxHashSet<usize> = FxHashSet::default();
        // A node is a class and whether an instance may be of it (`class` and its subclasses,
        // whose own subclasses may be too) or it is only a base of one.
        let next = |(id, instance): (usize, bool), out: &mut Vec<(usize, bool)>| {
            let class = names[id].as_str();
            let mut next: Vec<(String, bool)> = Vec::new();
            if instance {
                let subclasses = self.direct_subclasses(class, Asker::Tests).iter();
                next.extend(subclasses.map(|c| (c.clone(), true)));
            }
            if let Some(decl) = self.class(class) {
                next.extend(decl.bases.iter().map(|b| (self.canonical(b), false)));
            }
            for (c, instance) in next {
                let id = *ids.entry(c).or_insert_with_key(|c| {
                    names.push(c.clone());
                    names.len() - 1
                });
                out.push((id, instance));
            }
        };
        // Unmetered: the walk ends, visiting every class of the family.
        let _ = reach(&budget, [(0, true)], next, |(id, _)| {
            found.insert(id);
            Visit::<()>::Expand
        });
        let mut family: Vec<String> = found
            .into_iter()
            .map(|id| names[id].clone())
            .filter(|c| self.is_project_class(c))
            .collect();
        family.sort_unstable();
        family
    }

    /// The declared value of the property `attr` when the definition of `attr` that an instance
    /// of `class` finds first along the MRO (past `class` itself with `skip_self`) is a
    /// property's getter, with or without a setter: its return annotation, `Some(None)` without
    /// one. Overriding subclasses do not count, as for a type checker.
    pub(crate) fn declared_property(
        &self,
        class: &str,
        attr: &str,
        skip_self: bool,
    ) -> Option<Option<&Ty>> {
        self.read(|k| k.note(KeyKind::PropertyName, attr));
        if !self.property_names.contains(attr) {
            return None;
        }
        let decl = self.function_decl(&self.mro_definition(class, attr, skip_self)?)?;
        decl.reads_as_property()
            .then_some(decl.property_type.as_ref())
    }

    /// Whether `class.__new__` (found past `class` itself with `skip_self`, as for `super()`)
    /// is `object.__new__`: no class of the MRO defines `__new__`, and no base outside the
    /// project but `object` may ([`Self::inherited_external`]).
    pub(crate) fn new_is_object_new(
        &self,
        class: &str,
        skip_self: bool,
        kb: &EffectiveEcosystemKb,
    ) -> bool {
        self.first_lookup(class, "__new__", skip_self, Chase::Reexports)
            .unbound()
            && matches!(
                self.inherited_external(&self.mro(class), "__new__", skip_self, kb),
                Inherited::External(symbol) if symbol == "builtins.object.__new__"
            )
    }

    /// The definition of method `name` a call on an instance of `class` finds first along the
    /// MRO (past `class` itself with `skip_self`): what a type checker takes the call's type
    /// from, whatever subclasses override it with.
    pub(crate) fn mro_definition(
        &self,
        class: &str,
        name: &str,
        skip_self: bool,
    ) -> Option<FuncKey> {
        self.first_definition(class, name, skip_self, Chase::Reexports)
    }

    /// The first project definition of `name` along the MRO of `class` with the bases chased
    /// as `how` says, past `class` itself with `skip_self` ([`Self::first_lookup`]): a candidate
    /// of the lookup, also past a binding heki does not name, or before every candidate the
    /// `def` only type checkers see, whose declaration types the call.
    fn first_definition(
        &self,
        class: &str,
        name: &str,
        skip_self: bool,
        how: Chase,
    ) -> Option<FuncKey> {
        let lookup = self.first_lookup(class, name, skip_self, how);
        (lookup.declared.clone()).or_else(|| lookup.candidates().next().cloned())
    }

    /// Whether a class along the MRO of `class` (past it with `skip_self`) binding `name` binds
    /// a `def` of it on some paths only, or the first binding it on every path binds it to an
    /// object the lookup of a `def` does not name ([`Self::first_lookup`]), named objects
    /// ([`Self::class_aliases`]) counted with `named`: a call may then run another object than
    /// the definition found.
    pub(crate) fn binds_unnamed(
        &self,
        class: &str,
        name: &str,
        skip_self: bool,
        named: bool,
    ) -> bool {
        let lookup = self.first_lookup(class, name, skip_self, Chase::Reexports);
        !lookup.partly.is_empty()
            || match lookup.own {
                Own::Named => named,
                own => matches!(own, Own::Member(..) | Own::Other),
            }
    }

    /// The lookup of `name` along the MRO of `class` with the bases chased as `how` says, past
    /// `class` itself with `skip_self` ([`Self::first_binding`]). The answer is kept as the MRO is
    /// ([`Self::forget_class_reads`]): the call sites of a method a class takes from far up a
    /// long chain of bases walk the chain once.
    fn first_lookup(&self, class: &str, name: &str, skip_self: bool, how: Chase) -> Lookup {
        let key = (how, self.canonical(class), name.to_owned(), skip_self);
        self.kept(&self.first_definitions, key, || {
            let budget = Budget::unmetered(FIRST_DEFINITION_OWNER);
            // Unmetered: one step per class of the MRO, once per class and name.
            let mro = self.mro_with(class, how);
            let classes = mro.iter().skip(usize::from(skip_self));
            self.first_binding(classes.inspect(|_| _ = budget.take(1)), name)
        })
    }

    /// The lookup of `name` along `classes` (an MRO, or the part of one after a class): the
    /// bindings of the classes up to the first whose body binds it on every path
    /// ([`Self::own_binding`]).
    fn first_binding<'c>(
        &self,
        mut classes: impl Iterator<Item = &'c String>,
        name: &str,
    ) -> Lookup {
        let mut partly = Vec::new();
        let mut declared = None;
        while let Some(c) = classes.next() {
            let own = match self.own_binding(c, name) {
                Own::Unbound => continue,
                Own::Declared(k) => {
                    declared = declared.or(partly.is_empty().then_some(k));
                    continue;
                }
                Own::Partly(k) => {
                    partly.push(k);
                    continue;
                }
                Own::Methods(some, k) => {
                    partly.extend(some);
                    Own::Method(k)
                }
                own => own,
            };
            let first = match &own {
                Own::Method(k) => Some(k.clone()),
                _ => std::iter::once(c)
                    .chain(classes)
                    .find_map(|c| self.own_method(c, name)),
            };
            return Lookup {
                declared,
                partly: partly.into(),
                own,
                first,
            };
        }
        Lookup {
            declared,
            partly: partly.into(),
            own: Own::Unbound,
            first: None,
        }
    }

    /// The type a declaration names (an annotation, or a type stored in the declarations), with
    /// every class named canonically (re-exports chased): `None` when it names a module, or a name
    /// of a project module that is no class and names no type (a constant, an unbounded
    /// `TypeVar`); an item of such a type is unknown. A project name that names a type (a type
    /// alias, a bound `TypeVar`: [`ModuleDecls::type_names`]) is that type, also as a member of a
    /// union, and inside `type[...]` ([`Self::class_named`]). A name below a module heki does not
    /// see (a compiled submodule of a project package) stays as it is. A class object (`type[C]`)
    /// is [`Self::class_object`].
    pub(crate) fn declared_ty(&self, ty: &Ty) -> Option<Ty> {
        self.declared_ty_with(ty, true)
    }

    /// [`Self::declared_ty`]; with `names`, a project name an import names is the type it names
    /// ([`ModuleDecls::type_names`]), whose own names are taken as they are.
    pub(crate) fn declared_ty_with(&self, ty: &Ty, names: bool) -> Option<Ty> {
        if let Ty::Class(class) = ty {
            return self.class_object(&self.class_named(class, names)?);
        }
        let named = |o: &crate::types::Obj| self.type_name(&o.class).filter(|_| names);
        let canonical = |o: &crate::types::Obj| {
            let class = self.declared_class(&o.class);
            if let Some((m, rest)) = self.split_module(&class)
                && !rest.contains('.')
                && !m.classes.contains_key(rest)
            {
                return None;
            }
            let args = match &o.args {
                // A result of a type an import names that may also be `None`.
                Args::Returns(r) if r.obj().is_some_and(|r| self.nullable_type_name(&r.class)) => {
                    Args::None
                }
                // Arguments of a project class no attribute of which a type parameter types; a
                // library class keeps them for what its stubs type with its parameters
                // (`re.Match[str]`: `group()` gives a `str`, `crate::stub_types`).
                Args::TypeArgs(_)
                    if self
                        .class(&class)
                        .is_some_and(|decl| decl.param_attrs.is_empty()) =>
                {
                    Args::None
                }
                args => args.map_elems(|t| self.declared_ty_with(t, names)),
            };
            Some(crate::types::Obj {
                class,
                args,
                unlocked: o.unlocked,
                open: o.open,
                excluded: Default::default(),
            })
        };
        let members = ty.members();
        if let [o] = members
            && let Some(t) = named(o)
        {
            return self.declared_ty_with(t, false);
        }
        if !members.iter().any(|o| named(o).is_some()) {
            return ty.map_members(canonical);
        }
        // A union naming a type among its members (`Operation | Extra`): the instances each member
        // is.
        let mut objs = Vec::new();
        for o in members {
            match named(o) {
                Some(t) => {
                    let t = self.declared_ty_with(t, false)?;
                    if t.members().is_empty() {
                        return None;
                    }
                    objs.extend(t.members().iter().cloned());
                }
                None => objs.push(canonical(o)?),
            }
        }
        Ty::of_declared(objs)
    }

    /// The type the project name `fqn` names ([`ModuleDecls::type_names`]): that of the first
    /// name along its re-exports and module aliases ([`Self::object_named`]) that names one. An
    /// alias that is also a module alias of a class (`Names = frozenset[str]` binds the class
    /// `frozenset`) names the type with its arguments.
    fn type_name(&self, fqn: &str) -> Option<&Ty> {
        let named = self.named_through(fqn, Chase::Types);
        let (m, rest) = self.split_module(&named)?;
        m.type_names.get(rest)
    }

    /// Whether the type the project name `fqn` names ([`Self::type_name`]) may also be `None`
    /// ([`ModuleDecls::nullable_type_names`]).
    fn nullable_type_name(&self, fqn: &str) -> bool {
        let named = self.named_through(fqn, Chase::Types);
        self.split_module(&named)
            .is_some_and(|(m, rest)| m.nullable_type_names.contains(rest))
    }

    /// Whether the project name `fqn` names a type through `Annotated[...]` metadata a validator
    /// may cap a list with ([`ModuleDecls::metadata_type_names`]).
    fn metadata_type_name(&self, fqn: &str) -> bool {
        let named = self.named_through(fqn, Chase::Types);
        self.split_module(&named)
            .is_some_and(|(m, rest)| m.metadata_type_names.contains(rest))
    }

    /// The canonical class of the class object type `type[C]` ([`Ty::Class`]) for the name `C`
    /// (`class`): the class `C` names through re-exports and module aliases, or with `names`, the
    /// one class of the type `C` names ([`Self::type_name`]: `type Kind = Model`, a type variable
    /// bound to `Model`); `None` when that type is no instance of one class (a union).
    fn class_named(&self, class: &str, names: bool) -> Option<String> {
        match self.type_name(class).filter(|_| names) {
            Some(t) => Some(self.declared_class(&t.obj()?.class)),
            None => Some(self.declared_class(class)),
        }
    }

    /// The type of a class object that is the canonical class `class` or one of its subclasses
    /// ([`Ty::Class`]), as `cls` in a class method is: unknown for a protocol, whose
    /// implementations need not be its subclasses, and for a class outside the project.
    pub(crate) fn class_object(&self, class: &str) -> Option<Ty> {
        (self.is_project_class(class) && self.protocol(class).is_none())
            .then(|| Ty::Class(class.to_owned()))
    }

    /// The project protocol a class object type names (`type[P]` of an annotation), whose
    /// class [`Self::class_object`] leaves unknown: the contracts still judge an access through
    /// it by the protocol (`allowed-protocols`).
    pub(crate) fn protocol_class(&self, ty: &Ty) -> Option<String> {
        let Ty::Class(class) = ty else {
            return None;
        };
        let class = self.class_named(class, true)?;
        self.protocol(&class).is_some().then_some(class)
    }

    /// Whether the inferred type `t` is narrower than the declared `declared`, so that a value
    /// keeps it: anything for a declaration of `Any` / `object`, an instance of a class that
    /// specializes the declared one ([`Self::specializes`]: `x: Base = Sub()`, `cur:
    /// sqlite3.Cursor = conn.execute(...)` on a file) or of the declared class with known
    /// fields ([`Args::Fields`]: `spec: Spec = Spec(run=f)`), and for a declared class object, a
    /// class named exactly or the class object of a subclass (`kind: type[Base] = Base`, `=
    /// Sub`, `= type(sub)`).
    pub(crate) fn narrower(&self, t: &Ty, declared: &Ty, kb: &EffectiveEcosystemKb) -> bool {
        if let Ty::Class(d) = declared {
            return match t {
                Ty::Ref(c) => c == d || self.is_subclass(c, d),
                Ty::Class(c) => c != d && self.is_subclass(c, d),
                _ => false,
            };
        }
        declared.obj().is_some_and(|d| {
            of_any_class(&d.class)
                || (is_any_callable(&d.class) && t.obj().is_none())
                || t.obj().is_some_and(|i| {
                    self.specializes(&i.class, &d.class, kb)
                        // An instance of the class whose fields hold known objects.
                        || i.class == d.class
                            && matches!(i.args, Args::Fields(_))
                            && matches!(d.args, Args::None)
                })
        })
    }

    /// Whether every instance of `class` is an instance of `base` that says more than `base`
    /// does: `class` is a project subclass of it, or a catalog class with the methods of the
    /// library class `base` ([`EffectiveEcosystemKb::api_class`]: `sqlite3.connect(file)`, a
    /// `sqlite3.Connection` on a file).
    pub(crate) fn specializes(&self, class: &str, base: &str, kb: &EffectiveEcosystemKb) -> bool {
        class != base && (self.is_subclass(class, base) || kb.api_class(class) == Some(base))
    }

    /// The declared type `declared` with what the inferred `t` says beyond it: `t` when it is
    /// narrower ([`Self::narrower`]); for an instance of the declared container class, each
    /// item slot of `t` that is narrower than the declared one or that the declaration leaves
    /// unknown (`dict[str, Callable]` declared, a display of functions stored); else
    /// `declared`.
    pub(crate) fn refine(&self, t: &Ty, declared: &Ty, kb: &EffectiveEcosystemKb) -> Ty {
        if self.narrower(t, declared, kb) {
            return t.clone();
        }
        let (Some(i), Some(d)) = (t.obj(), declared.obj()) else {
            return declared.clone();
        };
        // A mapping stored where a read-only `Mapping` is declared is the declared class, with
        // the items the store says.
        let read_only_view = matches!(
            d.class.as_str(),
            "typing.Mapping" | "collections.abc.Mapping"
        ) && (matches!(
            crate::types::generic(&i.class),
            Some(crate::types::Generic::Map)
        ) || i.class == "types.MappingProxyType");
        if i.class != d.class && !read_only_view {
            return declared.clone();
        }
        let slot = |a: &Elem, b: &Elem| match (a, b) {
            (Elem::Of(x), Elem::Of(y)) if self.narrower(x, y, kb) => a.clone(),
            (Elem::Of(_), Elem::Unknown) => a.clone(),
            _ => b.clone(),
        };
        let args = match (&i.args, &d.args) {
            (Args::Items(a), Args::Items(b)) => Args::Items(Box::new(slot(a, b))),
            // A display of known length declared as a tuple of any length.
            (Args::Tuple(_), Args::Items(b)) => Args::Items(Box::new(slot(&i.args.item(), b))),
            (Args::Map(ka, va), Args::Map(kb, vb)) => {
                Args::Map(Box::new(slot(ka, kb)), Box::new(slot(va, vb)))
            }
            (a, Args::None) => a.clone(),
            (_, b) => b.clone(),
        };
        Ty::container(&d.class, args)
    }

    /// The project functions `name` names on an instance of the canonical project class
    /// `class`: the definitions the lookup along the MRO may find (past `class` itself with
    /// `skip_self`, for `super()`, [`Self::first_lookup`]) and, with `subclasses`, those of the
    /// project subclasses whose instances the code it names may hold: past `class`, the
    /// definitions their MROs find after it before any base outside the project
    /// ([`Self::super_lookups`]), else the definitions of every overriding one (Priority 4 CHA,
    /// [`Self::overriding_definitions`]), each one kept when `keep` accepts it (sorted,
    /// deduplicated).
    fn definitions(
        &self,
        class: &str,
        name: &str,
        skip_self: bool,
        subclasses: Option<Asker>,
        keep: impl Fn(&FuncKey) -> bool,
    ) -> Vec<FuncKey> {
        let subclasses = subclasses.map(|asker| (asker, Excluded::NONE));
        self.definitions_along(Chase::Reexports, class, name, skip_self, subclasses, keep)
    }

    /// [`Self::definitions`] along the MRO of `class` with the bases chased as `how` says.
    fn definitions_along(
        &self,
        how: Chase,
        class: &str,
        name: &str,
        skip_self: bool,
        subclasses: Option<(Asker, &Excluded)>,
        keep: impl Fn(&FuncKey) -> bool,
    ) -> Vec<FuncKey> {
        let lookup = self.first_lookup(class, name, skip_self, how);
        let mut found: Vec<FuncKey> = lookup.candidates().filter(|k| keep(k)).cloned().collect();
        if let Some((asker, _)) = subclasses.filter(|_| skip_self) {
            // A base outside the project the lookup passes may define the name first.
            let past = self.super_lookups(class, name, how, asker);
            let plain = past.iter().filter(|s| s.passed.is_empty());
            let lookups = plain.filter_map(|s| s.lookup.as_ref());
            let candidates = lookups.flat_map(Lookup::candidates).filter(|k| keep(k));
            found.extend(candidates.cloned());
        } else if let Some((asker, excluded)) = subclasses {
            let overriding = self.overriding_definitions(class, name, asker);
            // A subclass of a class ruled out is ruled out too ([`Self::rules_out`]). The walk
            // is shared by every exclusion, which only filters its answer.
            let kept = (overriding.iter())
                .filter(|(definer, k)| !self.rules_out(excluded, definer) && keep(k));
            found.extend(kept.map(|(_, k)| k.clone()));
        }
        found.sort();
        found.dedup();
        found
    }

    /// The definitions of `name` in the project subclasses of the canonical class `class` that
    /// the code `asker` names may hold ([`Self::direct_subclasses`]), each once with the class
    /// that defines it. The answer is kept for the life of the indexes, as
    /// [`Self::class_str_constant`]'s: the call sites of a method of a class with many subclasses
    /// walk them once, whatever classes each call site rules out.
    fn overriding_definitions(&self, class: &str, name: &str, asker: Asker) -> Overriding {
        let key = (class.to_owned(), name.to_owned(), asker);
        self.kept(&self.overriding, key, || {
            let budget = Budget::unmetered(DEFINITIONS_OWNER);
            let mut found = Vec::new();
            // Unmetered: the walk ends, visiting every subclass once.
            let _ = reach(
                &budget,
                [class],
                |c, out| out.extend(self.direct_subclasses(c, asker).iter().map(String::as_str)),
                |c| {
                    // A binding heki does not name leaves the class's own `def` a candidate, a
                    // `def` that never runs none.
                    let own = if c == class {
                        Own::Unbound
                    } else {
                        self.own_binding(c, name)
                    };
                    let at = |k| (c.to_owned(), k);
                    match own {
                        Own::Unbound | Own::Declared(_) => {}
                        Own::Methods(some, k) => found.extend(some.into_iter().chain([k]).map(at)),
                        own => {
                            found.extend(own.method().or_else(|| self.own_method(c, name)).map(at))
                        }
                    }
                    Visit::<()>::Expand
                },
            );
            found.into()
        })
    }

    /// Whether the project class `class` is one `excluded` rules out, or derives from one.
    pub(crate) fn rules_out(&self, excluded: &Excluded, class: &str) -> bool {
        (excluded.ruled_out().iter()).any(|x| class == x || self.is_subclass(class, x))
    }

    /// The canonical project class `class` and its project subclasses whose instances the code
    /// `asker` names may hold that are instances of the project class `k` too, each without a
    /// base of them that is: of a protocol `k`, the classes deriving from one implementing it
    /// ([`Self::protocol_implementers`]; `None` when heki cannot list those), else the classes
    /// deriving from `k`. The walk down a path ends at the first such class, whose subclasses a
    /// call on its instances reaches (R2). The answer is kept for the life of the indexes, as
    /// [`Self::overriding_definitions`]'s: the tests of `k` on values of `class` walk the
    /// subclasses once, whatever each rules out. Filtering the answer by [`Self::rules_out`]
    /// leaves what pruning the walk would: a class deriving from one ruled out is ruled out.
    pub(crate) fn first_subclasses_of_both(
        &self,
        class: &str,
        k: &str,
        asker: Asker,
    ) -> FirstOfBoth {
        let key = (class.to_owned(), k.to_owned(), asker);
        self.kept(&self.first_of_both, key, || {
            let roots = if self.is_protocol(k) {
                Some(self.protocol_implementers(k, asker)?)
            } else {
                None
            };
            let accepts = |c: &str| match roots {
                Some(roots) => roots.iter().any(|r| self.derives_from(c, r)),
                None => self.derives_from(c, k),
            };
            Some(self.first_subclasses_where(class, asker, accepts).into())
        })
    }

    /// [`Self::first_subclasses_of_both`] of the classes `accepts` takes, sorted.
    fn first_subclasses_where(
        &self,
        class: &str,
        asker: Asker,
        accepts: impl Fn(&str) -> bool,
    ) -> Vec<String> {
        let budget = Budget::unmetered(INTERSECTION_OWNER);
        let mut found: Vec<String> = Vec::new();
        // Unmetered: the walk ends, visiting every subclass once.
        let _ = reach(
            &budget,
            [class],
            |c, out| out.extend(self.direct_subclasses(c, asker).iter().map(String::as_str)),
            |c| {
                if accepts(c) {
                    found.push(c.to_owned());
                    Visit::<()>::Prune
                } else {
                    Visit::Expand
                }
            },
        );
        // A class with two project bases is reached on two paths: one may pass a class taken.
        // Its MRO names the classes taken above it: a lookup per base, not a test per pair.
        let taken: FxHashSet<&str> = found.iter().map(String::as_str).collect();
        let under_another =
            |c: &String| (self.mro(c).iter().skip(1)).any(|b| taken.contains(b.as_str()));
        let mut first: Vec<String> = found
            .iter()
            .filter(|c| !under_another(c))
            .cloned()
            .collect();
        first.sort();
        first
    }

    /// Whether heki knows that `base`, a class outside the project along the MRO of a project
    /// class, declares `name` ([`library_declares`]): a `super()` call reaching `base` runs that
    /// definition, not a project one after it (`super().clear()` in `Mixin` of
    /// `Child(Mixin, dict, Base)` runs `dict.clear`). A member `object` declares is not taken for
    /// one: `object` comes last along every MRO, while the stubs find it along the base's own.
    pub fn external_declares(&self, base: &str, name: &str, kb: &EffectiveEcosystemKb) -> bool {
        !is_unknown_base(base)
            && library_declares(kb, base, name)
            && !library_declares(kb, "builtins.object", name)
    }

    /// Where a project class with the MRO `mro` takes `name` from, past the class itself with
    /// `skip_self`, when no project class of the MRO defines it: the first base outside the
    /// project that heki knows defines it ([`external_defines`]), else a base heki knows
    /// nothing of may, else none does. A `typing` base with a builtin in its place
    /// ([`runtime_builtin`]) is followed by that builtin: a `TypedDict` base gives an instance
    /// nothing of its own, a `NamedTuple` base what the catalog lists of it. Every class takes
    /// `__new__` from `object` when no base outside the project but builtin types may define it,
    /// and a base that defines none ([`defines_no_new`]) passes it on.
    fn inherited_external(
        &self,
        mro: &[String],
        name: &str,
        skip_self: bool,
        kb: &EffectiveEcosystemKb,
    ) -> Inherited {
        for c in mro.iter().skip(usize::from(skip_self)) {
            if self.is_project_class(c) || (name == "__new__" && defines_no_new(c)) {
                continue;
            }
            let builtin = runtime_builtin(c);
            let own = (!TYPED_DICT_BASES.contains(&c.as_str())).then_some(c.as_str());
            for c in own.into_iter().chain(builtin) {
                // An unknown base names no symbol, special methods included.
                if !is_unknown_base(c)
                    && (external_defines(kb, c, name)
                        || self.container_stub_member(mro, c, name, kb))
                {
                    return Inherited::External(format!("{c}.{name}"));
                }
                // A base heki knows nothing of may define it, before any later base that does.
                // `collections.namedtuple` adds only special names and the catalogued members.
                if !c.starts_with("builtins.") && builtin.is_none() {
                    return Inherited::Unknown;
                }
            }
        }
        match name {
            "__new__" => Inherited::External("builtins.object.__new__".to_owned()),
            _ => Inherited::Absent,
        }
    }

    /// Whether `base`, a standard-library class deriving from a builtin container
    /// ([`FamilyLevel::Builtin`] of [`ContainerFamily`]: `OrderedDict`, `defaultdict`,
    /// `Counter`), defines `name` for the project class with the MRO `mro` by its stubs: they
    /// declare the member on it or along its MRO (`OrderedDict.move_to_end`), and no class an
    /// instance may be ([`Self::value_classes`]) binds a member the stubs declare there or a
    /// name starting with an underscore, in its body or after it. A member resolved from the
    /// stubs carries no effects, so it stands only for code that runs no project
    /// code: such a class calls the instance's own methods where the stubs declare them, and
    /// its special methods and private helpers (`__missing__`, `StackSummary._should_show_carets`),
    /// which the stubs may leave out and an override would replace. Another
    /// library base may call any method of the instance (`Thread.start` runs `run`,
    /// `NodeVisitor.visit` a `visit_*` method by its computed name); a bundled library's stubs
    /// do not count.
    fn container_stub_member(
        &self,
        mro: &[String],
        base: &str,
        name: &str,
        kb: &EffectiveEcosystemKb,
    ) -> bool {
        let stubs = kb.stubs();
        let derives_from_builtin =
            ContainerFamily::of(base).is_some_and(|f| FamilyLevel::Builtin.admits(f.role));
        if !derives_from_builtin || stubs.source(base).is_some() || !stubs.declares(base, name) {
            return false;
        }
        let overrides = |c: &String| {
            self.read(|k| k.note(KeyKind::ClassFact, c));
            self.class(c).is_none_or(|d| {
                (d.members.iter().chain(&d.rebound_attrs))
                    .any(|m| m.starts_with('_') || stubs.declares(base, m))
            })
        };
        mro.first().is_some_and(|class| {
            !(self.value_classes(class).iter().any(overrides) || self.private_bound_on_classes())
        })
    }

    /// The class the catalog gives reading `attr` on an instance of `class`
    /// (`heki_kb::AttributeType`, R3): the row of the class outside the project that each class
    /// the value may be under R2 (`class` and every project subclass) finds first along its MRO,
    /// the same row for all of them. `None` when a project class on the way binds the name (its
    /// own declaration types the read, or nothing does), a base heki knows nothing of or a
    /// library class without the row comes first (it may define the name), a class along the
    /// MRO of one the value may be defines `__getattribute__` or has a metaclass heki does not
    /// know, or there are more than [`DISPATCH_CLASS_LIMIT`] classes.
    ///
    /// The answer is kept per class and name for the life of the indexes, so the reads of a
    /// catalogued name on instances of one class walk its subclasses once; the catalog is the
    /// project's, fixed while the indexes are (a change of the configuration loads the project
    /// again).
    pub(crate) fn catalog_attribute(
        &self,
        class: &str,
        attr: &str,
        kb: &EffectiveEcosystemKb,
    ) -> Option<String> {
        // No row of the name: the read depends on no declaration.
        if !kb.types_attribute_named(attr) {
            return None;
        }
        let class = self.canonical(class);
        self.catalog_attributes
            .ask(self, (class.clone(), attr.to_owned()), || {
                self.find_catalog_attribute(&class, attr, kb)
                    .map(str::to_owned)
            })
    }

    /// The class of what reading `attr` on the class object of the project class `class` gives
    /// (with `subclasses`, on one of its project subclasses too: `cls`, `type(self)`), from the
    /// `[[class_attributes]]` rows of the first base outside the project along each class's MRO
    /// (`heki_kb::ClassAttribute`, R3): where the first class along the MRO binding `attr` binds
    /// it in its body to a call of a class deriving from a row's `type`
    /// (`objects = StreamManager()`), that class; where none binds it, the `type` of the row of
    /// `attr`, unless a class body along the MRO may bind an instance of a row's `type` under
    /// another name ([`Self::may_bind_instance_of`]: the base then gives no such attribute).
    /// `None` when a class on the way binds the name otherwise or stores it outside its body,
    /// in its module or another ([`Self::lookup_rebound`]), has a metaclass heki does not know,
    /// a project class follows the base, or no row applies.
    ///
    /// The answer is kept per class, name and asker (the code of the read, [`Asker`]) for the
    /// life of the indexes, as [`Self::catalog_attribute`]'s.
    pub(crate) fn class_object_attribute(
        &self,
        class: &str,
        attr: &str,
        subclasses: bool,
        kb: &EffectiveEcosystemKb,
        asker: Asker,
    ) -> Option<String> {
        let class = self.canonical(class);
        if !self.is_project_class(&class) {
            return None;
        }
        let mro = self.mro(&class);
        let base = mro.iter().find(|c| !self.is_project_class(c))?;
        kb.class_attributes_of(base).next()?;
        self.class_object_attributes.ask(
            self,
            (class.clone(), attr.to_owned(), subclasses, asker),
            || {
                let along = |mro: &[String]| self.class_row_along(mro, attr, kb, asker);
                match subclasses {
                    true => self
                        .row_of_every_value(&class, asker, along)
                        .map(str::to_owned),
                    false => along(&mro).map(str::to_owned),
                }
            },
        )
    }

    /// [`Self::class_object_attribute`] along the MRO `mro` of one class.
    fn class_row_along<'s>(
        &'s self,
        mro: &[String],
        attr: &str,
        kb: &'s EffectiveEcosystemKb,
        asker: Asker,
    ) -> Option<&'s str> {
        let at = mro.iter().position(|c| !self.is_project_class(c))?;
        let base = &mro[at];
        // A store of the name on a class along the MRO, in any module, replaces the manager.
        if mro[at..].iter().any(|c| self.is_project_class(c))
            || self.lookup_rebound(mro, attr, asker)
        {
            return None;
        }
        let kept: Vec<&str> = kb
            .class_attributes_of(base)
            .map(|r| r.class.as_str())
            .collect();
        let mut may_bind = false;
        for c in &mro[..at] {
            self.read(|k| k.note(KeyKind::ClassFact, c));
            let d = self.class(c)?;
            if d.custom_metaclass {
                return None;
            }
            if d.members.contains(attr) {
                let callee = d.named_attrs.get(attr)?.body_call.as_deref()?;
                return (kept.iter().any(|t| self.derives_from(callee, t))).then_some(callee);
            }
            may_bind |= self.may_bind_instance_of(c, d, &kept);
        }
        if may_bind {
            return None;
        }
        (kb.class_attributes_of(base))
            .find(|r| r.attribute == attr)
            .map(|r| r.class.as_str())
    }

    /// Whether the body of the project class `class` (`decl`) may bind a name to an instance of
    /// one of the library classes `kept` or of a subclass: to a call of one of them or of a
    /// project class deriving from one, to what a call of a project function or method returns
    /// (`QuerySet.as_manager()`), or to a value heki cannot name. Methods, properties, nested
    /// classes, and calls of other library names (fields) bind none.
    fn may_bind_instance_of(&self, class: &str, decl: &ClassDecl, kept: &[&str]) -> bool {
        let bound = decl
            .code_attrs
            .iter()
            .filter(|name| decl.members.contains(*name));
        bound.into_iter().any(|name| {
            match decl
                .named_attrs
                .get(name)
                .and_then(|n| n.body_call.as_deref())
            {
                Some(callee) => {
                    let callee = self.canonical(callee);
                    match self.symbol(&callee) {
                        Symbol::Class(_) | Symbol::External => {
                            kept.iter().any(|t| self.derives_from(&callee, t))
                        }
                        _ => true,
                    }
                }
                None => {
                    !decl.properties.contains(name)
                        && self.own_method(class, name).is_none()
                        && self.class(&format!("{class}.{name}")).is_none()
                }
            }
        })
    }

    /// [`Self::catalog_attribute`] of the canonical `class`, decided
    /// ([`Self::row_of_every_value`]).
    fn find_catalog_attribute<'k>(
        &self,
        class: &str,
        attr: &str,
        kb: &'k EffectiveEcosystemKb,
    ) -> Option<&'k str> {
        self.row_of_every_value(class, Asker::Tests, |mro| {
            self.row_along(mro, attr, |c| kb.attribute_type(c, attr), |_| None)
        })
    }

    /// How reading `attr`, a name the catalog keeps fields in
    /// ([`EffectiveEcosystemKb::keeps_fields_in`]), on the project class `class`, or on an
    /// instance of it, holds the fields the class declares (`heki_kb::DeclaredFields`, R3): the
    /// catalog lists the attribute for the library base, or for a decorator of the project class,
    /// that each class the value may be under R2 finds first along its MRO, the same way for all
    /// of them, as [`Self::catalog_attribute`] decides a row.
    pub(crate) fn declared_fields_attr(
        &self,
        class: &str,
        attr: &str,
        kb: &EffectiveEcosystemKb,
    ) -> Option<FieldItems> {
        let decorated = |d: &ClassDecl| {
            (d.decorators.iter()).find_map(|dec| kb.decorator_fields(&dec.head, attr))
        };
        self.row_of_every_value(&self.canonical(class), Asker::Tests, |mro| {
            self.row_along(mro, attr, |c| kb.base_fields(c, attr), decorated)
        })
    }

    /// Whether reading `__class__` on a value of the project class `class` gives the class of
    /// the value, as `type(value)` does: no class it may be under R2 binds the name or hooks
    /// attribute reads, no store gives its instances another class, and every base outside the
    /// project along their MROs is a plain base or a library base keeping the fields its
    /// subclasses declare (`heki_kb::DeclaredFields`: a model base, which defines no
    /// `__class__`). For a read in the code `asker` names.
    pub(crate) fn reads_own_class(
        &self,
        class: &str,
        kb: &EffectiveEcosystemKb,
        asker: Asker,
    ) -> bool {
        let read = self.attr_read(class, "__class__");
        let known_base = |b: &String| {
            self.is_project_class(b) || PLAIN_BASES.contains(&b.as_str()) || kb.is_fields_base(b)
        };
        read.binders.is_empty()
            && !read.runs_hook(false)
            && self.value_classes(class).iter().all(|c| {
                let mro = self.mro(c);
                !self.lookup_rebound(&mro, "__class__", asker) && mro.iter().all(known_base)
            })
    }

    /// The row `row_along` finds along the MRO of every class a value of the canonical `class`
    /// may be under R2 (`class` and every project subclass), the same for all of them. `None`
    /// when one finds another row or none, a class along the MRO of one defines
    /// `__getattribute__` or has a metaclass heki does not know, or there are more than
    /// [`DISPATCH_CLASS_LIMIT`] classes: the walk over the classes stops at the first such.
    fn row_of_every_value<R: Copy + PartialEq>(
        &self,
        class: &str,
        asker: Asker,
        row_along: impl Fn(&[String]) -> Option<R>,
    ) -> Option<R> {
        let found = row_along(&self.mro(class))?;
        let budget = Budget::unmetered("heki_effect::resolver::ProjectDecls::row_of_every_value");
        let mut visited = 0;
        let differs = reach(
            &budget,
            [class],
            |c, out| out.extend(self.direct_subclasses(c, asker).iter().map(String::as_str)),
            |c| {
                visited += 1;
                if visited > DISPATCH_CLASS_LIMIT {
                    return Visit::Stop(());
                }
                let mro = self.mro(c);
                let same = !self.hooks_attribute_reads(&mro) && row_along(&mro) == Some(found);
                if same { Visit::Expand } else { Visit::Stop(()) }
            },
        );
        (differs == Answer::Known(None)).then_some(found)
    }

    /// Whether a project class along `mro` defines `__getattribute__`, which runs on every read,
    /// or has a metaclass heki does not know, which may install a descriptor.
    fn hooks_attribute_reads(&self, mro: &[String]) -> bool {
        mro.iter().any(|c| {
            self.read(|k| k.note(KeyKind::ClassFact, c));
            self.class(c)
                .is_some_and(|d| d.custom_metaclass || d.members.contains("__getattribute__"))
        })
    }

    /// The catalog row reading `attr` finds along `mro`: that of the first class outside the
    /// project (`library`), a builtin type without one passed over, or of the first project
    /// class whose decorators give it one (`decorated`); none past a project class binding the
    /// name, in its body, on `self`, or on the class object outside its body.
    fn row_along<R>(
        &self,
        mro: &[String],
        attr: &str,
        library: impl Fn(&str) -> Option<R>,
        decorated: impl Fn(&ClassDecl) -> Option<R>,
    ) -> Option<R> {
        for c in mro.iter() {
            if let Some(d) = self.class(c) {
                self.read(|k| k.note(KeyKind::ClassFact, c));
                if d.members.contains(attr) || d.rebound_attrs.contains(attr) {
                    return None;
                }
                if let Some(found) = decorated(d) {
                    return Some(found);
                }
                continue;
            }
            if is_unknown_base(c) || self.under_unread(c) {
                return None;
            }
            if let Some(found) = library(c) {
                return Some(found);
            }
            if !c.starts_with("builtins.") {
                return None;
            }
        }
        None
    }

    /// Whether no class of the MRO of the project class `class` has the member `name`: no
    /// project class defines it, and every base outside the project is a builtin type that
    /// does not ([`Self::inherited_external`]).
    pub(crate) fn lacks_member(&self, class: &str, name: &str, kb: &EffectiveEcosystemKb) -> bool {
        let class = self.canonical(class);
        self.is_project_class(&class) && {
            self.first_lookup(&class, name, false, Chase::Reexports)
                .unbound()
                && matches!(
                    self.inherited_external(&self.mro(&class), name, false, kb),
                    Inherited::Absent
                )
        }
    }

    /// Whether no instance of `class` can be awaited: a builtin type but `object` (none of them
    /// defines `__await__`) or a project class that is no protocol (any class with its members
    /// implements one), where no project subclass has `__await__` ([`Self::lacks_member`]), nor
    /// the project class itself. Under R2 a value of a builtin type may be an instance of a
    /// project subclass of it (`class Text(str)` defining `__await__`).
    pub(crate) fn never_awaitable(
        &self,
        class: &str,
        asker: Asker,
        kb: &EffectiveEcosystemKb,
    ) -> bool {
        let class = self.canonical(class);
        let project = self.is_project_class(&class);
        let known = if project {
            !self.is_protocol(&class)
        } else {
            class.starts_with("builtins.") && class != "builtins.object"
        };
        known
            && (project.then(|| class.clone()).into_iter())
                .chain(self.subclasses_of(&class, asker))
                .all(|c| self.lacks_member(&c, "__await__", kb))
    }

    /// Whether an instance of the project class `class` (or, under R2, of a project subclass)
    /// has no attribute `attr`: no class along its MRO or among the classes it may be binds the
    /// name, every base outside the project is a plain base, and nothing may supply it on a
    /// read (`__getattr__`, `__getattribute__`, a metaclass heki does not know, a store on a
    /// class past its body). A value of a protocol may be of any class that has its members.
    pub(crate) fn lacks_attribute(&self, class: &str, attr: &str) -> bool {
        let class = self.canonical(class);
        if !self.is_project_class(&class) || self.is_protocol(&class) {
            return false;
        }
        let read = self.attr_read(&class, attr);
        read.bases_known
            && !read.declared
            && read.binders.is_empty()
            && !read.runs_hook(true)
            && ![attr, "__getattr__", "__getattribute__"].iter().any(|n| {
                let mut classes = self.mro(&class).to_vec();
                classes.extend(self.value_classes(&class));
                self.bound_after_body(&classes, n, EVERY_STORE)
            })
    }

    /// The function an instance of the project class `class` takes `name` from: along its MRO,
    /// the first class whose body or methods bind `name` (`ClassDecl::members`) defines it.
    /// `None` when a plain class or instance attribute comes first (reading it runs nothing), a
    /// class on the way stores the name outside its body, a base outside the project comes
    /// first (heki does not know what it binds), or none binds it. For a read or a call in the
    /// code `asker` names.
    pub fn function_taken(&self, class: &str, name: &str, asker: Asker) -> Option<FuncKey> {
        self.function_taken_along(&self.mro(class), name, asker)
    }

    /// Whether a test binds the member `name` again along the MRO of `class` past its body
    /// (`Pool.first = f`, a patch of it: [`Self::lookup_rebound`]) where production code does
    /// not, for a read in the code `asker` names: reading it on an instance in test code may then
    /// give another object than the definitions, and calling it anything. A store in production
    /// code is left to the readers of production facts, so production reports do not depend on
    /// what tests store. The MRO is read from `class`, or from past `class` itself with
    /// `skip_self`, as [`Self::mro_definition`] looks (`super().first()`
    /// calls a base's method, whatever a test binds on the class that calls it).
    pub(crate) fn member_rebound(
        &self,
        class: &str,
        name: &str,
        skip_self: bool,
        asker: Asker,
    ) -> bool {
        if asker != Asker::Tests {
            return false;
        }
        let mro = self.mro(&self.canonical(class));
        let mro = &mro[usize::from(skip_self).min(mro.len())..];
        self.lookup_rebound(mro, name, Asker::Tests)
            && !self.lookup_rebound(mro, name, Asker::Production)
    }

    /// Whether a class along the MRO of the project class `class` binds `name`, to whatever
    /// object: in its body or its methods (`ClassDecl::members`), or by a store elsewhere.
    /// `None` when a class on the way other than `object` is not a project class (heki does not
    /// know what it binds). For a read or a call in the code `asker` names.
    pub fn binds_along(&self, class: &str, name: &str, asker: Asker) -> Option<bool> {
        let mro = self.mro(class);
        if self.lookup_rebound(&mro, name, asker) {
            return Some(true);
        }
        let mut binds = false;
        for c in mro.iter().filter(|c| *c != "builtins.object") {
            self.read(|k| k.note(KeyKind::ClassFact, c));
            binds |= self.class(c)?.members.contains(name);
        }
        Some(binds)
    }

    /// The name reading `attr` on the class `class` or on one of its instances finds, when the
    /// first class along the MRO defining it binds it last to one module-level name
    /// ([`Self::class_aliases`]), with whether the body wraps it in `staticmethod`. For a read in
    /// the code `asker` names.
    pub(crate) fn class_alias(
        &self,
        class: &str,
        attr: &str,
        asker: Asker,
    ) -> Option<(&str, bool)> {
        match self.class_aliases(class, attr, asker)? {
            ClassAlias {
                names,
                defined: None,
                partial: None,
                getter: None,
            } if names.len() == 1 => names.first().copied(),
            _ => None,
        }
    }

    /// The objects the body of the project class `class` binds its names to outside
    /// `staticmethod` (`read = Source.read`, [`NamedAttr::body`], [`NamedAttr::body_paths`]), by
    /// fqn, each with the name binding it: a function among them is a method of the class's
    /// instances under that name, defined outside the class.
    pub fn installed_objects(&self, class: &str) -> Vec<(String, String)> {
        let class = self.canonical(class);
        self.read(|k| k.note(KeyKind::ClassFact, &class));
        let decl = self.class(&class);
        let names = decl
            .into_iter()
            .flat_map(|d| &d.named_attrs)
            .flat_map(|(attr, named)| {
                let body = named.body.iter().filter(|_| !named.body_static);
                let paths = (named.body_paths.iter())
                    .filter_map(|(name, is_static)| (!is_static).then_some(name));
                body.chain(paths).map(move |name| (attr, name))
            });
        names
            .map(|(attr, name)| (attr.clone(), self.object_named(name, Asker::Production)))
            .collect()
    }

    /// Whether some class body binds `attr` to a module-level name (`ClassDecl::named_attrs`):
    /// otherwise no class reads it as an alias ([`Self::class_aliases`]).
    pub(crate) fn binds_alias(&self, attr: &str) -> bool {
        self.read(|k| k.note(KeyKind::AliasName, attr));
        self.alias_names.contains(attr)
    }

    /// What reading `attr` on the class `class` or on one of its instances finds, when the first
    /// class along the MRO defining it binds it in its body to a module-level name
    /// (`ClassDecl::named_attrs`: `factory = Scope`, `REQUIRE: ClassVar[...] =
    /// staticmethod(require)`), or to different names, or its own `def`, on different paths, or
    /// to a `functools.partial` or getter object (`KEY = attrgetter("name")`). No code may store
    /// the attribute on a class along the MRO up to that one or on an instance of one, in its
    /// module or another (`rebound_attrs`, what `stores::record` decides, attributes stored under
    /// names heki cannot read, [`Self::attr_stored_elsewhere`], [`Self::rebound_elsewhere`]), nor
    /// may a hook run on the read (`__getattribute__`, a metaclass heki does not know). A field
    /// the class body annotates is the instance's own. For a read in the code `asker` names.
    pub(crate) fn class_aliases(
        &self,
        class: &str,
        attr: &str,
        asker: Asker,
    ) -> Option<ClassAlias<'_>> {
        if !self.binds_alias(attr) {
            return None;
        }
        let class = self.canonical(class);
        for c in self.mro(&class).iter() {
            self.read(|k| k.note(KeyKind::ClassFact, c));
            let decl = self.class(c)?;
            if decl.rebound_attrs.contains(attr)
                || self.attr_store(c, decl, attr).is_some()
                || self.stores_any_attr(c, decl)
                || self.attr_stored_elsewhere(c, attr)
                || self.rebound_elsewhere(&format!("{c}.{attr}"), asker)
            {
                return None;
            }
            if !decl.members.contains(attr) {
                continue;
            }
            let named = decl.named_attrs.get(attr)?;
            let names: Vec<(&str, bool)> = match &named.body {
                Some(body) => vec![(body.as_str(), named.body_static)],
                None => named
                    .body_paths
                    .iter()
                    .map(|(name, is_static)| (name.as_str(), *is_static))
                    .collect(),
            };
            let partial = named.body_partial.as_deref();
            let getter = named.body_getter.as_deref();
            let alias =
                (!names.is_empty() || partial.is_some() || getter.is_some()).then(|| {
                    ClassAlias {
                        names,
                        defined: named.body_defined.then(|| format!("{c}.{attr}")),
                        partial,
                        getter,
                    }
                })?;
            if named.annotated
                || !named.held.is_empty()
                || self.attr_read(&class, attr).runs_hook(false)
            {
                return None;
            }
            return Some(alias);
        }
        None
    }

    /// What reading `attr` on an instance of the project class `class` finds once the
    /// instance's own attribute is deleted: the class-level binding of the name along the MRO.
    /// [`ClassBinding::None`] when no class binds it (the read raises), the objects it holds
    /// when the first class along the MRO binding it does so in its body to a project class or
    /// to a `staticmethod` of a name (an instance reads either as it is), and
    /// [`ClassBinding::Unknown`] for any other binding (a function, which an instance reads as
    /// a bound method; a constant; a call), past a base outside the project or a metaclass heki
    /// does not know, and for a `__dunder__` name, which `object` may hold. A base defining no
    /// attribute of its instances ([`NO_ATTRIBUTE_BASES`]: `abc.ABC`, `Generic`, `Protocol`)
    /// binds no other name, so the lookup passes over it. A store on a class object
    /// (`C.attr = v`, `cls.attr = v`) goes through a receiver of no class heki knows, which
    /// leaves the attribute open wherever it is read ([`Self::attr_stored_untyped`]).
    pub(crate) fn class_binding(&self, class: &str, attr: &str) -> ClassBinding {
        let class = self.canonical(class);
        let dunder = attr.starts_with("__") && attr.ends_with("__");
        if dunder {
            return ClassBinding::Unknown;
        }
        for c in self.mro(&class).iter().filter(|c| *c != "builtins.object") {
            self.read(|k| k.note(KeyKind::ClassFact, c));
            let decl = match self.class(c) {
                Some(decl) if !decl.custom_metaclass => decl,
                // A base defining no attribute of its instances binds no name but dunder ones.
                None if NO_ATTRIBUTE_BASES.contains(&c.as_str()) => continue,
                _ => return ClassBinding::Unknown,
            };
            if !decl.body_binds(attr) {
                continue;
            }
            let Some(named) = decl
                .named_attrs
                .get(attr)
                .filter(|n| !n.body_defined && n.body_partial.is_none() && n.body_call.is_none())
            else {
                return ClassBinding::Unknown;
            };
            // `body` and `body_paths` do not both name objects.
            let body = (named.body.iter()).map(|body| (body, named.body_static));
            let paths = (named.body_paths.iter()).map(|(name, is_static)| (name, *is_static));
            let mut objects = BTreeSet::new();
            for (name, is_static) in body.chain(paths) {
                let object = self.object_named(name, Asker::Production);
                if !is_static && !self.is_project_class(&object) {
                    return ClassBinding::Unknown;
                }
                objects.insert(self.canonical(&object).into_boxed_str());
            }
            return Some(objects)
                .filter(|o| !o.is_empty())
                .map_or(ClassBinding::Unknown, ClassBinding::Objects);
        }
        ClassBinding::None
    }

    /// The names whose class-level binding a read on an instance of one of the project classes
    /// `instances` may find once a deletion under a name heki cannot read removes its own
    /// attribute ([`Self::class_binding`]): the names the classes along their MROs define
    /// ([`ClassDecl::members`]) or bind on the class object in their modules, which are all the
    /// attributes whose value heki decides. Each class is read once, however many instances
    /// share it. `None` past a base outside the project or a metaclass heki does not know.
    pub(crate) fn deletable_names(&self, instances: &[String]) -> Option<BTreeSet<&str>> {
        let mut classes: BTreeSet<String> = BTreeSet::new();
        for class in instances {
            let mro = self.mro(&self.canonical(class));
            classes.extend(mro.iter().filter(|c| *c != "builtins.object").cloned());
        }
        let mut out = BTreeSet::new();
        for c in &classes {
            self.read(|k| k.note(KeyKind::ClassFact, c));
            let decl = self.class(c).filter(|d| !d.custom_metaclass)?;
            out.extend(decl.members.iter().map(String::as_str));
            out.extend(decl.rebound_attrs.iter().map(String::as_str));
        }
        Some(out)
    }

    /// [`Self::function_taken`] along `mro`: an MRO, or the part of one after a class (what
    /// `super()` in that class looks up).
    fn function_taken_along(&self, mro: &[String], name: &str, asker: Asker) -> Option<FuncKey> {
        // Bound again on a class along the MRO (`Child.view = []`), the name holds that object
        // from then on.
        if self.lookup_rebound(mro, name, asker) {
            return None;
        }
        for c in mro.iter() {
            self.read(|k| k.note(KeyKind::ClassFact, c));
            let decl = self.class(c)?;
            if decl.members.contains(name) {
                return self.own_binding(c, name).method();
            }
        }
        None
    }

    /// Resolve `instance_of(class).method(...)`: MRO definition plus overriding project
    /// subclasses (Priority 4 CHA). A method no project class defines is the symbol of the
    /// base outside the project that defines it ([`Self::inherited_external`]), or unresolved.
    /// The MRO is the one a type checker reads ([`Self::declared_mro`]). No override a class
    /// `excluded` rules out counts ([`Self::rules_out`]).
    pub(crate) fn method_targets(
        &self,
        class: &str,
        method: &str,
        skip_self: bool,
        excluded: &Excluded,
        kb: &EffectiveEcosystemKb,
        asker: Asker,
    ) -> Callee {
        let class = self.canonical(class);
        if !self.is_project_class(&class) {
            return self.outside(format!("{class}.{method}"));
        }
        // `super()` runs a definition after the class, never a subclass's override: on an
        // instance of a subclass, the one the subclass's MRO puts after the class.
        let subclasses = Some((asker, excluded));
        let how = Chase::Bases;
        let mut found =
            self.definitions_along(how, &class, method, skip_self, subclasses, |_| true);
        let inherited =
            || self.inherited_external(&self.declared_mro(&class), method, skip_self, kb);
        // Past the class, what its own MRO finds stays the target, with no exact claim, where
        // the subclasses' MROs give more candidates than the limit, or the class's own MRO
        // reaches a library member: a call cannot name both.
        if skip_self {
            let own = self.definitions_along(how, &class, method, true, None, |_| true);
            let library = || matches!(inherited(), Inherited::External(_));
            if found.len() > CHA_CANDIDATE_LIMIT || (own.is_empty() && library()) {
                found = own;
            }
        }
        if found.len() > CHA_CANDIDATE_LIMIT {
            return Callee::TooMany(Some(found.into()));
        }
        if found.is_empty() {
            return inherited().callee(self);
        }
        Callee::Project(found, true)
    }

    /// Whether `callee`, the targets of calling `method` on an instance of `class`, are every
    /// implementation the call can run under R2 and R5: an instance of `class` or of any of
    /// its project subclasses runs the definition its MRO finds, which must be a target (a
    /// library one only as the call's single target). A protocol is implemented by classes
    /// that do not name it, so its implementations are never complete; neither are more than
    /// [`DISPATCH_CLASS_LIMIT`] classes. A class `excluded` rules out runs nothing
    /// ([`Self::rules_out`]). `asker` is the code of the call ([`Asker`]).
    pub(crate) fn instance_targets_complete(
        &self,
        (class, on): (&str, LookupOn),
        method: &str,
        excluded: &Excluded,
        callee: &Callee,
        kb: &EffectiveEcosystemKb,
        asker: Asker,
    ) -> bool {
        let class = self.canonical(class);
        let budget =
            Budget::unmetered("heki_effect::resolver::ProjectDecls::instance_targets_complete");
        let mut visited = 0;
        let missing = reach(
            &budget,
            [class.as_str()],
            |c, out| out.extend(self.direct_subclasses(c, asker).iter().map(String::as_str)),
            |c| {
                if self.rules_out(excluded, c) {
                    return Visit::Prune;
                }
                visited += 1;
                if visited > DISPATCH_CLASS_LIMIT
                    || !self.runs_a_target((c, on), method, callee, kb, asker)
                {
                    Visit::Stop(())
                } else {
                    Visit::Expand
                }
            },
        );
        missing == Answer::Known(None)
    }

    /// [`Self::instance_targets_complete`] on an instance of exactly `class`: the definition its
    /// MRO finds is a target ([`Self::runs_a_target`]); no subclass's runs.
    pub(crate) fn exact_targets_complete(
        &self,
        class: &str,
        method: &str,
        callee: &Callee,
        kb: &EffectiveEcosystemKb,
        asker: Asker,
    ) -> bool {
        let class = self.canonical(class);
        self.runs_a_target((&class, LookupOn::Instance), method, callee, kb, asker)
    }

    /// Whether calling the project class `class` by name makes an instance of exactly that class
    /// (`Inferred::exact`): no project class along its MRO binds `__new__`, in its body or after
    /// it, and no metaclass is custom ([`Self::construction_is_open`]; either may return an
    /// instance of another class, a subclass picked by the arguments), and the project binds the
    /// name to no other object ([`Self::call_rebound`]). For a call in the code `asker` names.
    pub(crate) fn constructs_exactly(&self, class: &str, asker: Asker) -> bool {
        let class = self.canonical(class);
        self.is_project_class(&class)
            && !self.call_rebound(&class, asker)
            && !self.construction_is_open(&class, asker)
    }

    /// Whether reading `attr` on every instance of the project class `class` or of a project
    /// subclass (R2; only of `class` itself when the instance is `exact`) runs one of the getters
    /// `keys`: what each such class takes the name from is one of them
    /// ([`Self::function_taken`]: not a plain attribute, a method, or a value stored on the class
    /// outside its body, and no base outside the project before it), and no class is a protocol,
    /// defines `__getattribute__`, or has a metaclass heki does not know; for a read in the code
    /// `asker` names.
    pub(crate) fn getters_complete(
        &self,
        class: &str,
        attr: &str,
        keys: &[FuncKey],
        exact: bool,
        asker: Asker,
    ) -> bool {
        let class = self.canonical(class);
        let read = self.attr_read(&class, attr);
        if read.getattribute || read.custom_metaclass {
            return false;
        }
        let taken = |c: &str| {
            self.protocol(c)
                .is_none()
                .then(|| self.function_taken(c, attr, asker))
                .flatten()
        };
        if exact {
            return taken(&class).is_some_and(|k| keys.contains(&k));
        }
        self.every_class_finds(&class, keys, asker, taken)
    }

    /// Whether reading `attr` through `super()` in the project class `owner` runs one of the
    /// getters `keys` on every instance (R2): for the owner and each project subclass, what its
    /// MRO takes the name from after the owner ([`Self::function_taken`] from there) is one of
    /// them, also when a subclass's MRO puts another class there; for a read in the code `asker`
    /// names.
    pub(crate) fn super_getters_complete(
        &self,
        owner: &str,
        attr: &str,
        keys: &[FuncKey],
        asker: Asker,
    ) -> bool {
        let owner = self.canonical(owner);
        self.every_class_finds(&owner, keys, asker, |c| {
            let mro = self.mro(c);
            after_owner(&mro, &owner)
                .and_then(|at| self.function_taken_along(&mro[at..], attr, asker))
        })
    }

    /// The project functions calling `super().name(...)` in the project class `owner` may run:
    /// for the owner and each project subclass, the first definition along its MRO after the
    /// owner, which in a diamond is a class the owner does not derive from (sorted, each once;
    /// [`Self::super_lookups`]). `None` where a subclass's MRO does not have the owner
    /// ([`after_owner`]). The answer is kept for the life of the indexes, as
    /// [`Self::class_str_constant`]'s.
    pub(crate) fn super_definitions(
        &self,
        owner: &str,
        name: &str,
        asker: Asker,
    ) -> Option<Vec<FuncKey>> {
        let owner = self.canonical(owner);
        let key = (owner.clone(), name.to_owned(), asker);
        self.kept(&self.super_runs, key, || {
            let own = self.first_lookup(&owner, name, true, Chase::Reexports);
            let past = self.super_lookups(&owner, name, Chase::Reexports, asker);
            let lookups = std::iter::once(Some(&own)).chain(past.iter().map(|s| s.lookup.as_ref()));
            let mut found = Vec::new();
            for lookup in lookups {
                let lookup = lookup?;
                match lookup.own {
                    Own::Other | Own::Named => return None,
                    _ => found.extend(lookup.candidates().cloned()),
                }
            }
            found.sort();
            found.dedup();
            Some(found)
        })
    }

    /// The lookups of `name` that `super()` in the project class `owner` makes on the instances of
    /// its project subclasses whose MROs put other classes after the owner than its own MRO does
    /// ([`Self::super_tails`]), along each part of an MRO past the owner, each answer once. The
    /// answer is kept for the life of the indexes, as [`Self::class_str_constant`]'s.
    fn super_lookups(
        &self,
        owner: &str,
        name: &str,
        how: Chase,
        asker: Asker,
    ) -> Arc<[SuperLookup]> {
        let owner = self.canonical(owner);
        let key = (owner.clone(), name.to_owned(), how, asker);
        self.kept(&self.super_lookups, key, || {
            let budget = Budget::unmetered(FIRST_DEFINITION_OWNER);
            let tails = self.super_tails(&owner, how, asker);
            // A part where no class the owner's own MRO lacks may bind the name finds what the
            // owner's own lookup finds.
            let binding = tails.by_name.get(name).into_iter().flatten();
            let parts = tails
                .any_name
                .iter()
                .chain(binding)
                .map(|&i| &tails.tails[i]);
            let lookup = |past: &Option<Arc<[String]>>| {
                let mut passed = Vec::new();
                let classes = past.iter().flat_map(|p| p.iter()).inspect(|c| {
                    budget.take(1);
                    if !self.is_project_class(c) {
                        passed.push((*c).clone());
                    }
                });
                let lookup = past.as_ref().map(|_| self.first_binding(classes, name));
                SuperLookup {
                    lookup,
                    passed: passed.into(),
                    rebound: (past.as_ref()).is_some_and(|p| self.lookup_rebound(p, name, asker)),
                }
            };
            // Many tails find the same: each answer is kept once.
            let mut seen = FxHashSet::default();
            (parts.map(lookup))
                .filter(|found| seen.insert(found.clone()))
                .collect()
        })
    }

    /// The parts past the project class `owner` of the MROs, with the bases chased as `how` says,
    /// of its project subclasses whose instances the code `asker` names may hold, where they
    /// differ from the part of the owner's own MRO (R2: `Store(Wrapper, Offline)` puts `Offline`
    /// between `Wrapper` and its base `Remote`), each once, by the names the classes they add may
    /// bind ([`SuperTails`]). A class with one base has the part its base has: only the
    /// subclasses with more bases are read. The answer is kept for the life of the indexes, as
    /// [`Self::class_str_constant`]'s: the `super()` calls of a class with many subclasses walk
    /// them once, and each name is looked up only along the parts that may bind it.
    fn super_tails(&self, owner: &str, how: Chase, asker: Asker) -> Arc<SuperTails> {
        let owner = self.canonical(owner);
        let key = (owner.clone(), how, asker);
        self.kept(&self.super_tails, key, || {
            let owner_mro = self.mro_with(&owner, how);
            let past_owner = &owner_mro[owner_mro.len().min(1)..];
            let mut tails = Vec::new();
            for c in self.subclasses_of(&owner, asker) {
                self.read(|k| k.note(KeyKind::ClassFact, &c));
                if self.class(&c).is_some_and(|d| d.bases.len() < 2) {
                    continue;
                }
                let mro = self.mro_with(&c, how);
                let past = after_owner(&mro, &owner).map(|at| &mro[at..]);
                if past != Some(past_owner) {
                    tails.push(past.map(Arc::from));
                }
            }
            tails.sort_unstable();
            tails.dedup();
            let own: FxHashSet<&str> = past_owner.iter().map(String::as_str).collect();
            let mut found = SuperTails::default();
            for (i, tail) in tails.iter().enumerate() {
                let mut added = (tail.iter().flat_map(|t: &Arc<[String]>| t.iter()))
                    .filter(|c| !own.contains(c.as_str()));
                let mut names: FxHashSet<&str> = FxHashSet::from_iter(["__init__"]);
                let any = tail.is_none()
                    || added.any(|c| {
                        self.read(|k| k.note(KeyKind::ClassFact, c));
                        let Some(decl) = self.class(c).filter(|_| self.is_project_class(c)) else {
                            return true;
                        };
                        let stored = |n: &str| decl.rebound_attrs.contains(n);
                        names.extend(
                            decl.members
                                .iter()
                                .chain(&decl.rebound_attrs)
                                .map(String::as_str),
                        );
                        self.rebound_owner(c)
                            || !decl.own_class_swaps.is_empty()
                            || stored("__bases__")
                            || stored("__class__")
                    });
                if any {
                    found.any_name.push(i);
                } else {
                    for name in names {
                        found.by_name.entry(name.to_owned()).or_default().push(i);
                    }
                }
            }
            found.tails = tails.into();
            Arc::new(found)
        })
    }

    /// Whether calling `super().method(...)` in the project class `owner` runs one of `callee` on
    /// the instances of the subclasses whose MROs put other classes after the owner
    /// ([`Self::super_lookups`]). Along each, a class binds the name to a method of `callee` on
    /// every path through its body with no base outside the project before it that may define
    /// the name, or no class binds it and the bases outside the project give the library member
    /// `callee` names ([`Self::inherited_external`]). Where `callee` holds project methods, the
    /// owner's own MRO finds one past it: an instance of the owner may otherwise run another
    /// object. For a call in the code `asker` names.
    pub(crate) fn super_targets_complete(
        &self,
        owner: &str,
        method: &str,
        callee: &Callee,
        kb: &EffectiveEcosystemKb,
        asker: Asker,
    ) -> bool {
        let owner = self.canonical(owner);
        let own = self.first_lookup(&owner, method, true, Chase::Reexports);
        if matches!(callee, Callee::Project(..)) && own.first.is_none() {
            return false;
        }
        let keys = match callee {
            Callee::Project(keys, _) => &keys[..],
            _ => &[],
        };
        let runs = |found: &SuperLookup| {
            let library = || self.inherited_external(&found.passed, method, false, kb);
            let plain = |lookup: &Lookup| lookup.partly.is_empty() && lookup.declared.is_none();
            (found.lookup.as_ref())
                .filter(|lookup| !found.rebound && plain(lookup))
                .is_some_and(|lookup| match &lookup.own {
                    Own::Method(k) => {
                        keys.contains(k)
                            && (found.passed.is_empty() || matches!(library(), Inherited::Absent))
                    }
                    own => {
                        let named = |s: &str| matches!(callee, Callee::External(c) if c == s);
                        *own == Own::Unbound
                            && matches!(library(), Inherited::External(s) if named(&s))
                    }
                })
        };
        let past = self.super_lookups(&owner, method, Chase::Reexports, asker);
        past.iter().all(runs)
    }

    /// Whether `find` gives one of `keys` for the project class `class` and for each of its
    /// project subclasses, at most `DISPATCH_CLASS_LIMIT` of them.
    fn every_class_finds(
        &self,
        class: &str,
        keys: &[FuncKey],
        asker: Asker,
        find: impl Fn(&str) -> Option<FuncKey>,
    ) -> bool {
        let budget = Budget::unmetered("heki_effect::resolver::ProjectDecls::every_class_finds");
        let mut visited = 0;
        let missing = reach(
            &budget,
            [class],
            |c, out| out.extend(self.direct_subclasses(c, asker).iter().map(String::as_str)),
            |c| {
                visited += 1;
                let runs = find(c).is_some_and(|k| keys.contains(&k));
                if visited > DISPATCH_CLASS_LIMIT || !runs {
                    Visit::Stop(())
                } else {
                    Visit::Expand
                }
            },
        );
        missing == Answer::Known(None)
    }

    /// Whether a project class along the MRO of `class` defines `__slots__`: an instance may then
    /// have no `__dict__`.
    pub fn defines_slots(&self, class: &str) -> bool {
        self.mro(&self.canonical(class)).iter().any(|c| {
            self.read(|k| k.note(KeyKind::ClassFact, c));
            self.class(c)
                .is_some_and(|d| d.members.contains("__slots__"))
        })
    }

    /// Whether an instance of exactly `class` calling `method` runs one of `callee`: each
    /// definition its MRO may find is a target (a library one, [`Self::inherited_external`], only
    /// as the call's single target, and only when the class binds none of the names the library
    /// method looks up on the instance, [`Self::replaces_delegate`]), or it has none and the call
    /// raises. A protocol has implementations no class names, and a base heki knows nothing of
    /// may define the method.
    fn runs_a_target(
        &self,
        (class, on): (&str, LookupOn),
        method: &str,
        callee: &Callee,
        kb: &EffectiveEcosystemKb,
        asker: Asker,
    ) -> bool {
        if self.protocol(class).is_some() {
            return false;
        }
        if self.rebound_on((class, on), false, method, asker) {
            return false;
        }
        let mro = self.mro(class);
        let keys = match callee {
            Callee::Project(keys, _) => &keys[..],
            _ => &[],
        };
        let lookup = self.first_lookup(class, method, false, Chase::Reexports);
        // A class binding a `def` on some paths only runs it there. A `def` only type checkers
        // see tells of an object heki does not see (`__getattr__`, a metaclass) giving the name.
        let partly_run = lookup.partly.iter().all(|k| keys.contains(k));
        partly_run
            && lookup.declared.is_none()
            && match lookup.own {
                Own::Method(found) => keys.contains(&found),
                // A class binding the name to named objects runs them.
                Own::Named if let Some(alias) = self.class_aliases(class, method, asker) => {
                    let runs = |fqn: &str| {
                        let named = self.object_named(fqn, asker);
                        match self.symbol(&named) {
                            Symbol::Function(k, _) => keys.contains(&k),
                            symbol => {
                                matches!(symbol, Symbol::External)
                                    && matches!(callee, Callee::External(s) if *s == named)
                            }
                        }
                    };
                    (alias.getter).is_none_or(
                        |g| matches!(callee, Callee::External(s) if *s == getter_call(g)),
                    ) && alias.names.iter().all(|(name, _)| runs(name))
                        && alias.partial.is_none_or(|p| runs(&p.callable))
                        && alias.defined.as_deref().is_none_or(runs)
                }
                Own::Unbound => match self.inherited_external(&mro, method, false, kb) {
                    // An instance without the method raises at the call: it never returns from it.
                    // Past a `def` on some paths, `object` or `__getattr__` may give it.
                    Inherited::Absent => lookup.partly.is_empty(),
                    other => matches!(
                        (other, callee),
                        (Inherited::External(external), Callee::External(s))
                            if *s == external && !self.replaces_delegate(&mro, &external, kb, asker)
                    ),
                },
                // A binding heki does not name may hold any object.
                _ => false,
            }
    }

    /// Whether project code replaces what the library method `symbol` runs, on an instance
    /// whose class has the MRO `mro` (R3): a project class before the library class binds a
    /// name of [`replaceable_names`] (Django's `Manager.get_queryset`, `QuerySet._fetch_all`,
    /// the `__init__` of a subclass of `httpx.Client`), in its body or methods or by a store
    /// elsewhere, code may give an instance of such a class a state the library's rows do not
    /// describe ([`Self::state_set_on`]: a transport passed to the inherited constructor, an
    /// adapter mounted on it), or a project
    /// class deriving from the base whose methods the call runs on an instance it makes binds
    /// one of them otherwise than as the catalog allows ([`Self::effect_methods_replaced`]:
    /// a model's `save` behind `QuerySet.create`). The call then runs that binding, which the
    /// method's row does not describe.
    /// For a call in the code `asker` names.
    pub(crate) fn replaces_delegate(
        &self,
        mro: &[String],
        symbol: &str,
        kb: &EffectiveEcosystemKb,
        asker: Asker,
    ) -> bool {
        if kb
            .effect_through(symbol)
            .is_some_and(|(base, methods)| self.effect_methods_replaced(base, methods, asker))
        {
            return true;
        }
        let names = replaceable_names(kb, symbol);
        if names.is_empty() {
            return false;
        }
        let library = symbol.rsplit_once('.').map_or(symbol, |(class, _)| class);
        let before = &mro[..mro.iter().position(|c| c == library).unwrap_or(mro.len())];
        let own = before.iter().filter(|c| self.is_project_class(c));
        let binds = |c: &String| {
            self.read(|k| k.note(KeyKind::ClassFact, c));
            self.class(c)
                .is_some_and(|d| names.iter().any(|n| d.members.contains(*n)))
        };
        let state_set = |c: &String| self.state_set_on(c, asker);
        own.clone().any(binds)
            || names.iter().any(|n| self.lookup_rebound(before, n, asker))
            || own.into_iter().any(state_set)
    }

    /// Whether a project class deriving from the library class `base` may run code of its own,
    /// or of a library class before `base` along its MRO, for one of the methods `methods` of
    /// `base` (`heki_kb::EcosystemEntry::effect_methods`): it binds one other than as a method
    /// calling the next definition along the MRO on every path to a return
    /// ([`ClassDecl::chains_to_next`]), in its body or by a store elsewhere, or a library class
    /// that is no plain base comes before `base`. One walk over the project's subclasses of
    /// `base`, kept per asker (the code of the call, [`Asker`]) for the life of the indexes.
    fn effect_methods_replaced(&self, base: &str, methods: &[String], asker: Asker) -> bool {
        self.effect_methods_replaced
            .ask(self, (base.to_owned(), asker), || {
                let replaces = |class: &String| {
                    let mro = self.mro(class);
                    let before = &mro[..mro.iter().position(|c| c == base).unwrap_or(mro.len())];
                    before.iter().any(|c| {
                        let own_binding = |d: &ClassDecl| {
                            (methods.iter()).any(|m| {
                                (d.members.contains(m) && !d.chains_to_next.contains(m))
                                    || self.lookup_rebound(std::slice::from_ref(c), m, asker)
                            })
                        };
                        self.read(|k| k.note(KeyKind::ClassFact, c));
                        match self.is_project_class(c) {
                            true => self.class(c).is_none_or(own_binding),
                            false => !PLAIN_BASES.contains(&c.as_str()),
                        }
                    })
                };
                self.subclasses_of(base, asker).iter().any(replaces)
            })
    }

    /// Resolve `class.method` on an object that is exactly `class`: the class object itself
    /// (`Base.method(obj)`, and the `__init__` of constructing it) or an instance of exactly the
    /// class ([`Recv::Exact`]). The definition its MRO finds first ([`Self::declared_mro`]), with
    /// those of the classes before it that bind the name on some paths only
    /// ([`Self::first_lookup`]). The overrides of subclasses do not count, as the object is no
    /// subclass's.
    pub(crate) fn class_targets(
        &self,
        class: &str,
        method: &str,
        kb: &EffectiveEcosystemKb,
    ) -> Callee {
        let class = self.canonical(class);
        let lookup = self.first_lookup(&class, method, false, Chase::Bases);
        let mut found: Vec<FuncKey> = lookup.candidates().cloned().collect();
        if found.is_empty() {
            return (self.inherited_external(&self.declared_mro(&class), method, false, kb))
                .callee(self);
        }
        found.sort();
        Callee::Project(found, true)
    }

    /// Whether calling `class` runs one of the `__init__`s `callee` holds when it constructs a
    /// class ([`Self::class_targets`]): no project class, or one whose lookup of
    /// `__init__` meets no binding heki does not name and no `def` only type checkers see (a
    /// dataclass, `__new__` or a metaclass may stand behind it), and finds targets only, past a
    /// `def` on some paths a `def` of a later class.
    pub(crate) fn init_targets_complete(&self, class: &str, callee: &Callee) -> bool {
        let keys = match callee {
            Callee::Project(keys, _) => &keys[..],
            _ => &[],
        };
        !self.is_project_class(class) || {
            let lookup = self.first_lookup(class, "__init__", false, Chase::Bases);
            lookup.declared.is_none()
                && lookup.candidates().all(|k| keys.contains(k))
                && match lookup.own {
                    Own::Unbound => lookup.partly.is_empty(),
                    own => matches!(own, Own::Method(_)),
                }
        }
    }

    /// The parameter of the project callable `callee` that a call binds its argument at `slot`
    /// to, by name, with the classes its `Callable[[A,
    /// B], R]` annotation gives the parameters of a lambda passed there (empty for another
    /// annotation): a class's generated constructor binds its fields
    /// ([`Self::constructor_fields`]), any other class its `__init__` along the MRO after the
    /// receiver, a module function its own parameters.
    pub(crate) fn callable_parameter(
        &self,
        callee: &str,
        slot: ArgSlot<'_>,
    ) -> Option<(String, CallableClasses)> {
        let callee = self.canonical(callee);
        if self.class(&callee).is_some() {
            if let Some(fields) = self.constructor_fields(&callee) {
                let field = bound_field(&fields, slot)?;
                let classes = self.field_lambda_classes(&callee, &field.name);
                return Some((field.name.to_string(), classes));
            }
            let init = self.mro_method(&callee, "__init__")?;
            let module = self.module(&init.module)?;
            let name = module.functions.get(&init.qualname)?.parameter(1, slot)?;
            let classes = module.lambda_classes(CallableSite::Parameter, &init.qualname, name);
            return Some((name.to_owned(), classes));
        }
        let (module, qualname) = self.split_module(&callee)?;
        let decl = module.functions.get(qualname)?;
        let name = (!decl.is_method).then(|| decl.parameter(0, slot))??;
        let classes = module.lambda_classes(CallableSite::Parameter, qualname, name);
        Some((name.to_owned(), classes))
    }

    /// The names of the parameters of the project class, method or module function `callee` a
    /// call can bind ([`Self::callable_parameter`], [`Self::bound_parameter`]): a class's
    /// constructor fields, or the parameters of its `__init__` past the receiver (none without
    /// one in the project), a method's past the receiver, as a call through an instance binds
    /// them ([`Self::class_and_method`], the definition the class's MRO finds), or the
    /// function's. `None` when `callee` names none of these.
    pub fn parameter_names(&self, callee: &str) -> Option<Vec<String>> {
        let callee = self.canonical(callee);
        if self.class(&callee).is_some() {
            if let Some(fields) = self.constructor_fields(&callee) {
                return Some(fields.iter().map(|f| f.name.to_string()).collect());
            }
            let init = self.mro_method(&callee, "__init__");
            let decl = init.and_then(|i| self.module(&i.module)?.functions.get(&i.qualname));
            return Some(decl.map_or_else(Vec::new, |d| d.named_parameters(1)));
        }
        if let Some((class, method)) = self.class_and_method(&callee) {
            let decl = self.function_decl(&self.mro_method(&class, method)?)?;
            return Some(decl.named_parameters(u8::from(!decl.is_staticmethod)));
        }
        let (module, qualname) = self.split_module(&callee)?;
        let decl = module.functions.get(qualname).filter(|d| !d.is_method)?;
        Some(decl.named_parameters(0))
    }

    /// The project class and the method name `callee` (canonical) names when it names a method
    /// through the class (`pkg.events.Registry.register`), the class canonical: a passed-to
    /// table naming it selects the calls of the method on the class and its subclasses and on
    /// their instances ([`crate::lambdas::passed_arguments`]). `None` for anything else, a class
    /// included.
    pub fn class_and_method<'c>(&self, callee: &'c str) -> Option<(String, &'c str)> {
        let (holder, method) = callee.rsplit_once('.')?;
        let class = self.canonical(holder);
        (self.class(callee).is_none() && self.class(&class).is_some()).then_some((class, method))
    }

    /// The parameter of the project function `key` that a call binds its argument at `slot` to,
    /// where the call binds a receiver to the first parameter when `binds_recv` (a static
    /// method takes none), as [`Callee::Project`] says.
    pub(crate) fn bound_parameter(
        &self,
        key: &FuncKey,
        binds_recv: bool,
        slot: ArgSlot<'_>,
    ) -> Option<&str> {
        let decl = self.function_decl(key)?;
        decl.parameter(u8::from(binds_recv && !decl.is_staticmethod), slot)
    }

    /// The method `callee` names through a module global holding an instance of a project class
    /// (`pkg.events.registry.register`), named through its class instead
    /// (`pkg.events.Registry.register`), as code of the project reads the global
    /// ([`Self::global_type`]): what a passed-to table names in place of the instance.
    pub fn method_through_class(&self, callee: &str) -> Option<String> {
        let (holder, method) = callee.rsplit_once('.')?;
        let holder = self.canonical(holder);
        let (module, name) = self.split_module(&holder)?;
        let held = self.declared_ty(&self.global_type(module, name, Asker::Production)?)?;
        let class = &held.obj()?.class;
        self.mro_method(class, method)?;
        Some(format!("{class}.{method}"))
    }

    /// The classes the `Callable[[A, B], R]` annotation of the constructor field `field` of
    /// the class `class` gives a lambda passed for it: the annotation of the class nearest
    /// along the MRO that declares the field, whose declaration the constructor binds
    /// ([`Self::constructor_fields`]).
    fn field_lambda_classes(&self, class: &str, field: &str) -> CallableClasses {
        let declares = |c: &&String| {
            let fields = self.class(c).and_then(|d| d.init_fields.as_deref());
            fields.is_some_and(|f| f.fields.iter().any(|f| &*f.name == field))
        };
        let owner = self.mro(class).iter().find(declares).cloned();
        let module = owner.as_deref().and_then(|c| self.split_module(c));
        module.map_or_else(CallableClasses::default, |(module, qualname)| {
            module.lambda_classes(CallableSite::Field, qualname, field)
        })
    }

    /// The project method `name` that the MRO of the class `class` finds first (what calling it
    /// on an instance of exactly `class` runs; overrides of subclasses do not count).
    pub fn mro_method(&self, class: &str, name: &str) -> Option<FuncKey> {
        self.mro_definition(class, name, false)
    }

    /// Whether a project function named `name` (its last name) may return a parameter or an
    /// attribute of one (`FunctionDecl::returns_param`): no call or read with another name
    /// hands one out.
    pub(crate) fn may_return_param(&self, name: &str) -> bool {
        self.read(|k| k.note(KeyKind::ReturningName, name));
        self.returning_names.contains(name)
    }

    /// Whether a project function named `name` (its last name) has parameters whose calls the
    /// private-class join reads ([`Self::bound_params`]).
    pub(crate) fn may_bind_params(&self, name: &str) -> bool {
        self.read(|k| k.note(KeyKind::BindingName, name));
        self.binding_names.contains(name)
    }

    /// The parameters (bit `i`) of the project function `fqn` whose value, as every call of
    /// the project passes it, is what the function stores or passes on of them
    /// ([`FunctionDecl::passes_params`]), with the qualname it is declared under and its
    /// declaration: `None` for none, also where heki may not see every call
    /// ([`callers_bind_params`]), a method of a class with a subclass code outside the checked
    /// files can name and call it through among them ([`Self::family_private`]).
    pub(crate) fn bound_params(&self, fqn: &str) -> Option<(u64, &str, &FunctionDecl)> {
        let fqn = self.canonical(fqn);
        let (module, qualname) = self.split_module(&fqn)?;
        let (qualname, decl) = module.functions.get_key_value(qualname)?;
        let mask = callers_bind_params(&module.module_name, qualname, decl);
        let named_outside = || {
            let owner = qualname.rsplit_once('.').filter(|_| decl.is_method);
            owner.is_some_and(|(class, _)| {
                !self.family_private(&format!("{}.{class}", module.module_name))
            })
        };
        (mask != 0 && !named_outside()).then_some((mask, qualname.as_str(), decl.as_ref()))
    }

    /// The getter an instance of `class` runs reading `attr`, when the function it takes `attr`
    /// from ([`Self::function_taken`]) is a property's getter, with the attribute of `self` whose
    /// value a change in place of what the read hands out changes: the attribute that getter and
    /// every overriding project subclass's getter return, or whose container's entry under a
    /// constant key they return ([`FunctionDecl::hands_back`], [`Self::property_targets`]), or
    /// `None` when they return anything else or differ. `None` overall when the read runs no
    /// getter (a plain attribute first along the MRO, one stored on a class outside its body, a
    /// method).
    pub fn property_hands_out(
        &self,
        class: &str,
        attr: &str,
        asker: Asker,
    ) -> Option<(&FunctionDecl, Option<&str>)> {
        if !self.names_property(attr) {
            return None;
        }
        let taken = self.function_taken(class, attr, asker)?;
        let getter = self
            .function_decl(&taken)
            .filter(|d| d.reads_as_property())?;
        let handed = match self.property_targets(class, attr, false, false, asker) {
            Some(Callee::Project(keys, _)) if keys.contains(&taken) => {
                let mut returned = keys.iter().map(|k| {
                    match self.function_decl(k).and_then(FunctionDecl::hands_back) {
                        Some((0, HandedPart::Attr(a) | HandedPart::Entry { attr: a, .. })) => {
                            Some(a)
                        }
                        _ => None,
                    }
                });
                let first = returned.next().flatten();
                first.filter(|a| returned.all(|r| r == Some(a)))
            }
            _ => None,
        };
        Some((getter, handed))
    }

    /// Resolve reading `instance_of(class).attr` as calls of the property getters it may run
    /// (`FunctionDecl::is_property`), found like [`Self::method_targets`]' candidates: the MRO
    /// definition when it is a getter, plus (unless `skip_self` or `exact`, an instance of exactly
    /// the class) the getters of overriding project subclasses (Priority 4 CHA), at most
    /// `CHA_CANDIDATE_LIMIT` of them (`TooMany` beyond). `None` when no modeled getter runs: a
    /// plain attribute, a method, an attribute of an external class (never a Layer 2 symbol: an
    /// `[[attributes]]` row types what a read gives, not what it runs), or a property with a
    /// setter or deleter (`FunctionDecl::is_property`).
    pub(crate) fn property_targets(
        &self,
        class: &str,
        attr: &str,
        skip_self: bool,
        exact: bool,
        asker: Asker,
    ) -> Option<Callee> {
        self.read(|k| k.note(KeyKind::PropertyName, attr));
        if !self.property_names.contains(attr) {
            return None;
        }
        let class = self.canonical(class);
        if !self.is_project_class(&class) {
            return None;
        }
        let is_getter = |k: &FuncKey| self.function_decl(k).is_some_and(|d| d.is_property);
        let overrides = (!skip_self && !exact).then_some(asker);
        let found = self.definitions(&class, attr, skip_self, overrides, is_getter);
        match found.len() {
            0 => None,
            n if n > CHA_CANDIDATE_LIMIT => Some(Callee::TooMany(Some(found.into()))),
            _ => Some(Callee::Project(found, true)),
        }
    }
}

/// Both passes of [`project_decls_for`] over the whole project, kept up to date one module at
/// a time: pass 1 (`structural`: imports, classes and their bases, signatures; a function of
/// each module's text alone) and pass 2 (`completed`: pass 1 plus the instance attribute and
/// module global types inferred against pass 1). Inference never sees inferred types, so a
/// module's completed declarations do not depend on the order in which modules were edited.
#[derive(Debug, Default)]
pub struct DeclPasses {
    structural: ProjectDecls,
    completed: ProjectDecls,
}

/// The joins over every module that only the completed declarations decide
/// ([`ProjectDecls::completed_joins`]).
type CompletedJoins = (
    stores::Elsewhere,
    Metered<FxHashMap<(String, String), Changeable>, tables::FieldValues>,
    Metered<FxHashMap<(String, String), BoundObjects>, tables::HeldValues>,
    Metered<FxHashSet<String>, tables::ReboundOwners>,
);

impl DeclPasses {
    /// From the completed declarations of every module (`.py` implementations after `.pyi`
    /// stubs sharing a module name, so that they win), with pass 1 projected from them
    /// ([`ModuleDecls::structural`]): what an edit computes as pass 1 of an unchanged module may
    /// differ from it. The language server's engine keeps the passes its load made instead
    /// ([`crate::summarize_project_with_reads`]).
    pub fn new(completed: impl IntoIterator<Item = Arc<ModuleDecls>>) -> Self {
        let completed: Vec<Arc<ModuleDecls>> = completed.into_iter().collect();
        Self {
            structural: ProjectDecls::new(completed.iter().map(|d| d.structural())),
            completed: ProjectDecls::new(completed),
        }
    }

    /// Both passes from the completed declarations of every module, in the order [`Self::new`]
    /// takes them, with pass 1 from `pass1` where it holds the module's ([`Self::pass1_differing`])
    /// and projected from the completed ones elsewhere.
    pub fn of_passes(
        completed: impl IntoIterator<Item = Arc<ModuleDecls>>,
        pass1: &FxHashMap<String, Arc<ModuleDecls>>,
    ) -> Self {
        let completed: Vec<Arc<ModuleDecls>> = completed.into_iter().collect();
        Self {
            structural: ProjectDecls::new(Self::pass1_from(&completed, pass1)),
            completed: ProjectDecls::new(completed),
        }
    }

    /// [`Self::of_passes`], with the indexes [`Self::derived`] gave of passes over the same
    /// modules instead of deriving them again.
    pub fn of_passes_derived(
        completed: Vec<Arc<ModuleDecls>>,
        pass1: &FxHashMap<String, Arc<ModuleDecls>>,
        derived: DerivedPasses,
    ) -> Self {
        Self {
            structural: ProjectDecls::with_derived(
                Self::pass1_from(&completed, pass1),
                derived.structural,
            ),
            completed: ProjectDecls::with_derived(completed, derived.completed),
        }
    }

    /// Pass 1 of each of the `completed` declarations, in their order: the module's own from
    /// `pass1` where it holds one, else projected from the completed ones
    /// ([`ModuleDecls::structural`]).
    fn pass1_from(
        completed: &[Arc<ModuleDecls>],
        pass1: &FxHashMap<String, Arc<ModuleDecls>>,
    ) -> Vec<Arc<ModuleDecls>> {
        (completed.par_iter())
            .map(|d| match pass1.get(&d.module_name) {
                Some(held) => Arc::clone(held),
                None => Arc::new(d.structural()),
            })
            .collect()
    }

    /// The indexes both passes derive from their modules ([`Self::of_passes_derived`]).
    pub fn derived(&self) -> DerivedPasses {
        DerivedPasses {
            structural: self.structural.derived(),
            completed: self.completed.derived(),
        }
    }

    /// The modules whose pass 1 is not the projection of their completed declarations
    /// ([`ModuleDecls::structural`]), with that pass 1: what [`Self::of_passes`] needs besides the
    /// completed declarations to make these passes again.
    pub fn pass1_differing(&self) -> Vec<(String, Arc<ModuleDecls>)> {
        let names: Vec<&String> = self.structural.modules.keys().collect();
        let modules =
            (names.into_par_iter()).filter_map(|name| Some((name.clone(), self.pass1_of(name)?)));
        let mut out: Vec<(String, Arc<ModuleDecls>)> = modules.collect();
        out.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        out
    }

    /// Pass 1 of the module `name`, when it is not the projection of its completed
    /// declarations.
    pub fn pass1_of(&self, name: &str) -> Option<Arc<ModuleDecls>> {
        let pass1 = self.structural.modules.get(name)?;
        let completed = self.completed.module(name)?;
        (completed.structural() != **pass1).then(|| Arc::clone(pass1))
    }

    /// Pass 1 of the module `name`: what its text declares, without completion.
    pub fn structural_of(&self, name: &str) -> Option<&ModuleDecls> {
        self.structural.modules.get(name).map(|m| &**m)
    }

    /// The declarations summaries and rules resolve names through.
    pub fn completed(&self) -> &ProjectDecls {
        &self.completed
    }

    /// [`Self::completed`], dropping pass 1.
    pub(crate) fn into_completed(self) -> ProjectDecls {
        self.completed
    }

    /// Replace (or add) one module's completed declarations; returns what changed.
    pub fn replace(&mut self, completed: impl Into<Arc<ModuleDecls>>) -> DeclKeys {
        let completed = completed.into();
        let name = completed.module_name.clone();
        if self.completed.module(&name) == Some(&*completed) {
            return DeclKeys::default();
        }
        let before = self.structural.indexes();
        let before_completed = self.completed.indexes();
        let before_stores = self.completed.completed_joins();
        self.structural.replace(completed.structural());
        self.completed.replace(completed);
        self.changed(
            &name,
            Some(&before),
            Some(&before_completed),
            &before_stores,
        )
    }

    /// Forget a deleted module; returns what changed.
    pub fn remove(&mut self, module: &str) -> DeclKeys {
        let before = self.structural.indexes();
        let before_completed = self.completed.indexes();
        let before_stores = self.completed.completed_joins();
        self.structural.remove(module);
        self.completed.remove(module);
        self.changed(
            module,
            Some(&before),
            Some(&before_completed),
            &before_stores,
        )
    }

    /// What changed when `module`'s declarations did: the module, the hierarchy indexes of
    /// pass 1 that differ from `before` (unchanged without it: the module's structure stayed)
    /// and those of the completed declarations that differ from `before_completed` (unchanged
    /// without it: completion named the module's bases as before), and what the joins of the
    /// completed declarations give that differs from `before_stores`: what other modules'
    /// stores change (`ProjectDecls::elsewhere`), and what the modules bind to read-only
    /// container fields (`ProjectDecls::field_values`).
    fn changed(
        &self,
        module: &str,
        before: Option<&Indexes>,
        before_completed: Option<&Indexes>,
        before_stores: &CompletedJoins,
    ) -> DeclKeys {
        let mut out = before.map_or_else(DeclKeys::default, |b| self.structural.index_changes(b));
        if let Some(b) = before_completed {
            out.extend(self.completed.index_changes(b));
        }
        out.insert(KeyKind::Module, module);
        let (elsewhere, field_values, held_values, rebound_owners) = before_stores;
        for key in elsewhere.changes(&self.completed.elsewhere) {
            out.insert(KeyKind::GrownGlobal, &key);
        }
        let now = &self.completed.field_values;
        for key in field_values.keys().chain(now.keys()) {
            if field_values.get(key) != now.get(key) {
                out.insert(KeyKind::ClassFact, &fields::field_key(&key.0, &key.1));
            }
        }
        let now = &self.completed.held_values;
        for key in held_values.keys().chain(now.keys()) {
            if held_values.get(key) != now.get(key) {
                out.insert(KeyKind::ClassFact, &fields::held_key(&key.0, &key.1));
            }
        }
        // The stores of the completed declarations decide some of the owners
        // (`ProjectDecls::rebound_by_store_owners`), also when no base moved.
        let now = &self.completed.rebound_owners;
        for class in names_in_one(rebound_owners, now) {
            out.insert(KeyKind::ReboundOwner, class);
        }
        out
    }
}

/// Complete one edited module against pass 1 of the project, as [`project_decls_for`] does,
/// and update both passes when they changed. Returns what changed (nothing: empty), the
/// module's completed declarations, what the completion read of pass 1, and whether the
/// module's pass 1 changed.
pub(crate) fn update_module_decls(
    input: &ModuleInput<'_>,
    kb: &EffectiveEcosystemKb,
    passes: &mut DeclPasses,
) -> (DeclKeys, Arc<ModuleDecls>, DeclKeys, bool) {
    let name = &input.module_name;
    let (before, completed, reads) = match against_held(input, kb, passes) {
        Against::Held(completed, reads) => {
            return (DeclKeys::default(), Arc::new(completed), reads, false);
        }
        Against::Completed(completed, reads) => (None, completed, reads),
        Against::Restructured(structural) => {
            let before = passes.structural.indexes();
            passes.structural.replace(structural.clone());
            let (completed, reads) = complete_against(input, structural, &passes.structural, kb);
            if passes.completed.module(name) == Some(&completed) {
                return (DeclKeys::default(), Arc::new(completed), reads, true);
            }
            (Some(before), completed, reads)
        }
    };
    let restructured = before.is_some();
    // Completion names a base through the project (`complete_decls`), so the same pass 1 can
    // give a class other bases once a module it imports through changes: the hierarchy of the
    // completed declarations, which rules read, moves without pass 1's.
    let before_completed = (passes.completed.module(name))
        .is_none_or(|held| !same_bases(held, &completed))
        .then(|| passes.completed.indexes());
    let completed = Arc::new(completed);
    let before_stores = passes.completed.completed_joins();
    passes.completed.replace(Arc::clone(&completed));
    let changed = passes.changed(
        name,
        before.as_ref(),
        before_completed.as_ref(),
        &before_stores,
    );
    (changed, completed, reads, restructured)
}

/// Whether two declarations of one module give each of its classes the same bases.
fn same_bases(a: &ModuleDecls, b: &ModuleDecls) -> bool {
    a.classes.len() == b.classes.len()
        && (a.classes.iter())
            .all(|(name, c)| b.classes.get(name).is_some_and(|d| d.bases == c.bases))
}

/// A module's declarations compared with the ones the passes hold.
enum Against {
    /// Both passes hold them: the completed declarations, with what completing them read.
    Held(ModuleDecls, DeclKeys),
    /// Pass 1 holds the structural declarations, the completed ones differ.
    Completed(ModuleDecls, DeclKeys),
    /// The structural declarations differ: completing them needs pass 1 updated first.
    Restructured(ModuleDecls),
}

fn against_held(
    input: &ModuleInput<'_>,
    kb: &EffectiveEcosystemKb,
    passes: &DeclPasses,
) -> Against {
    let name = &input.module_name;
    let structural = structural_decls(input, kb);
    if passes.structural.module(name) != Some(&structural) {
        return Against::Restructured(structural);
    }
    let (completed, reads) = complete_against(input, structural, &passes.structural, kb);
    if passes.completed.module(name) == Some(&completed) {
        Against::Held(completed, reads)
    } else {
        Against::Completed(completed, reads)
    }
}

/// A module's completed declarations and what completing them read, when they are the ones
/// both passes hold ([`update_module_decls`] would change nothing): computed without updating
/// the passes, so modules can be completed side by side.
pub(crate) fn held_module_decls(
    input: &ModuleInput<'_>,
    kb: &EffectiveEcosystemKb,
    passes: &DeclPasses,
) -> Option<(Arc<ModuleDecls>, DeclKeys)> {
    match against_held(input, kb, passes) {
        Against::Held(completed, reads) => Some((Arc::new(completed), reads)),
        Against::Completed(..) | Against::Restructured(_) => None,
    }
}

/// A module's completed declarations against pass 1 without updating it (a `.pyi` stub next to
/// its `.py` implementation, whose declarations win), and, with `track`, what the completion
/// read.
pub(crate) fn own_module_decls(
    input: &ModuleInput<'_>,
    kb: &EffectiveEcosystemKb,
    passes: &DeclPasses,
    track: bool,
) -> (Arc<ModuleDecls>, DeclKeys) {
    let structural = structural_decls(input, kb);
    complete_tracked(input, structural, &passes.structural, kb, track)
}

/// A module's `structural` declarations completed against `pass1`, with what the completion
/// read when `track` is set.
fn complete_tracked(
    input: &ModuleInput<'_>,
    structural: ModuleDecls,
    pass1: &ProjectDecls,
    kb: &EffectiveEcosystemKb,
    track: bool,
) -> (Arc<ModuleDecls>, DeclKeys) {
    let (completed, reads) = if track {
        complete_against(input, structural, pass1, kb)
    } else {
        // Without `track` the completion records nothing.
        let completed = complete_decls(input, structural, pass1, kb);
        (completed, DeclKeys::default())
    };
    (Arc::new(completed), reads)
}

/// [`complete_decls`] with what it read of `pass1`.
fn complete_against(
    input: &ModuleInput<'_>,
    structural: ModuleDecls,
    pass1: &ProjectDecls,
    kb: &EffectiveEcosystemKb,
) -> (ModuleDecls, DeclKeys) {
    pass1.record(|| complete_decls(input, structural, pass1, kb))
}

/// Build the project declarations used for summarization, both passes: the structural
/// declarations of `modules` (plus the pass 1 of `others`, whose completed declarations are
/// known), then Priority 3 attribute types and global types inferred against them. Also returns
/// each module's own completed declarations, with what its completion read when `track` is set.
pub(crate) fn project_decls_for(
    modules: &[ModuleInput<'_>],
    kb: &EffectiveEcosystemKb,
    others: Option<Vec<(PathBuf, Arc<ModuleDecls>)>>,
    track: bool,
) -> (DeclPasses, Vec<(Arc<ModuleDecls>, DeclKeys)>) {
    // The owner of a module name several files share comes last, so its declarations win
    // (`crate::module_precedence`).
    let order = |items: Vec<(PathBuf, Arc<ModuleDecls>)>| {
        let mut items = items;
        items.sort_by(|(a, _), (b, _)| {
            crate::module_precedence(a).cmp(&crate::module_precedence(b))
        });
        items.into_iter().map(|(_, d)| d)
    };
    // A module's structural declarations depend on it and the catalog only (indexed collect:
    // input order).
    let structural: Vec<(PathBuf, Arc<ModuleDecls>)> = modules
        .par_iter()
        .map(|m| (m.path.clone(), Arc::new(structural_decls(m, kb))))
        .collect();
    let others = others.unwrap_or_default();
    let pass1 = ProjectDecls::new(order(
        others
            .iter()
            .map(|(path, d)| (path.clone(), Arc::new(d.structural())))
            .chain(structural.iter().cloned())
            .collect(),
    ));
    // A module's completion depends on it and pass 1 only (indexed collect: input order); a
    // recording keeps the reads of the thread it runs on, so each module records its own.
    let own: Vec<(Arc<ModuleDecls>, DeclKeys)> = modules
        .par_iter()
        .zip(&structural)
        .map(|(m, (_, d))| complete_tracked(m, ModuleDecls::clone(d), &pass1, kb, track))
        .collect();
    let completed = structural
        .iter()
        .zip(&own)
        .map(|((path, _), (d, _))| (path.clone(), Arc::clone(d)));
    let completed = ProjectDecls::new(order(others.into_iter().chain(completed).collect()));
    let passes = DeclPasses {
        structural: pass1,
        completed,
    };
    (passes, own)
}

/// The bases of the class statements outside the module body (in a function or a class body),
/// by the statement's span and in their order (`None`: a base left out). Each is what the value
/// the statement passes is ([`module_read`]): through `module_base` a module-level name, the
/// object of an import in the function, or else an unknown base ([`UNKNOWN_BASE`]): a
/// parameter, a local, a closure cell, or a class-body name of the imported class's name is
/// another value. A statement made more than once (in a `finally` body, once per way out of the
/// `try`) keeps the bases its copies agree on; one they disagree on is unknown.
fn scoped_bases(
    input: &ModuleInput<'_>,
    module_base: &dyn Fn(&str) -> Option<String>,
) -> FxHashMap<Span, Vec<Option<String>>> {
    let ir = input.ir;
    let imports: FxHashMap<Span, String> = input
        .semantic
        .imports
        .iter()
        .filter(|imp| !imp.in_type_checking)
        .filter_map(|imp| Some((imp.span, import_target(imp, input)?)))
        .collect();
    let mut holders: Vec<heki_ir::FunctionId> = ir.class_bases.iter().map(|b| b.0).collect();
    holders.dedup();
    let mut out: FxHashMap<Span, Vec<Option<String>>> = FxHashMap::default();
    for f in holders.into_iter().map(|id| ir.function(id)) {
        if f.is_module_body {
            continue;
        }
        let shape = FnShape::new(f);
        let mut statements: Vec<(VarId, Span, Vec<Option<String>>)> = Vec::new();
        for base in ir.class_base_values(&shape) {
            let value = match module_read(&shape, &imports, base.value) {
                Some(ModuleRead::Name(text)) => module_base(&text),
                Some(ModuleRead::Imported(fqn)) => Some(fqn),
                None => Some(UNKNOWN_BASE.to_owned()),
            };
            match statements.last_mut() {
                Some((class, _, values)) if *class == base.class => values.push(value),
                _ => statements.push((base.class, base.statement.span, vec![value])),
            }
        }
        for (_, span, values) in statements {
            match out.entry(span) {
                std::collections::hash_map::Entry::Vacant(slot) => {
                    slot.insert(values);
                }
                std::collections::hash_map::Entry::Occupied(mut slot) => {
                    for (kept, value) in slot.get_mut().iter_mut().zip(values) {
                        if *kept != value {
                            *kept = Some(UNKNOWN_BASE.to_owned());
                        }
                    }
                }
            }
        }
    }
    out
}

/// What a value of a function holds when a module-level name or an import gives it
/// ([`module_read`]).
enum ModuleRead {
    /// A name of the module, or an attribute of one (`Rule`, `core.Rule`).
    Name(String),
    /// The object an import in the function binds, or an attribute of it.
    Imported(String),
}

/// What `value` of the function `shape` holds when a module-level name or an import gives it,
/// through copies and the origin of a generic alias (`Base[int]`): a name the function loads
/// from the module's globals (in a class body also one the body has not bound there, which
/// Python looks up in the globals), what an import in the function binds (`imports`, by the
/// span of its `Import` instruction), or an attribute of either (`core.Rule`). `None` for any
/// other value: a parameter, a local bound to anything else, a closure cell, a value merged
/// from several paths, a call's result, or a name more than `MAX_ALIAS_SEGMENTS` attributes
/// deep.
fn module_read(
    shape: &FnShape<'_>,
    imports: &FxHashMap<Span, String>,
    value: VarId,
) -> Option<ModuleRead> {
    let loaded_from = |v: VarId| match &shape.inst(v)?.kind {
        InstKind::AttrLoad { obj, .. } | InstKind::SubscriptLoad { obj, .. } => {
            Some(shape.copy_root(*obj))
        }
        _ => None,
    };
    // At most `MAX_ALIAS_SEGMENTS` attribute loads (or a generic alias and one fewer) and the
    // name they start from: a longer chain ends at a load, which names nothing.
    let chain = std::iter::successors(Some(shape.copy_root(value)), |&v| loaded_from(v))
        .take(MAX_ALIAS_SEGMENTS + 1)
        .map(|v| shape.inst(v))
        .collect::<Option<Vec<&Inst>>>()?;
    let (root, loads) = chain.split_last()?;
    // Only the class a generic alias subscripts is its base (`Base[int]`), not an item.
    let attrs = loads
        .iter()
        .skip_while(|i| matches!(i.kind, InstKind::SubscriptLoad { .. }))
        .map(|i| match &i.kind {
            InstKind::AttrLoad { attr, .. } => Some(attr.as_str()),
            _ => None,
        })
        .collect::<Option<Vec<&str>>>()?;
    let dotted = |head: &str| {
        attrs
            .iter()
            .rev()
            .fold(head.to_owned(), |name, attr| format!("{name}.{attr}"))
    };
    match &root.kind {
        InstKind::LoadGlobal { name, .. } => Some(ModuleRead::Name(dotted(name))),
        InstKind::LoadName { name, .. } if shape.f.is_class_body => {
            Some(ModuleRead::Name(dotted(name)))
        }
        InstKind::Import { .. } => Some(ModuleRead::Imported(dotted(imports.get(&root.span)?))),
        _ => None,
    }
}

/// The type parameters of the module-body class `class`, whose resolved bases are `bases`, by
/// name in order: those of its type parameter list (`class Site[T]:`), else those its
/// `Generic[...]` base names, else its `Protocol[...]` base's. `None` for a class whose
/// parameters come from its other bases' arguments, which heki does not follow.
fn class_type_params<'c>(class: &'c ClassInfo, bases: &[String]) -> Option<&'c [String]> {
    if !class.type_params.is_empty() {
        return Some(&class.type_params);
    }
    let passed_to = |names: &[&str]| {
        (class.base_type_args.iter())
            .find(|(i, _)| bases.get(*i).is_some_and(|b| names.contains(&b.as_str())))
            .map(|(_, args)| args.as_slice())
    };
    passed_to(GENERIC_BASES).or_else(|| passed_to(PROTOCOL_BASES))
}

/// [`ClassDecl::container_base`] of the classes the module body makes, into `decls`, once their
/// bases are resolved: a class one statement of the source makes (a statement the body runs on
/// several ways out of a `try` is lowered once per way, with the same bases).
fn container_bases(input: &ModuleInput<'_>, decls: &mut ModuleDecls) {
    let (ir, semantic) = (input.ir, input.semantic);
    let mut statements: FxHashMap<&str, usize> = FxHashMap::default();
    for class in (semantic.classes.iter()).filter(|c| statement_in_module_body(semantic, c)) {
        *statements.entry(class.qualname.as_str()).or_default() += 1;
    }
    let shape = FnShape::new(ir.function(ir.module_fn));
    // Each lowered statement, by the class object it makes: the class and its first container
    // base.
    let mut made: Vec<(VarId, Option<&str>, Option<crate::types::Obj>)> = Vec::new();
    for base in ir.class_base_values(&shape) {
        if made.last().is_none_or(|(class, ..)| *class != base.class) {
            let body = crate::summary::class_body_made(ir, &base.statement.kind);
            let qualname = body.map(|id| ir.function(id).qualname.as_str());
            made.push((base.class, qualname, None));
        }
        if let Some((_, Some(qualname), first @ None)) = made.last_mut() {
            *first = container_base(decls, qualname, &shape, base.value);
        }
    }
    for (_, qualname, first) in made {
        if let Some(qualname) = qualname
            && statements.get(qualname) == Some(&1)
            && let Some(c) = decls.classes.get_mut(qualname)
            && c.container_base.is_none()
        {
            c.container_base = first.map(Box::new);
        }
    }
}

/// The instance of a generic container class with arguments the base `value` of the class
/// `qualname` spells (`defaultdict[str, set[str]]`), read as an annotation of the same text: one
/// of the class the base resolves to.
fn container_base(
    decls: &ModuleDecls,
    qualname: &str,
    shape: &FnShape<'_>,
    value: VarId,
) -> Option<crate::types::Obj> {
    let text = type_names::type_expression_text(shape, decls, value)?;
    let o = decls.resolve_annotation_ty(&text)?.obj()?.clone();
    let resolved = &decls.classes.get(qualname)?.bases;
    (o.args != Args::None && generic(&o.class).is_some() && resolved.contains(&o.class))
        .then_some(o)
}

/// Whether the module body runs the `class` statement `class` itself: the nearest block around
/// it, past a PEP 695 type-parameter scope, is the module's. A class named as a module-level one
/// may be made by a function declaring its name `global` ([`ModuleDecls::made_in`]).
fn statement_in_module_body(semantic: &SemanticModel, class: &ClassInfo) -> bool {
    let scope =
        |id: heki_semantic::ScopeId| semantic.scopes.get(id.0 as usize).filter(|sc| sc.id == id);
    let first = scope(class.scope).and_then(|sc| sc.parent).and_then(scope);
    std::iter::successors(first, |sc| sc.parent.and_then(scope))
        .find(|sc| sc.kind != ScopeKind::TypeParameters)
        .is_some_and(|sc| sc.kind == ScopeKind::Module)
}

/// Pass 1 of a module: what its text declares, as the passes hold it
/// ([`DeclPasses::structural_of`]).
pub fn module_structure(input: &ModuleInput<'_>, kb: &EffectiveEcosystemKb) -> ModuleDecls {
    structural_decls(input, kb)
}

/// Pass 1: imports, classes (bases), functions (signatures) — no inference.
fn structural_decls(input: &ModuleInput<'_>, kb: &EffectiveEcosystemKb) -> ModuleDecls {
    let semantic = input.semantic;
    let module_scope = module_scope(semantic);
    let mut decls = ModuleDecls {
        module_name: input.module_name.clone(),
        is_package: input.is_package,
        test_module: input.test_module,
        ..ModuleDecls::default()
    };
    // Imports a later statement rebinds: `(name, target, end of the import, the rebinding)`.
    let mut shadowed: Vec<(&str, String, u32, u32)> = Vec::new();
    for imp in &semantic.imports {
        if Some(imp.scope) != module_scope {
            continue;
        }
        let Some(target) = import_target(imp, input) else {
            continue;
        };
        if imp.in_type_checking {
            decls
                .type_checking_imports
                .insert(imp.bound_name.clone(), target);
        } else if let Some(at) = imp.rebound_at {
            shadowed.push((&imp.bound_name, target, imp.span.end, at));
        } else {
            decls.imports.insert(imp.bound_name.clone(), target);
        }
    }
    for class in &semantic.classes {
        decls.classes.insert(class.qualname.clone(), Box::default());
    }
    for f in &input.ir.functions {
        if is_summarized_function(f) {
            decls.functions.insert(f.qualname.clone(), Box::default());
        }
    }
    let made_in = made_in(input);
    decls.made_in = (!made_in.is_empty()).then(|| Box::new(made_in));
    let bindings = BodyBindings::of(input, &decls);
    let stores = GlobalStores::of(&input.ir.functions);
    (decls.aliases, decls.alias_paths) = module_aliases(input, &decls, &bindings, &stores);
    // Before the type names: a module global shadows the builtin of its name.
    decls.unknown_globals = unknown_globals(&stores, &decls);
    decls.type_checking_only = type_checking_only(semantic, &stores, &decls);
    type_names::type_names(input, &mut decls);
    let rebound = rebound_imports(input, &stores, &decls);
    decls.rebound_imports = (!rebound.is_empty()).then(|| Box::new(rebound));
    decls.rebound_definitions = rebound_definitions(input, &stores, &decls, &bindings);
    let stars = runtime_star_imports(input);
    let late = late_stars(&decls, &bindings, &stars);
    decls.late_stars = (!late.is_empty()).then(|| Box::new(late));
    decls.pytest = fixtures::PytestDecls::of(input, &decls, &stores).map(Box::new);
    decls.private_members = (decls.classes.keys())
        .chain(decls.functions.keys())
        .any(|qualname| mangling::member_path(qualname).is_some());
    // Qualnames whose every definition is a property getter (a setter, a deleter, or any other
    // function with the same qualname shares its summary).
    let mut getters_only: FxHashMap<&str, bool> = FxHashMap::default();
    for f in input
        .ir
        .functions
        .iter()
        .filter(|f| is_summarized_function(f))
    {
        let getter = f.owner_class_qualname.is_some()
            && f.decorators
                .iter()
                .any(|d| decorators::is(d, &decls, |k| k.getter));
        *getters_only.entry(&f.qualname).or_insert(true) &= getter;
    }
    let as_written = definitions_run_as_written(input.ir, &decls);
    // The module scope's bindings are sorted by name.
    let module_binds = |name: &str| {
        semantic.scopes.first().is_some_and(|sc| {
            sc.bindings
                .binary_search_by(|b| b.name.as_str().cmp(name))
                .is_ok()
        })
    };
    // A base a module-level name gives (`Rule`, `core.Rule`): the class the name resolves to; for
    // a name the module binds that heki names no class for (`Base = declarative_base()`), an
    // unknown base. A name the module does not bind (a builtin heki does not list) is left out.
    let module_base = |decls: &ModuleDecls, text: &str| {
        decls.resolve_dotted(text, false).or_else(|| {
            module_binds(text.split('.').next().unwrap_or(text)).then(|| UNKNOWN_BASE.to_owned())
        })
    };
    let scoped = scoped_bases(input, &|text| module_base(&decls, text));
    let mut type_params: FxHashMap<&str, &[String]> = FxHashMap::default();
    // The qualnames a class statement run before this one made a class of.
    let mut stated: FxHashSet<&str> = FxHashSet::default();
    // Resolve bases, class keywords, and annotations now that local names are known.
    for class in &semantic.classes {
        // A module-level class statement evaluates its bases before it binds its own name: a
        // base named by an import that a later statement (this one, or one after it) rebinds
        // is the imported class (`from pkg.base import Parser`, then `class Parser(Parser)`).
        let imported_here = |name: &str| {
            let at = class.span.start;
            shadowed
                .iter()
                .find(|(n, _, end, rebound)| *n == name && *end < at && at <= *rebound)
                .map(|(_, target, _, _)| target)
        };
        let mut bases: Vec<String> = Vec::new();
        let in_module_body = statement_in_module_body(semantic, class);
        if in_module_body {
            // The module body names its bases through the module's names; an expression
            // (`with_metaclass(Meta)`, `*bases`) is an unknown base.
            bases.extend(class.bases.iter().filter_map(|b| {
                let Some(b) = b else {
                    return Some(UNKNOWN_BASE.to_owned());
                };
                let head = b.split('[').next().unwrap_or(b).trim();
                let (first, rest) = head.split_once('.').unwrap_or((head, ""));
                match imported_here(first) {
                    Some(target) if rest.is_empty() => Some(target.clone()),
                    Some(target) => Some(format!("{target}.{rest}")),
                    None => module_base(&decls, head),
                }
            }));
        } else {
            let values = scoped.get(&class.span).map_or(&[][..], Vec::as_slice);
            // A starred base (`*bases`) gives classes at a place among the bases heki does not
            // track, and a statement heki did not lower (in a function too large to model) bases
            // it does not know: an unknown base first.
            if values.len() < class.bases.len() {
                bases.push(UNKNOWN_BASE.to_owned());
            }
            bases.extend(values.iter().flatten().cloned());
        }
        let mut unknown_base = false;
        for (i, base) in bases.iter_mut().enumerate() {
            // A library class imported by another of its names is the class the catalog lists.
            if let Some(class) = kb.class_aliases.get(base.as_str()) {
                base.clone_from(class);
            }
            if base == UNKNOWN_BASE {
                *base = format!(
                    "{UNKNOWN_BASE} {}.{} {i}>",
                    decls.module_name, class.qualname
                );
                // A base heki names no class for has an unknown metaclass.
                unknown_base = true;
            }
        }
        let keyword = |name: &str| {
            class
                .keywords
                .iter()
                .find(|(k, _)| k == name)
                .map(|(_, v)| v.as_str())
        };
        let metaclass_text = keyword("metaclass");
        let metaclass = metaclass_text.and_then(|m| decls.resolve_dotted(m, false));
        // `type` is no name the module binds: it stays the builtin unless the module rebinds it.
        // A mapping of keywords heki does not read (`**options`) may pass `metaclass`.
        let unpacks_keywords = keyword("**").is_some();
        let custom_metaclass = unknown_base
            || unpacks_keywords
            || metaclass_text.is_some_and(|text| {
                !matches!(
                    metaclass.as_deref().unwrap_or(text),
                    "type" | "builtins.type" | "abc.ABCMeta"
                )
            });
        let frozen_keyword = keyword("frozen").and_then(bool_literal);
        let flag = |name: &str| {
            keyword(name).map_or(PassedFlag::Absent, |v| {
                bool_literal(v).map_or(PassedFlag::Unread, PassedFlag::Literal)
            })
        };
        let (kw_only_keyword, init_keyword) = (flag("kw_only"), flag("init"));
        let passes_keywords = class.keywords.iter().any(|(k, _)| k != "metaclass");
        let regex_engine = model_setting(input.source, class, &decls, "regex_engine");
        let model_frozen = model_setting(input.source, class, &decls, "frozen");
        // PEP 728: `extra_items=Never` closes a `TypedDict` as `closed=True` does.
        let extra_items_never = keyword("extra_items")
            .and_then(|v| decls.resolve_dotted(v, false))
            .is_some_and(|t| NEVER_TYPES.contains(&t.as_str()));
        let closed_keyword = keyword("closed")
            .map(|v| bool_literal(v) == Some(true))
            .or(extra_items_never.then_some(true));
        let opens_typed_dict_keys = class.keywords.iter().any(|(k, _)| {
            !matches!(k.as_str(), "metaclass" | "closed" | "total")
                && !(extra_items_never && k == "extra_items")
        });
        if in_module_body && let Some(params) = class_type_params(class, &bases) {
            type_params.insert(&class.qualname, params);
        }
        let mut members: BTreeSet<String> = class.methods.iter().cloned().collect();
        // A name the body declares `global` / `nonlocal` is no member, even when assigned.
        let body = semantic
            .scopes
            .get(class.scope.0 as usize)
            .filter(|sc| sc.id == class.scope);
        members.extend(body.into_iter().flat_map(|sc| {
            sc.bindings
                .iter()
                .filter(|b| {
                    !sc.global_decls.contains(&b.name) && !sc.nonlocal_decls.contains(&b.name)
                })
                .map(|b| b.name.clone())
        }));
        // The entry the first pass made for every class statement.
        let c = decls.classes.entry(class.qualname.clone()).or_default();
        // A class statement under `if TYPE_CHECKING:` never runs. One the module body runs on
        // every path replaces the classes the statements before it made.
        let runs = !semantic.in_type_checking(class.span.start);
        let again = runs && !stated.insert(class.qualname.as_str());
        let replaces =
            again && in_module_body && bindings.always_binds_at(&class.name, class.span.start);
        if replaces {
            c.other_bases.clear();
        }
        if again && !replaces && c.bases != bases {
            c.other_bases.push(std::mem::replace(&mut c.bases, bases));
        } else {
            c.bases = bases;
        }
        c.metaclass = metaclass;
        c.custom_metaclass = custom_metaclass;
        c.unpacks_keywords = unpacks_keywords;
        c.frozen_keyword = frozen_keyword;
        c.kw_only_keyword = kw_only_keyword;
        c.init_keyword = init_keyword;
        c.passes_keywords = passes_keywords;
        c.regex_engine = regex_engine;
        c.model_frozen = model_frozen;
        c.closed_keyword = closed_keyword;
        c.opens_typed_dict_keys = opens_typed_dict_keys;
        c.members = members;
    }
    // Class-body annotations without a value, and what methods set or annotate on `self`.
    let mut param_attrs: FxHashMap<&str, BTreeMap<Box<str>, Option<u8>>> = FxHashMap::default();
    let mut note_param = |class: &str, attr: &str, annotation: &str| {
        let Some((class, params)) = type_params.get_key_value(class) else {
            return;
        };
        let Some(at) = params.iter().position(|p| p == unquote(annotation)) else {
            return;
        };
        let at = u8::try_from(at).ok();
        let attrs = param_attrs.entry(class).or_default();
        attrs
            .entry(Box::from(attr))
            .and_modify(|seen| {
                if *seen != at {
                    *seen = None;
                }
            })
            .or_insert(at);
    };
    for f in &input.ir.functions {
        if f.is_class_body {
            if let Some(c) = decls.classes.get_mut(&f.qualname) {
                for a in f
                    .local_annotations
                    .iter()
                    .filter(|a| !a.target.contains('.'))
                {
                    note_param(&f.qualname, &a.target, &a.annotation);
                    c.members.insert(a.target.clone());
                }
            }
            continue;
        }
        let (Some(owner), Some(first)) = (&f.owner_class_qualname, f.params.first()) else {
            continue;
        };
        if f.has_decorator(&["staticmethod", "classmethod"], heki_ast::Branches::Any) {
            continue;
        }
        let Some(c) = decls.classes.get_mut(owner) else {
            continue;
        };
        let prefix = format!("{}.", first.name);
        for a in &f.local_annotations {
            let Some(attr) = a.target.strip_prefix(&prefix) else {
                continue;
            };
            if !attr.contains('.') {
                note_param(owner, attr, &a.annotation);
                c.members.insert(attr.to_owned());
            }
        }
        let self_vars = self_aliases(f, first.var);
        for inst in f.blocks.iter().flat_map(|b| &b.insts) {
            if let InstKind::AttrStore { obj, attr, .. } = &inst.kind
                && self_vars.contains(obj)
            {
                c.members.insert(attr.clone());
            }
        }
    }
    for (qualname, c) in &mut decls.classes {
        if let Some(attrs) = param_attrs.remove(qualname.as_str()) {
            c.param_attrs = (attrs.into_iter())
                .filter_map(|(attr, at)| Some((attr, at?)))
                .collect();
        }
    }
    container_bases(input, &mut decls);
    class_properties(input, &mut decls);
    // PEP 681 `dataclass_transform` on a decorator function: any definition (an overload or the
    // implementation) carries it ([`Transform::join`]).
    let mut transforms: FxHashMap<&str, Option<Transform>> = FxHashMap::default();
    for f in input
        .ir
        .functions
        .iter()
        .filter(|f| is_summarized_function(f))
    {
        let resolve = |name: &str| decls.resolve_dotted(name, true);
        let t = f
            .decorators
            .iter()
            .find_map(|d| transform_decorator(d, &resolve));
        let slot = transforms.entry(&f.qualname).or_insert(None);
        *slot = Transform::join(slot.take(), t);
    }
    // Definitions sharing a qualname (a property's setter, conditional definitions) must agree.
    let mut returned_params: FxHashMap<&str, Option<HandedBack>> = FxHashMap::default();
    let mut cells = forwarded::Cells::new(input.ir);
    let mut returned_imports: FxHashMap<&str, Option<Box<str>>> = FxHashMap::default();
    let import_targets = import_statement_targets(input);
    for f in input
        .ir
        .functions
        .iter()
        .filter(|f| is_summarized_function(f))
    {
        let returned = returned_param(f, &mut cells, &decls);
        returned_params
            .entry(&f.qualname)
            .and_modify(|r| {
                if *r != returned {
                    *r = None;
                }
            })
            .or_insert(returned);
        let imported = returned_import(f, &decls, &import_targets);
        returned_imports
            .entry(&f.qualname)
            .and_modify(|r| {
                if *r != imported {
                    *r = None;
                }
            })
            .or_insert(imported);
    }
    // The return annotation of a property's getter (its setter shares the qualname).
    let mut getter_types: FxHashMap<&str, Ty> = FxHashMap::default();
    for f in &input.ir.functions {
        if is_summarized_function(f)
            && f.owner_class_qualname.is_some()
            && (f.decorators.iter()).any(|d| decorators::is(d, &decls, |k| k.getter))
            && let Some(t) = f
                .return_annotation
                .as_deref()
                .and_then(|a| decls.resolve_signature_ty(f, a))
        {
            getter_types.entry(&f.qualname).or_insert(t);
        }
    }
    // `FunctionDecl::decorator_objects`: every definition of the name must have one.
    let mut decorator_objects: FxHashMap<&str, Option<Vec<DecoratorObjects>>> =
        FxHashMap::default();
    for f in input
        .ir
        .functions
        .iter()
        .filter(|f| is_summarized_function(f))
    {
        let objects = replacing_decorator_objects(f, &decls);
        let slot = (decorator_objects.entry(&f.qualname)).or_insert_with(|| Some(Vec::new()));
        match slot {
            Some(definitions) if !objects.is_empty() => definitions.push(objects),
            _ => *slot = None,
        }
    }
    // `FunctionDecl::call_arguments` and `hands_call_on`, joined over the definitions.
    let mut call_arguments: FxHashMap<&str, CallArguments> = FxHashMap::default();
    let mut hands_call_on: FxHashMap<&str, Option<HandsCallOn>> = FxHashMap::default();
    let decorator_scopes = DecoratorScopes::of(input.ir);
    for f in (input.ir.functions.iter()).filter(|f| is_summarized_function(f) && !is_overload(f)) {
        let arguments = CallArguments::of(f, input.ir, &decls, &decorator_scopes);
        let slot = call_arguments.entry(&f.qualname).or_default();
        *slot = std::mem::take(slot).joined(arguments);
        let hands = HandsCallOn::of(f, input.ir, &decls);
        (hands_call_on.entry(&f.qualname))
            .and_modify(|seen| *seen = seen.filter(|s| Some(*s) == hands))
            .or_insert(hands);
    }
    let captured_params = crate::infer::captured_params(input.ir);
    let differing = differing_definitions(input.ir, &decls);
    let flags_differing = differing_flag_defaults(input.ir);
    let overloaded: FxHashSet<&str> = (input.ir.functions.iter())
        .filter(|f| is_summarized_function(f) && is_overload(f))
        .map(|f| f.qualname.as_str())
        .collect();
    // The `Callable[[A, B], R]` parameters of the last definition of each name, as its decl.
    let mut callable_params: BTreeMap<&str, Vec<CallableAnnotation>> = BTreeMap::new();
    let type_variables = std::cell::OnceCell::new();
    // Whether the last definition of each name is identity-typed, as its decl.
    let mut identity: BTreeMap<&str, bool> = BTreeMap::new();
    // The defaults of each name that name module globals, as its decl. `None` once two
    // definitions differ: the summary joins what every definition changes, so a default of one
    // definition handed for the change of another would name a global neither changes.
    let mut default_globals: BTreeMap<&str, Option<DefaultParams>> = BTreeMap::new();
    // The classes the annotations of each method name, `None` once two definitions differ.
    let mut signature_classes: BTreeMap<&str, Option<SignatureClasses>> = BTreeMap::new();
    // The literal defaults every definition of each name past the `typing.overload` signatures
    // gives alike, as its decl: the summary joins what every definition does, so a default only
    // one definition gives, bound for a call that may run another, would name what neither does
    // for it (`def drop(obj, name="data")` beside `def drop(obj, name="path")`).
    let mut common_defaults: FxHashMap<&str, Vec<(u8, ArgFact)>> = FxHashMap::default();
    for f in &input.ir.functions {
        if !is_summarized_function(f) {
            continue;
        }
        let is_staticmethod = f.has_decorator(&["staticmethod"], heki_ast::Branches::Any);
        let (readonly_params, mutable_params) = param_accesses(f, &decls);
        let decl = FunctionDecl {
            is_async: matches!(f.kind, FunctionKind::Async | FunctionKind::AsyncGenerator),
            is_staticmethod,
            is_classmethod: f.has_decorator(&["classmethod"], heki_ast::Branches::Any),
            is_method: f.owner_class_qualname.is_some(),
            return_type: f
                .return_annotation
                .as_deref()
                .and_then(|a| decls.resolve_signature_ty(f, a)),
            type_predicate: f
                .return_annotation
                .as_deref()
                .and_then(|a| decls.type_predicate(f, a)),
            param_names: f.params.iter().map(|p| p.name.clone()).collect(),
            positional_params: count_u8(
                f.params
                    .iter()
                    .take_while(|p| !p.kw_only && !p.is_vararg && !p.is_kwarg),
            ),
            positional_only: count_u8(f.params.iter().filter(|p| p.pos_only)),
            required_positional: count_u8(
                f.params
                    .iter()
                    .take_while(|p| !p.kw_only && !p.is_vararg && !p.is_kwarg && !p.has_default),
            ),
            required_keyword_only: f
                .params
                .iter()
                .filter(|p| p.kw_only)
                .take(8)
                .enumerate()
                .filter(|(_, p)| !p.has_default)
                .fold(0, |mask, (j, _)| mask | 1 << j),
            named_params: count_u8(f.params.iter().filter(|p| !p.is_vararg && !p.is_kwarg)),
            has_varargs: f.params.iter().any(|p| p.is_vararg),
            has_kwargs: f.params.iter().any(|p| p.is_kwarg),
            defaults: f
                .params
                .iter()
                .enumerate()
                .filter_map(|(i, p)| {
                    let fact = crate::guards::literal_fact(p.default.as_ref()?)?;
                    Some((u8::try_from(i).ok()?, fact))
                })
                .collect(),
            is_generator: is_generator_function(f, &decls),
            called_as_defined: is_called_as_defined(f, &decls),
            runs_as_written: as_written.contains(f.qualname.as_str()),
            definitions_differ: differing.contains(f.qualname.as_str()),
            flag_defaults_differ: flags_differing.contains(f.qualname.as_str()),
            overloaded: overloaded.contains(f.qualname.as_str()),
            is_property: getters_only[f.qualname.as_str()],
            readonly_params,
            mutable_params,
            transform: transforms[f.qualname.as_str()].clone(),
            offloaded_by: None,
            decorator_objects: (decorator_objects[f.qualname.as_str()].clone())
                .map(Vec::into_boxed_slice),
            call_arguments: (call_arguments.get(f.qualname.as_str()).cloned()).unwrap_or_default(),
            hands_call_on: hands_call_on.get(f.qualname.as_str()).copied().flatten(),
            is_abstract: crate::is_abstract_method(&f.decorators),
            property_type: getter_types.get(f.qualname.as_str()).cloned(),
            returns_param: match &returned_params[f.qualname.as_str()] {
                Some(HandedBack::Param(param, attr)) => Some((*param, attr.clone())),
                _ => None,
            },
            returns_entry: match &returned_params[f.qualname.as_str()] {
                Some(HandedBack::Entry(entry)) => Some(Box::new(entry.clone())),
                _ => None,
            },
            forwards: match &returned_params[f.qualname.as_str()] {
                Some(HandedBack::Forwarded(forwards)) => Some(forwards.clone()),
                _ => None,
            },
            returned_import: returned_imports[f.qualname.as_str()].clone(),
            returns: None,
            state_keys: StateKeys::Open,
            captured_params: captured_params
                .get(f.qualname.as_str())
                .map(|c| Box::new(c.clone())),
            calls_params: 0,
            awaits_params: 0,
            handing: None,
            passes_params: 0,
            calls_members: None,
        };
        if !is_overload(f) {
            (common_defaults.entry(&f.qualname))
                .and_modify(|common| common.retain(|d| decl.defaults.contains(d)))
                .or_insert_with(|| decl.defaults.clone());
        }
        decls.functions.insert(f.qualname.clone(), Box::new(decl));
        callable_params.insert(&f.qualname, callable_params_of(f, &decls));
        let typed = identity_annotation(f).is_some_and(|annotation| {
            let variables =
                type_variables.get_or_init(|| type_names::type_variables(input, &decls));
            (annotation.split(|c: char| !(c.is_alphanumeric() || c == '_')))
                .any(|name| variables.contains(name))
        });
        identity.insert(&f.qualname, typed);
        let globals: DefaultParams = (input.ir.default_globals_of(f.id))
            .map(|(param, name)| (param, name.into()))
            .collect();
        (default_globals.entry(&f.qualname))
            .and_modify(|seen| {
                if seen.as_ref() != Some(&globals) {
                    *seen = None;
                }
            })
            .or_insert(Some(globals));
        if f.owner_class_qualname.is_some() {
            let found = signature_classes_of(f, &decls);
            (signature_classes.entry(&f.qualname))
                .and_modify(|seen| {
                    if seen.as_ref() != found.as_ref() {
                        *seen = None;
                    }
                })
                .or_insert(found);
        }
    }
    for (qualname, common) in common_defaults {
        if let Some(decl) = decls.functions.get_mut(qualname)
            && decl.defaults.len() != common.len()
        {
            decl.defaults = common;
        }
    }
    decls.add_callable_annotations(callable_params.into_values().flatten());
    let identity: Box<[Box<str>]> = (identity.into_iter())
        .filter(|(_, typed)| *typed)
        .map(|(qualname, _)| qualname.into())
        .collect();
    if !identity.is_empty() {
        decls.sparse.get_or_insert_with(Box::default).identity_typed = identity;
    }
    let default_globals: Box<[DefaultGlobals]> = (default_globals.into_iter())
        .filter_map(|(qualname, params)| Some((qualname, params?)))
        .filter(|(_, params)| !params.is_empty())
        .map(|(qualname, params)| DefaultGlobals {
            qualname: qualname.into(),
            params,
        })
        .collect();
    if !default_globals.is_empty() {
        decls
            .sparse
            .get_or_insert_with(Box::default)
            .default_globals = default_globals;
    }
    let signature_classes: Box<[SignatureClasses]> =
        signature_classes.into_values().flatten().collect();
    if !signature_classes.is_empty() {
        decls
            .sparse
            .get_or_insert_with(Box::default)
            .method_signature_classes = signature_classes;
    }
    handed::record(input.ir, &mut decls, &captured_params);
    readonly_metadata(input, &mut decls);
    decls.small_globals = input.ir.constants.displays.clone();
    decls.calls_setstate = stores::calls_setstate(input);
    decls.exports = stores::exported_names(input);
    let star_imports: Box<[String]> = stars.into_iter().map(|(_, module)| module).collect();
    decls.star_imports = (!star_imports.is_empty()).then_some(star_imports);
    let names = ImportNames {
        globals: &decls.imports,
        statements: &import_targets,
    };
    let (grown, rebound, getattr_loads) = foreign_grown_globals(input, &names, &decls, kb);
    let path_changes = package_paths::path_changes(input, &decls, &names);
    (
        decls.grown_globals,
        decls.rebound_globals,
        decls.getattr_loads,
    ) = (grown, rebound, getattr_loads);
    decls.getattr_rebinds = input.ir.constants.getattr_rebinds;
    decls.path_changes = (!path_changes.is_empty()).then(|| Box::new(path_changes));
    attr_displays(input, &mut decls);
    // `init_step` reads which `def`s of a class body run (`ClassDecl::defined_on`).
    class_body_facts(input, &mut decls);
    len_caps(input, &mut decls);
    init_containers::init_containers(input, &mut decls);
    chained_methods::chained_methods(input, &mut decls, kb);
    let rebinding = class_attrs_rebound(input, &decls, &import_targets, kb);
    for (class, attr) in rebinding.rebound {
        if let Some(c) = decls.classes.get_mut(&class) {
            c.rebound_attrs.insert(attr);
        }
    }
    for (class, names) in rebinding.swaps {
        if let Some(c) = decls.classes.get_mut(&class) {
            c.own_class_swaps = names;
        }
    }
    decls.str_constants = str_constants(input, &decls, &stores);
    decls.literal_constants = literal_constants(input, &decls);
    decls.file_constants = file_constants(input, &decls, &stores);
    decls.object_sentinels = sentinels::object_sentinels(input, &decls);
    sentinels::named_attrs(input, &mut decls);
    fields::init_fields(input, &mut decls);
    decls.copy_registrations = sentinels::copy_registrations(input, &decls);
    decls.abc_registrations = sentinels::abc_registrations(input, &decls);
    returns::record_return_facts(input, &mut decls, kb);
    getattr_exports::record(input, &mut decls, kb);
    decls
}

/// `ModuleDecls::grown_globals`: the loads of an imported module's global (`cfg.QUEUE`, or
/// `QUEUE` after `from cfg import QUEUE`) whose object a function may grow, and the globals
/// it stores into or deletes on an imported module (`cfg.QUEUE = []`, also through a call:
/// [`attr_calls`]), decided by the shared `heki_ir` facts ([`FnIndex::grown_vars`]); those
/// stores and deletes alone (`ModuleDecls::rebound_globals`, which a test module's leave out of
/// the first); and the loads of an imported
/// module's `__getattr__` (`ModuleDecls::getattr_loads`).
fn foreign_grown_globals(
    input: &ModuleInput<'_>,
    imports: &ImportNames<'_>,
    module: &ModuleDecls,
    kb: &EffectiveEcosystemKb,
) -> (BTreeSet<String>, BTreeSet<String>, BTreeSet<String>) {
    let mut out = BTreeSet::new();
    let mut rebound = BTreeSet::new();
    let mut getattr_loads = BTreeSet::new();
    for f in &input.ir.functions {
        let ix = FnIndex::new(f, &input.ir.constants);
        let mut loads: Vec<(VarId, String)> = Vec::new();
        for (holder, attr) in attr_calls(input, &ix, imports, module, kb) {
            let holder = match holder {
                CallHolder::Var(obj) => imported_fqn(&ix, imports, obj, 0),
                CallHolder::Dotted(holder) => Some(holder),
            };
            if let Some(holder) = holder {
                rebound.insert(format!("{holder}.{attr}"));
            }
        }
        for inst in f.blocks.iter().flat_map(|b| &b.insts) {
            match &inst.kind {
                InstKind::AttrStore { obj, attr, .. } | InstKind::AttrDelete { obj, attr } => {
                    if let Some(module) = imported_fqn(&ix, imports, *obj, 0) {
                        rebound.insert(format!("{module}.{attr}"));
                    }
                }
                InstKind::MethodCall { recv, method, .. } if method == "__getattr__" => {
                    if let Some(module) = imported_fqn(&ix, imports, *recv, 0) {
                        getattr_loads.insert(format!("{module}.__getattr__"));
                    }
                }
                kind => {
                    if let Some(dst) = kind.dst()
                        && matches!(
                            kind,
                            InstKind::LoadGlobal { .. }
                                | InstKind::LoadName { .. }
                                | InstKind::Import { .. }
                                | InstKind::AttrLoad { .. }
                        )
                        && let Some(fqn) = imported_fqn(&ix, imports, dst, 0)
                    {
                        if fqn.ends_with(".__getattr__") {
                            getattr_loads.insert(fqn.clone());
                        }
                        loads.push((dst, fqn));
                    }
                }
            }
        }
        if loads.is_empty() {
            continue;
        }
        let grown = ix.grown_vars();
        out.extend(
            loads
                .into_iter()
                .filter(|(v, _)| grown.contains(v))
                .map(|(_, fqn)| fqn),
        );
    }
    // A test's store or patch never runs in production: the display stays fixed there.
    if !input.test_module {
        out.extend(rebound.iter().cloned());
    }
    (out, rebound, getattr_loads)
}

/// The attributes the function of `ix` binds again or deletes by name through a call, by
/// holder: by a builtin (`setattr(obj,
/// "attr", v)`, `delattr(obj, "attr")`, `object.__setattr__(obj, "attr", v)`,
/// `obj.__setattr__("attr", v)`, also `builtins.setattr`), as [`stores::attr_op`] recognizes
/// them before inference, and by a patch call of the catalog ([`patches::patch_writes`]:
/// `monkeypatch.setattr(api, "run", f)`, `mock.patch("pkg.api.run")` whether a `with`, a
/// `start()` or a decorator of the function applies it, [`patches::decorator_writes`]), which
/// binds the name as the assignment does while the patch lasts. A builtin is read by its name
/// where the module does not bind it (`imports` are the module's runtime imports), a name by a
/// string literal, the receiver of a patch call by the import it names or as the class of the
/// fixture a parameter of that name receives (`monkeypatch`, `mocker`), with the classes of
/// its attributes the catalog lists (`mocker.patch.object`). `obj.attr = v` and `del
/// obj.attr` are instructions of their own.
fn attr_calls<'f>(
    input: &ModuleInput<'_>,
    ix: &FnIndex<'f>,
    imports: &ImportNames<'_>,
    module: &ModuleDecls,
    kb: &EffectiveEcosystemKb,
) -> Vec<(CallHolder, String)> {
    const SPELLINGS: &[&str] = &["setattr", "delattr", "__setattr__", "__delattr__"];
    let insts = || ix.f.blocks.iter().flat_map(|b| &b.insts);
    let constants = &input.ir.constants;
    let mut globals = imports.globals.clone();
    for builtin in ["setattr", "delattr", "object"] {
        if !constants.dynamic && !constants.shadowed.contains(builtin) {
            globals
                .entry(builtin.to_owned())
                .or_insert_with(|| format!("builtins.{builtin}"));
        }
    }
    let names = ImportNames {
        globals: &globals,
        statements: imports.statements,
    };
    let literal = |v: VarId| match ix.shape.inst(ix.shape.copy_root(v)).map(|i| &i.kind) {
        Some(InstKind::Const {
            literal: ConstLiteral::Str(s),
            ..
        }) => Some(s.as_str()),
        _ => None,
    };
    let mut out = Vec::new();
    let calls: Vec<(&InstKind, VarId)> = insts()
        .filter_map(|i| match &i.kind {
            InstKind::Call {
                callee,
                callee_var: Some(v),
                ..
            } if SPELLINGS.contains(&callee.rsplit('.').next().unwrap_or(callee)) => {
                Some((&i.kind, *v))
            }
            InstKind::MethodCall { method, recv, .. } if SPELLINGS.contains(&method.as_str()) => {
                Some((&i.kind, *recv))
            }
            _ => None,
        })
        .collect();
    if !calls.is_empty() {
        let vals: FxHashMap<VarId, Val> = calls
            .iter()
            .filter_map(|(_, v)| Some((*v, Val::Ref(imported_fqn(ix, &names, *v, 0)?))))
            .collect();
        let named = |v: VarId| match literal(v) {
            Some(s) => stores::AttrName::Named(Cow::Owned(s.to_owned())),
            None => stores::AttrName::Unknown,
        };
        for (kind, _) in &calls {
            if let Some(
                stores::AttrOp::Store {
                    obj,
                    name: stores::AttrName::Named(attr),
                    ..
                }
                | stores::AttrOp::Delete {
                    obj,
                    name: stores::AttrName::Named(attr),
                },
            ) = stores::attr_op(kind, |v| vals.get(&v), named)
            {
                out.push((CallHolder::Var(obj), attr.into_owned()));
            }
        }
    }
    let class_of = |v: VarId| patch_receiver(ix, &names, kb, v);
    for inst in insts() {
        let (rows, args, kwargs): (Vec<&heki_kb::Patch>, _, _) = match &inst.kind {
            InstKind::Call {
                callee_var: Some(v),
                args,
                kwargs,
                star_from: None,
                ..
            } => {
                let row = imported_fqn(ix, &names, *v, 0).and_then(|s| kb.patch(&s));
                (row.into_iter().collect(), args, kwargs)
            }
            InstKind::MethodCall {
                recv,
                method,
                args,
                kwargs,
                star_from: None,
                ..
            } => match class_of(*recv) {
                Some(class) => {
                    let row = kb.patch(&format!("{class}.{method}"));
                    (row.into_iter().collect(), args, kwargs)
                }
                // A receiver of a class heki cannot name before inference may be a patcher
                // under another name (`swap(mp)`, `MonkeyPatch.context() as mp`): every row of
                // the method's name, which only costs certainty where it is none.
                None => {
                    let rows = (kb.patches.iter())
                        .filter(|(symbol, _)| symbol.rsplit('.').next() == Some(method))
                        .map(|(_, row)| row)
                        .collect();
                    (rows, args, kwargs)
                }
            },
            _ => continue,
        };
        let kwargs: Vec<(Option<&str>, VarId)> =
            kwargs.iter().map(|(k, v)| (k.as_deref(), *v)).collect();
        let string = |v: VarId| literal(v).map(|s| Some(s.to_owned()));
        for patch in rows {
            for write in patches::patch_writes(patch, args, &kwargs, string) {
                let patches::PatchWrite::Attr { holder, name, .. } = write else {
                    continue;
                };
                let name = match name {
                    patches::Name::Arg(v) => literal(v).map(str::to_owned),
                    name => name.named(),
                };
                let holder = match holder {
                    patches::Holder::Arg(v) => Some(CallHolder::Var(v)),
                    patches::Holder::Dotted(d) => Some(CallHolder::Dotted(d)),
                    patches::Holder::Unknown => None,
                };
                if let (Some(holder), Some(name)) = (holder, name) {
                    out.push((holder, name));
                }
            }
        }
    }
    for write in patches::decorator_writes::<VarId>(module, kb, &ix.f.decorators) {
        if let (false, patches::Holder::Dotted(holder), Some(name)) =
            (write.items, write.holder, write.name)
        {
            out.push((CallHolder::Dotted(holder), name));
        }
    }
    out
}

/// The object holding an attribute a call stores ([`attr_calls`]).
enum CallHolder {
    /// An argument of the call.
    Var(VarId),
    /// A dotted name: the object part of a patch's string target, or a decorator's holder
    /// resolved at module scope.
    Dotted(String),
}

/// The symbol of what `v` holds when it receives a patch call, before inference: an import
/// ([`imported_fqn`]), the class of the fixture a parameter of the function named so receives
/// (`monkeypatch`, `mocker`; a fixture of the project overriding the name makes this an
/// over-approximation, which only costs certainty), and the class the catalog gives an
/// attribute of one (`mocker.patch`).
fn patch_receiver(
    ix: &FnIndex<'_>,
    imports: &ImportNames<'_>,
    kb: &EffectiveEcosystemKb,
    v: VarId,
) -> Option<String> {
    if let Some(fqn) = imported_fqn(ix, imports, v, 0) {
        return Some(fqn);
    }
    let fixture_class = |v: VarId| {
        let root = ix.shape.copy_root(v);
        let param = ix.f.params.iter().find(|p| p.var == root)?;
        kb.fixture_class(&param.name)
    };
    if let Some(class) = fixture_class(v) {
        return Some(class.to_owned());
    }
    match &ix.shape.inst(ix.shape.copy_root(v))?.kind {
        InstKind::AttrLoad { obj, attr, .. } => {
            (kb.attribute_type(fixture_class(*obj)?, attr)).map(str::to_owned)
        }
        _ => None,
    }
}

/// What a module's runtime imports bind, for [`imported_fqn`].
struct ImportNames<'d> {
    /// The module-level names they bind once the module has run ([`ModuleDecls::imports`]).
    globals: &'d BTreeMap<String, String>,
    /// What each import statement binds, by its span: those of a function too, whose names are
    /// the function's own.
    statements: &'d FxHashMap<Span, String>,
}

/// What each runtime import statement of the module binds, by its span ([`import_target`]).
fn import_statement_targets(input: &ModuleInput<'_>) -> FxHashMap<Span, String> {
    (input.semantic.imports.iter())
        .filter(|imp| !imp.in_type_checking)
        .filter_map(|imp| Some((imp.span, import_target(imp, input)?)))
        .collect()
}

/// The fqn `v` names through this module's runtime imports (`cfg`, `cfg.QUEUE`), through
/// copies and attribute loads: a global read by the module-level name an import binds, and the
/// value of an import statement, of the module body or of a function (`import cfg` in a
/// function), by what that statement binds.
fn imported_fqn(
    ix: &FnIndex<'_>,
    imports: &ImportNames<'_>,
    v: VarId,
    depth: u32,
) -> Option<String> {
    if depth > 8 {
        return None;
    }
    let inst = ix.shape.inst(v)?;
    match &inst.kind {
        InstKind::Copy { src, .. } => imported_fqn(ix, imports, *src, depth + 1),
        InstKind::LoadGlobal { name, .. } | InstKind::LoadName { name, .. } => {
            imports.globals.get(name).cloned()
        }
        InstKind::Import { .. } => imports.statements.get(&inst.span).cloned(),
        InstKind::AttrLoad { obj, attr, .. } => {
            imported_fqn(ix, imports, *obj, depth + 1).map(|m| format!("{m}.{attr}"))
        }
        _ => None,
    }
}

/// `ClassDecl::attr_displays` of the module's classes: the stores of their bodies and methods
/// (through `self`), and their in-place changes, decided by the shared `heki_ir` facts.
fn attr_displays(input: &ModuleInput<'_>, decls: &mut ModuleDecls) {
    for f in &input.ir.functions {
        let (owner, selfs) = if f.is_class_body {
            (f.qualname.as_str(), FxHashSet::default())
        } else {
            match (&f.owner_class_qualname, f.params.first()) {
                (Some(owner), Some(p))
                    if is_summarized_function(f)
                        && !f.has_decorator(
                            &["staticmethod", "classmethod"],
                            heki_ast::Branches::Any,
                        ) =>
                {
                    (owner.as_str(), self_aliases(f, p.var))
                }
                _ => continue,
            }
        };
        // The semantic model declares every class the IR has (one AST).
        if let Some(class) = decls.classes.get_mut(owner) {
            note_function_attrs(input, f, &selfs, &mut class.attr_displays);
        }
    }
}

/// The pydantic callables whose length cap constructing an instance validates: a field
/// specifier (`Field(max_length=3)`) and a constrained list type (`conlist(str, max_length=3)`).
const PYDANTIC_LEN_CAPS: &[&str] = &[
    "pydantic.Field",
    "pydantic.fields.Field",
    "pydantic.conlist",
    "pydantic.types.conlist",
];

/// The keywords of [`PYDANTIC_LEN_CAPS`] that cap a length: `max_items` is pydantic 1's name,
/// which pydantic 2's `Field` still reads.
const LEN_CAP_KEYWORDS: &[&str] = &["max_length", "max_items"];

/// The subscripted names an annotation may wrap a capped type in and still type the field
/// with it ([`heki_ast::CapCall::heads`]): `Annotated[list[str], Field(max_length=3)]`,
/// `Optional[conlist(str, max_length=3)]`.
const CAP_WRAPPERS: &[&str] = &[
    "typing.Annotated",
    "typing_extensions.Annotated",
    "typing.Optional",
    "typing_extensions.Optional",
];

/// The pydantic classes a model derives from, whose configuration [`ProjectDecls::held_len`]
/// reads.
const PYDANTIC_MODELS: &[&str] = &["pydantic.BaseModel", "pydantic.main.BaseModel"];

/// The sequence classes whose instances no code changes in place ([`ProjectDecls::held_len`]).
const IMMUTABLE_SEQUENCES: &[&str] = &[
    "builtins.tuple",
    "builtins.frozenset",
    "builtins.str",
    "builtins.bytes",
];

/// `ClassDecl::field_len_caps` and `ClassDecl::init_len_caps` of the module's classes: the cap
/// of a pydantic `Field(...)` or `conlist(...)` an annotated statement of a class body types
/// the field with ([`heki_ast::len_cap_calls`]: its value, its annotation, inside
/// `Annotated[...]` or `Optional[...]`), an integer literal or a module constant
/// ([`heki_ir::ModuleConstants::ints`]) the class body does not bind, and the attributes a
/// `__post_init__` caps through `self` at every return. Any other cap is `CheckedLen::Unread`.
fn len_caps(input: &ModuleInput<'_>, decls: &mut ModuleDecls) {
    let init_names = init_names(input);
    for f in &input.ir.functions {
        if f.is_class_body {
            let members = decls.classes.get(&f.qualname).map(|c| &c.members);
            let imported = |dotted: &str, among: &[&str]| {
                let head = dotted.split('.').next().unwrap_or(dotted);
                // A name the class body binds is no import.
                if members.is_some_and(|m| m.contains(head)) {
                    return false;
                }
                (decls.fixed_import_dotted(dotted)).is_some_and(|fqn| among.contains(&fqn.as_str()))
            };
            let value = |cap: heki_ast::CapValue| match cap {
                heki_ast::CapValue::Int(n) => CheckedLen::At(n),
                // A name the class body binds is that binding.
                heki_ast::CapValue::Name(name) => (members.is_none_or(|m| !m.contains(&name)))
                    .then(|| input.ir.constants.ints.get(&name))
                    .flatten()
                    .map_or(CheckedLen::Unread, |n| {
                        CheckedLen::At(u32::try_from((*n).max(0)).unwrap_or(u32::MAX))
                    }),
                heki_ast::CapValue::Other => CheckedLen::Unread,
            };
            let mut caps: Vec<(Box<str>, CheckedLen, bool)> = Vec::new();
            for a in (f.local_annotations.iter()).filter(|a| !a.target.contains('.')) {
                // A type the module names through `Annotated[...]` metadata, whose validator may
                // cap the field at a length heki does not read.
                let resolve = |head: &str| decls.resolve_dotted(head, true);
                if let Some(head) = head_of(&a.annotation, &resolve)
                    && head.args.is_none()
                    && members.is_none_or(|m| !m.contains(head.head))
                    && decls.metadata_type_names.contains(head.head)
                {
                    caps.push((a.target.as_str().into(), CheckedLen::Unread, false));
                }
                // A module input built from other text than its IR (a unit test's) holds no
                // statement there.
                let Some(text) = input.source.get(a.span.start as usize..a.span.end as usize)
                else {
                    continue;
                };
                if !LEN_CAP_KEYWORDS.iter().any(|k| text.contains(k)) {
                    continue;
                }
                let defaulted = heki_ast::unchecked_default(text, LEN_CAP_KEYWORDS);
                for call in heki_ast::len_cap_calls(text, LEN_CAP_KEYWORDS) {
                    let read = imported(&call.callee, PYDANTIC_LEN_CAPS)
                        && call.heads.iter().all(|h| imported(h, CAP_WRAPPERS));
                    if read {
                        caps.push((a.target.as_str().into(), value(call.cap), defaulted));
                    }
                }
            }
            caps.sort_by(|a, b| a.0.cmp(&b.0));
            // A `def __init__` only type checkers see is none of the class's own.
            let own_init = members.is_some_and(|m| m.contains("__init__"))
                && (decls.classes.get(&f.qualname))
                    .is_none_or(|c| c.defined_on("__init__") != DefinedOn::NoPath);
            let step = init_step(f, own_init, init_names.get(f.qualname.as_str()), decls);
            if let Some(class) = decls.classes.get_mut(&f.qualname) {
                class.field_len_caps = caps.into();
                class.init_step = step.map(Box::new);
            }
            continue;
        }
        let (Some(owner), Some(receiver)) = (&f.owner_class_qualname, f.params.first()) else {
            continue;
        };
        if f.name != "__post_init__"
            || f.has_decorator(&["staticmethod", "classmethod"], heki_ast::Branches::Any)
        {
            continue;
        }
        let caps = FnIndex::new(f, &input.ir.constants).attr_len_caps_at_returns(receiver.var);
        if let Some(class) = decls.classes.get_mut(owner) {
            class.init_len_caps = (caps.into_iter())
                .map(|(attr, cap)| (attr.into_boxed_str(), cap))
                .collect();
        }
    }
}

/// By class qualname, what the `__init__` methods of the class name: `(__init__,
/// __post_init__)` (`super().__init__(...)`, `self.__post_init__()`), for [`init_step`].
fn init_names<'i>(input: &'i ModuleInput<'_>) -> FxHashMap<&'i str, (bool, bool)> {
    let mut out: FxHashMap<&str, (bool, bool)> = FxHashMap::default();
    for f in &input.ir.functions {
        let Some(owner) = f
            .owner_class_qualname
            .as_deref()
            .filter(|_| f.name == "__init__")
        else {
            continue;
        };
        let names = |name: &str| {
            (f.blocks.iter().flat_map(|b| &b.insts)).any(|i| match &i.kind {
                InstKind::MethodCall { method, .. } => method == name,
                InstKind::Call { callee, .. } => callee.rsplit('.').next() == Some(name),
                InstKind::AttrLoad { attr, .. } => attr == name,
                _ => false,
            })
        };
        let entry = out.entry(owner).or_default();
        entry.0 |= names("__init__");
        entry.1 |= names("__post_init__");
    }
    out
}

/// `ClassDecl::init_step` of the class whose body is `body`, which has an `__init__` of its own
/// when `own_init`, whose `def __init__` methods name what `names` says ([`init_names`]; `None`
/// when the body binds `__init__` to another value). A stdlib `@dataclass` keeps an `__init__`
/// of the class's own and adds none with `init=False`; another decorator of the standard
/// library leaves the `__init__` alone.
fn init_step(
    body: &IrFunction,
    own_init: bool,
    names: Option<&(bool, bool)>,
    decls: &ModuleDecls,
) -> Option<InitStep> {
    let mut step = match (own_init, names) {
        (false, _) => None,
        (true, Some(&(false, false))) => Some(InitStep::Own),
        (true, Some(&(true, false))) => Some(InitStep::NamesInit),
        (true, _) => Some(InitStep::Open),
    };
    for d in &body.decorators {
        let (head, args) = decorator_parts(d);
        let made = match decls.resolve_dotted(head, true).as_deref() {
            Some("dataclasses.dataclass")
                if own_init || keyword_bool(args, "init") == Some(false) =>
            {
                continue;
            }
            Some("dataclasses.dataclass") if sentinels::init_left_on(args) => {
                InitStep::StdDataclass
            }
            Some("pydantic.dataclasses.dataclass") if !own_init => InitStep::PydanticDataclass,
            Some(fqn)
                if fqn != "dataclasses.dataclass"
                    && fqn
                        .rsplit_once('.')
                        .is_some_and(|(m, _)| heki_env::is_stdlib_module(m)) =>
            {
                continue;
            }
            _ => InitStep::Open,
        };
        step = step.max(Some(made));
    }
    step
}

/// Whether the class `fqn`, which is no project class, runs no length check a subclass
/// declares: `object`, or a class of the standard library, which calls no `__post_init__`
/// and validates no field specifier.
fn runs_no_subclass_check(fqn: &str) -> bool {
    PLAIN_BASES.contains(&fqn)
        || (fqn.rsplit_once('.'))
            .is_some_and(|(m, _)| m == "builtins" || heki_env::is_stdlib_module(m))
}

/// The cap `caps` (`ClassDecl::field_len_caps`, `ClassDecl::init_len_caps`) lists for `attr`:
/// of two (`Annotated[list[str], Field(max_length=3)] = Field(max_length=5)`), both hold.
fn len_cap<'c>(
    caps: impl IntoIterator<Item = (&'c str, CheckedLen)>,
    attr: &str,
) -> Option<CheckedLen> {
    (caps.into_iter().filter(|(a, _)| *a == attr))
        .map(|(_, cap)| cap)
        .reduce(CheckedLen::both)
}

/// Whether the class `c` outside the project defines no `__new__` (CPython 3.9 to 3.15): `abc.ABC`,
/// `Generic`, and the collection ABCs ([`heki_kb::CONTAINER_ABCS`]). A `NamedTuple` base is a
/// tuple, made by `tuple.__new__`.
fn defines_no_new(c: &str) -> bool {
    (PLAIN_BASES.contains(&c) && !NAMED_TUPLE_BASES.contains(&c))
        || heki_kb::CONTAINER_ABCS.contains(&c)
}

/// External bases whose instances read the attributes of their subclasses as plain ones: a
/// `NamedTuple`'s fields are tuple items, and `Generic` adds only type parameters.
const PLAIN_BASES: &[&str] = &[
    "object",
    "builtins.object",
    // `abc.ABC` defines no attribute but empty `__slots__`, and its metaclass `abc.ABCMeta`
    // installs no descriptor.
    "abc.ABC",
    "typing.NamedTuple",
    "typing_extensions.NamedTuple",
    "typing.Generic",
    "typing_extensions.Generic",
];

/// Whether `base`, a class outside the project that a project class derives from, may bind
/// members of its instances that heki does not read: any class but `object`, a plain base
/// ([`PLAIN_BASES`]), a builtin type or a `typing` base standing for one ([`runtime_builtin`]),
/// and a standard-library class of the container families ([`ContainerFamily`]), whose
/// instances a value of the family's builtin may be under R2 too (`collections.OrderedDict`).
fn unread_base(base: &str) -> bool {
    !(PLAIN_BASES.contains(&base)
        || base.starts_with("builtins.")
        || runtime_builtin(base).is_some()
        || ContainerFamily::of(base).is_some())
}

/// Whether `base`, a class outside the project that a project class derives from
/// ([`unread_base`]), may bind `name` on its instances. A standard-library class does only where
/// its stubs declare the name, on it or along its MRO, or where they cannot tell: a member of
/// `object`, whose override the stubs leave out when it keeps `object`'s signature
/// (`Enum.__repr__`) and which a metaclass of the standard library may set (`EnumType` sets
/// `__str__` and `__format__`), and the constructors and hooks the rows never hold
/// ([`SKIPPED_METHODS`]). Any other class, a bundled library's too, may bind any name.
fn library_base_may_bind(kb: &EffectiveEcosystemKb, base: &str, name: &str) -> bool {
    let stubs = kb.stubs();
    let read = stubs.source(base).is_none() && stubs.holds_class(base);
    !read
        || SKIPPED_METHODS.contains(&name)
        || stubs.declares(base, name)
        || stubs.declares("builtins.object", name)
}

/// The names a project class deriving from a library class replaces what the library method
/// `symbol` runs by binding ([`ProjectDecls::replaces_delegate`]): those the catalog says the
/// method looks up on the instance (`heki_kb::EcosystemEntry::delegates_to`), and, where the
/// catalog tells states of the class apart (a client's transport,
/// `heki_kb::EffectiveEcosystemKb::states_of`), the constructor, which sets the state with
/// arguments heki does not read, and the method itself, whose override runs the library's
/// through `super()` on such an instance.
fn replaceable_names<'k>(kb: &'k EffectiveEcosystemKb, symbol: &'k str) -> Vec<&'k str> {
    let mut names: Vec<&str> = kb.delegates_of(symbol).map(String::as_str).collect();
    if let Some((library, method)) = symbol.rsplit_once('.')
        && kb.states_of(library).next().is_some()
    {
        names.extend(["__init__", "__new__", method]);
    }
    names
}

/// The classes a member of a type names: the class of the instance, and those of a generic
/// container's items or a future's result (one level: `list[Model]`,
/// `dict[str, Model]`, `tuple[A, B]`, `list[A | B]`; `dict[str, list[Model]]` names `str` and
/// `list`).
fn ty_classes(obj: &Obj, out: &mut Vec<String>) {
    out.push(obj.class.clone());
    let items: Vec<&Elem> = match &obj.args {
        // The named objects a field holds are no classes of instances, nor is what calling
        // a callable gives, nor are the arguments of a class with type parameters, which only
        // the reads of its attributes take.
        Args::None | Args::Fields(_) | Args::Returns(_) | Args::TypeArgs(_) => Vec::new(),
        Args::Items(e) | Args::Result(e) => vec![e.as_ref()],
        Args::Map(k, v) => vec![k.as_ref(), v.as_ref()],
        Args::Tuple(es) => es.iter().collect(),
    };
    for item in items {
        if let Elem::Of(inner) = item {
            out.extend(inner.members().iter().map(|o| o.class.clone()));
        }
    }
}

/// The methods that decide what a copy of `depth` makes of an instance in place of copying its
/// attributes ([`ProjectDecls::copy_of`]): `__deepcopy__` for `copy.deepcopy`, `__copy__` for
/// `copy.copy`, and the methods of pickling both fall back to.
fn copy_hooks(depth: CopyDepth) -> [&'static str; 5] {
    let own = match depth {
        CopyDepth::Deep => "__deepcopy__",
        CopyDepth::Shallow => "__copy__",
    };
    [
        own,
        "__reduce__",
        "__reduce_ex__",
        "__getstate__",
        "__setstate__",
    ]
}

/// The bases outside the project known to define none of the [`COPY_HOOKS`], `__getattr__`, or
/// `__getattribute__`, and no metaclass other than `type` / `abc.ABCMeta`.
const HOOKLESS_BASES: &[&str] = &[
    "object",
    "builtins.object",
    "typing.Generic",
    "typing_extensions.Generic",
    "abc.ABC",
];

/// The field specifiers whose call in a class body declares a field and leaves no descriptor.
const FIELD_SPECIFIERS: &[&str] = &[
    "field",
    "dataclasses.field",
    "attr.ib",
    "attr.attrib",
    "attr.field",
    "attrs.field",
];

/// `ClassDecl::code_attrs`, `ClassDecl::body_attrs`, `ClassDecl::value_attrs`,
/// `ClassDecl::class_vars` and `ClassDecl::body_value_kinds` of the module's classes, from their
/// bodies.
fn class_body_facts(input: &ModuleInput<'_>, decls: &mut ModuleDecls) {
    for f in input.ir.functions.iter().filter(|f| f.is_class_body) {
        let names = class_body_names(input, decls, f);
        let resolve = |name: &str| decls.resolve_dotted(name, true);
        let class_vars: BTreeSet<&str> = (f.local_annotations.iter())
            .filter(|a| !a.target.contains('.'))
            .filter(|a| qualifiers(&a.annotation, &resolve).0.class_var)
            .map(|a| a.target.as_str())
            .collect();
        let class_vars = class_vars.into_iter().map(Box::from).collect();
        // The semantic model declares every class the IR has (one AST).
        if let Some(class) = decls.classes.get_mut(&f.qualname) {
            class.code_attrs = names.code_attrs;
            class.body_attrs = names.bound.into_iter().map(Box::from).collect();
            class.value_attrs = names.values.always;
            class.possible_replacements = names.possible_replacements;
            class.bound_definitions = names.bound_definitions;
            class.unsure_definitions = names.unsure_definitions;
            class.alternative_values = names.values.alternatives;
            class.class_vars = class_vars;
            class.body_value_kinds = names.value_kinds;
        }
    }
}

/// What [`class_body_names`] finds of a class body.
struct BodyNames {
    /// The names it binds or loads that may run code when read on an instance.
    code_attrs: BTreeSet<String>,
    /// The names it binds.
    bound: BTreeSet<String>,
    possible_replacements: Box<[Box<str>]>,
    bound_definitions: BoundDefinitions,
    unsure_definitions: Box<[(Box<str>, DefinedOn)]>,
    /// The bindings that replace later definitions ([`ClassDecl::value_attrs`]).
    values: BodyValues,
    /// The builtin classes of what it binds its names to ([`ClassDecl::body_value_kinds`]).
    value_kinds: Box<[BuiltinKind]>,
}

/// Collect possible bindings for namespace lookup and definite values for method lookup in
/// the same pass over the class body.
fn class_body_names(input: &ModuleInput<'_>, decls: &ModuleDecls, f: &IrFunction) -> BodyNames {
    let mut code_attrs = BTreeSet::new();
    let mut bound = BTreeSet::new();
    let mut points: BTreeMap<&str, Vec<(BlockId, usize)>> = BTreeMap::new();
    let mut kinds = Vec::new();
    // `vars()`, `exec` and the other frame introspection may bind any name of the namespace.
    let mut kinds_known = f.a1_hazards.is_empty();
    let ix = FnIndex::new(f, &input.ir.constants);
    let shape = &ix.shape;
    // Keep names even after a method overwrites the assignment. A later
    // conditional definition of the same name can make the writer uncertain.
    let mut possible_replacements = BTreeMap::new();
    // The live definitions of each method name, in order, each with its statement.
    let mut definitions: BTreeMap<&str, Vec<(BlockId, usize, Span)>> = BTreeMap::new();
    // The method names the body defines in blocks that never run (`if TYPE_CHECKING:`).
    let mut unrun = BTreeSet::new();
    let mut discarded_fields = BTreeSet::new();
    let dataclass = decls.classes.get(&f.qualname).and_then(|c| c.dataclass);
    let insts = f
        .blocks
        .iter()
        .flat_map(|b| b.insts.iter().enumerate().map(|(i, inst)| (b.id, i, inst)));
    for (block, at, inst) in insts {
        if let InstKind::Delete {
            name,
            global: false,
            nonlocal: false,
            ..
        } = &inst.kind
            && ix.decided().is_live(block)
        {
            possible_replacements.insert(name.as_str(), true);
        }
        let Some(name) = inst
            .kind
            .dst()
            .and_then(|d| f.var_name(d))
            .filter(|n| !n.starts_with('.'))
        else {
            continue;
        };
        let value = match &inst.kind {
            InstKind::Copy { src, .. } => shape.inst(shape.copy_root(*src)).map(|i| &i.kind),
            kind => Some(kind),
        };
        let plain = match value {
            Some(
                InstKind::Const { .. }
                | InstKind::AllocBuiltin { .. }
                | InstKind::DictLiteral { .. },
            ) => true,
            Some(InstKind::Call { callee, kwargs, .. })
                if FIELD_SPECIFIERS.contains(&callee.as_str()) =>
            {
                // A dataclass removes the field specifier itself. Only a concrete
                // default establishes a replacement in the class namespace.
                let kept = dataclass == Some(Dataclass::Defaults)
                    && decls.resolve_dotted(callee, false).as_deref() == Some("dataclasses.field")
                    && kwargs.iter().any(|(key, v)| {
                        key.as_deref() == Some("default")
                            && matches!(
                                shape.inst(shape.copy_root(*v)).map(|i| &i.kind),
                                Some(InstKind::Const { .. })
                            )
                    });
                if !kept {
                    discarded_fields.insert(name);
                }
                true
            }
            _ => false,
        };
        if !plain {
            code_attrs.insert(name.to_owned());
        }
        // A load names the variable it defines after the name it reads.
        let binds = !matches!(
            inst.kind,
            InstKind::LoadGlobal { .. } | InstKind::LoadDeref { .. } | InstKind::LoadCell { .. }
        );
        if binds && !matches!(inst.kind, InstKind::LoadName { .. }) {
            bound.insert(name.to_owned());
            // The copy binding a private method under its mangled name shares the
            // definition's span. An assignment of a method to an alias has its own.
            let method = match value {
                Some(InstKind::MakeClosure {
                    func_id: Some(id), ..
                }) => {
                    let function = input.ir.function(*id);
                    (!function.is_class_body && function.span == inst.span).then_some(function)
                }
                _ => None,
            };
            if let Some(method) = method {
                if ix.decided().is_live(block) {
                    (definitions.entry(name).or_default()).push((block, at, method.span));
                } else {
                    unrun.insert(name);
                }
                if let Some(replaced) = possible_replacements.get_mut(name) {
                    // Only the entry block precedes all branches. A local
                    // handler could let the class finish without the binding.
                    // The class can shadow a decorator the module imports.
                    *replaced = block != BlockId(0)
                        || f.block(block).exc_target.is_some()
                        || !method.decorators.is_empty();
                }
            } else if ix.decided().is_live(block) {
                possible_replacements.insert(name, true);
            }
            if plain {
                points.entry(name).or_default().push((block, at));
            }
        }
        if kinds_known && binds {
            match member_value(input, decls, name, value) {
                MemberValue::NoMember => {}
                MemberValue::Of(kind) if kinds.contains(&kind) => {}
                MemberValue::Of(kind) => kinds.push(kind),
                MemberValue::Unknown => kinds_known = false,
            }
        }
    }
    let value_kinds = match kinds_known {
        true => (BuiltinKind::ALL.into_iter())
            .filter(|k| kinds.contains(k))
            .collect(),
        false => Box::default(),
    };
    // Another binding may install a descriptor. A `del` also leaves a load in `code_attrs`.
    points.retain(|name, _| !code_attrs.contains(*name) && !discarded_fields.contains(*name));
    // Every normal exit passes the entry block: a `def` elsewhere (under an `if`, in a `try` a
    // handler can leave) may leave its name unbound.
    let entered = |&(block, ..): &(BlockId, usize, Span)| {
        block == BlockId(0) && f.block(block).exc_target.is_none()
    };
    let unsure: Vec<(&str, Vec<(BlockId, usize)>)> = (definitions.iter())
        .filter(|(_, defs)| !defs.iter().any(entered))
        .map(|(name, defs)| (*name, defs.iter().map(|&(b, at, _)| (b, at)).collect()))
        .collect();
    let mut values = if points.is_empty() && unsure.is_empty() {
        BodyValues::default()
    } else {
        bound_on_every_path(&ix, points, unsure)
    };
    let unrun = unrun
        .into_iter()
        .filter(|name| !definitions.contains_key(name));
    let mut unsure_definitions = std::mem::take(&mut values.defined_on_some_paths);
    unsure_definitions.extend(unrun.map(|name| (Box::from(name), DefinedOn::NoPath)));
    unsure_definitions.sort_by(|(a, _), (b, _)| a.cmp(b));
    // The definitions of a name in one block are adjacent, in order: the last one of a block
    // replaces the others there.
    let bound_definitions = (definitions.into_iter())
        .filter(|(_, defs)| defs.len() > 1)
        .map(|(name, defs)| {
            let left_bound = |&(i, &(block, ..)): &(usize, &(BlockId, usize, Span))| {
                f.block(block).exc_target.is_some()
                    || defs.get(i + 1).is_none_or(|&(next, ..)| next != block)
            };
            let spans = defs.iter().enumerate().filter(left_bound);
            (
                Box::from(name),
                spans.map(|(_, &(.., span))| span).collect(),
            )
        })
        .collect();
    BodyNames {
        code_attrs,
        bound,
        possible_replacements: possible_replacements
            .into_iter()
            .filter(|(_, replaced)| *replaced)
            .map(|(name, _)| Box::from(name))
            .collect(),
        bound_definitions,
        unsure_definitions: unsure_definitions.into(),
        values,
        value_kinds,
    }
}

/// By method name, sorted: the spans of the definitions a class body may leave bound
/// ([`ClassDecl::bound_definitions`]).
type BoundDefinitions = Box<[(Box<str>, Box<[Span]>)]>;

/// Two sorted groups of names, one per arm. Storing the arms keeps the number of
/// names linear even if both arms bind many different attributes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct AlternativeValues([Box<[Box<str>]>; 2]);

#[derive(Default)]
struct BodyValues {
    always: Box<[Box<str>]>,
    alternatives: Box<[AlternativeValues]>,
    /// The methods of the `def`s asked about that some path finishes the body without.
    defined_on_some_paths: Vec<(Box<str>, DefinedOn)>,
}

/// Which paths through a class body bind a method its `def`s define
/// ([`ClassDecl::defined_on`]): a lookup along the MRO goes on past the class on the others.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum DefinedOn {
    /// Every path that finishes the body.
    Every,
    /// Some paths only (a `def` under `if sys.platform == "win32":`).
    SomePaths,
    /// No path: every `def` is in a block that never runs (`if TYPE_CHECKING:`).
    NoPath,
}

/// A single binding can dominate the normal exit, or several can cover it together (both
/// sides of an `if`, or a `try` and its handler). If the class body's budget runs out, keep
/// the later definition in scope, and take the `def`s of `defs` (each name's, by statement) for
/// ones some path finishes the body without.
fn bound_on_every_path(
    ix: &FnIndex<'_>,
    points: BTreeMap<&str, Vec<(BlockId, usize)>>,
    defs: Vec<(&str, Vec<(BlockId, usize)>)>,
) -> BodyValues {
    let budget = Budget::of_function("heki_effect::resolver::bound_on_every_path", ix.f);
    let paths = Paths::new(ix, &PathReader::ir(), &budget);
    // All single-point queries share the body's dominators.
    let one = |&at: &(BlockId, usize)| {
        paths.on_every_return(at, Progress::Returned) == Answer::Known(Must::Every)
    };
    let every = |at: &[(BlockId, usize)]| {
        paths
            .on_every_return_passes_one_of(at, Progress::Returned)
            .open_means(false)
    };
    let mut always = Vec::new();
    let mut groups: FxHashMap<BlockId, (usize, Vec<Box<str>>)> = FxHashMap::default();
    for (name, at) in points {
        if at.iter().any(one) || at.len() > 1 && every(&at) {
            always.push(Box::from(name));
        } else if !budget.spent() {
            for (block, i) in at {
                let (last, names) = groups.entry(block).or_default();
                *last = (*last).max(i);
                names.push(Box::from(name));
            }
        }
    }
    let mut alternatives = Vec::new();
    if groups.len() > 1 {
        for block in ix.f.blocks.iter().take_while(|_| !budget.spent()) {
            if let Terminator::Branch { then_bb, else_bb, .. } = block.terminator
                && let Some((left, _)) = groups.get(&then_bb)
                && let Some((right, _)) = groups.get(&else_bb)
                // Passing the last store in a block passes every earlier store in it.
                && every(&[(then_bb, *left), (else_bb, *right)])
            {
                let names = [then_bb, else_bb].map(|id| {
                    groups
                        .remove(&id)
                        .expect("distinct branch arms")
                        .1
                        .into_boxed_slice()
                });
                alternatives.push(AlternativeValues(names));
            }
        }
    }
    let defined_on_some_paths = (defs.into_iter())
        .filter(|(_, at)| !(at.iter().any(one) || at.len() > 1 && every(at)))
        .map(|(name, _)| (Box::from(name), DefinedOn::SomePaths))
        .collect();
    BodyValues {
        always: always.into_boxed_slice(),
        alternatives: alternatives.into_boxed_slice(),
        defined_on_some_paths,
    }
}

/// What one binding of a class-body name makes of the members of an enumeration
/// ([`ClassDecl::body_value_kinds`]).
enum MemberValue {
    /// The name is no member: a function the body defines, undecorated or made a descriptor by
    /// its decorator, or a name the enumeration reserves.
    NoMember,
    /// A member whose value is an instance of the builtin class.
    Of(BuiltinKind),
    /// A member whose value heki gives no builtin class (a call, a name of another scope,
    /// `None`), also one a nested class, a `type` statement or a function under any other
    /// decorator makes.
    Unknown,
}

fn member_value(
    input: &ModuleInput<'_>,
    decls: &ModuleDecls,
    name: &str,
    value: Option<&InstKind>,
) -> MemberValue {
    if enum_reserved_name(name) {
        return MemberValue::NoMember;
    }
    let kind = match value {
        Some(InstKind::Const { literal, .. }) => literal.builtin_kind(),
        Some(InstKind::AllocBuiltin { kind, .. }) => Some(*kind),
        Some(InstKind::DictLiteral { .. }) => Some(BuiltinKind::Dict),
        Some(InstKind::MakeClosure {
            func_id: Some(id), ..
        }) => {
            let child = input.ir.function(*id);
            if !child.is_class_body && def_binds_descriptor(decls, &child.decorators) {
                return MemberValue::NoMember;
            }
            None
        }
        _ => None,
    };
    kind.map_or(MemberValue::Unknown, MemberValue::Of)
}

/// The decorators whose result is a descriptor, or a `nonmember` the enumeration unwraps,
/// whatever they wrap ([`def_binds_descriptor`]).
const DESCRIPTOR_DECORATORS: &[&str] = &[
    "builtins.staticmethod",
    "builtins.classmethod",
    "builtins.property",
    "functools.cached_property",
    "enum.property",
    "types.DynamicClassAttribute",
    "enum.nonmember",
];

/// Whether a `def` of a class body with these decorators (outermost first) binds its name to a
/// descriptor, which an enumeration leaves as it is instead of making it a member: no
/// decorator, or an outermost one of [`DESCRIPTOR_DECORATORS`] by the symbol it is bound to
/// ([`ModuleDecls::decorator_symbol`]). Any other decorator may return an object that is no
/// descriptor (`def numeric(fn): return 42`), which becomes a member; `member` makes one on
/// purpose.
fn def_binds_descriptor(decls: &ModuleDecls, decorators: &[String]) -> bool {
    let Some(outermost) = decorators.first() else {
        return true;
    };
    !outermost.contains('(')
        && decls
            .decorator_symbol(outermost)
            .is_some_and(|s| DESCRIPTOR_DECORATORS.contains(&s.as_str()))
}

/// Whether the enumeration machinery reserves the class-body name `name`, which then makes no
/// member: a `__dunder__` or `_sunder_` name, as the `enum` module tells them.
/// The data type an enumeration of the method resolution order `mro` mixes in, which its
/// members are instances of ([`ENUM_MIXINS`]).
fn enum_mixin(mro: &[String]) -> Option<&'static str> {
    mro.iter()
        .find_map(|c| ENUM_MIXINS.iter().find(|(m, _)| m == c).map(|(_, t)| *t))
}

fn enum_reserved_name(name: &str) -> bool {
    let b = name.as_bytes();
    let n = b.len();
    let dunder =
        n > 4 && name.starts_with("__") && name.ends_with("__") && b[2] != b'_' && b[n - 3] != b'_';
    let sunder = n > 2 && b[0] == b'_' && b[1] != b'_' && b[n - 1] == b'_' && b[n - 2] != b'_';
    dunder || sunder
}

/// [`attr_displays`] of one class body or method (`selfs`: the variables holding `self`).
fn note_function_attrs(
    input: &ModuleInput<'_>,
    f: &IrFunction,
    selfs: &FxHashSet<VarId>,
    map: &mut BTreeMap<String, Option<SmallDisplay>>,
) {
    let ix = FnIndex::new(f, &input.ir.constants);
    let grown = ix.grown_vars();
    for bb in &f.blocks {
        for (i, inst) in bb.insts.iter().enumerate() {
            match &inst.kind {
                // A class attribute: `attr = [...]` in the class body.
                InstKind::Copy { dst, src } if f.is_class_body => {
                    if let Some(attr) = f.var_name(*dst).filter(|n| !n.starts_with('.')) {
                        note_attr(map, attr, ix.stored_display(*src, (bb.id, i)));
                    }
                }
                InstKind::AttrStore { obj, attr, value } if selfs.contains(obj) => {
                    note_attr(map, attr, ix.stored_display(*value, (bb.id, i)));
                }
                InstKind::AttrDelete { obj, attr } if selfs.contains(obj) => {
                    note_attr(map, attr, None);
                }
                InstKind::AttrLoad { dst, obj, attr }
                    if selfs.contains(obj) && grown.contains(dst) =>
                {
                    note_attr(map, attr, None);
                }
                _ => {}
            }
        }
    }
}

/// Record one store (`Some`: of a small display) or change (`None`) of `attr`.
fn note_attr(
    map: &mut BTreeMap<String, Option<SmallDisplay>>,
    attr: &str,
    event: Option<SmallDisplay>,
) {
    let Some(slot) = map.get_mut(attr) else {
        map.insert(attr.to_owned(), event);
        return;
    };
    *slot = match (slot.take(), event) {
        (Some(mut a), Some(b)) => {
            a.len = a.len.max(b.len);
            for k in b.kinds {
                if !a.kinds.contains(&k) {
                    a.kinds.push(k);
                }
            }
            Some(a)
        }
        _ => None,
    };
}

/// The length of `items`, saturated to `u8` (positions past 255 never bind exactly).
fn count_u8<T>(items: impl Iterator<Item = T>) -> u8 {
    u8::try_from(items.count()).unwrap_or(u8::MAX)
}

/// [`ModuleDecls::str_constants`]: the module-level names bound exactly once in the module and
/// the class-body names declared `ClassVar` or `Final` (`typing` / `typing_extensions`, also
/// subscripted) bound exactly once in the class body, each to a string literal or to another
/// name (`constant_source`), and the module-level names bound to a tuple display of those
/// (`tuple_source`). A module-level literal is the text of one of the module's constants
/// (`heki_ir::ModuleConstants::strs`), shared with it, and a name those leave out is no
/// constant; a module-level name bound to another module's constant is one only where the
/// module's IR fixes it too (`heki_ir::ModuleConstants::imported`: not in a loop, before a star
/// import, or where `exec` or `globals()` may rebind it). A name stored twice (`global KEY` in a function, two branches) or deleted is no
/// constant, and neither is a name an import statement binds: it resolves through the imports.
/// A class attribute the module also stores or deletes outside the class body
/// (`ClassDecl::rebound_attrs`) is none either.
fn str_constants(
    input: &ModuleInput<'_>,
    decls: &ModuleDecls,
    module_stores: &GlobalStores<'_>,
) -> BTreeMap<String, StrConstant> {
    let resolve = |name: &str| decls.resolve_dotted(name, true);
    // A module body reads an imported name as a copy of its `Import`.
    let imports: FxHashMap<Span, String> = input
        .semantic
        .imports
        .iter()
        .filter_map(|imp| Some((imp.span, import_target(imp, input)?)))
        .collect();
    let fixed_import = |name: &str| input.ir.constants.imported.contains(name);
    let mut out = BTreeMap::new();
    for f in input
        .ir
        .functions
        .iter()
        .filter(|f| f.is_module_body || f.is_class_body)
    {
        let declared: FxHashMap<&str, Qualifiers> = f
            .local_annotations
            .iter()
            .filter(|a| !a.target.contains('.'))
            .map(|a| (a.target.as_str(), qualifiers(&a.annotation, &resolve).0))
            .collect();
        let insts = || f.blocks.iter().flat_map(|b| &b.insts);
        // A module body binds a global by storing it; a class body binds a name as a named copy.
        let bindings: Vec<(&str, VarId)> = insts()
            .filter_map(|inst| match &inst.kind {
                InstKind::StoreGlobal { name, value } if f.is_module_body => {
                    Some((name.as_str(), *value))
                }
                InstKind::Copy { dst, src } if f.is_class_body => Some((f.var_name(*dst)?, *src)),
                _ => None,
            })
            .collect();
        let mut class_stores: FxHashMap<&str, usize> = FxHashMap::default();
        if f.is_class_body {
            for (name, _) in &bindings {
                *class_stores.entry(name).or_default() += 1;
            }
            for inst in insts() {
                if let InstKind::Delete { name, .. } = &inst.kind {
                    *class_stores.entry(name.as_str()).or_default() += 1;
                }
            }
        }
        let defs: FxHashMap<VarId, &Inst> =
            insts().filter_map(|i| Some((i.kind.dst()?, i))).collect();
        let shape = FnShape::new(f);
        for (name, value) in bindings {
            let q = declared.get(name).copied().unwrap_or_default();
            let (key, once, rebindable) = if f.is_module_body {
                let once = module_stores.once(name) && !decls.imports.contains_key(name);
                (name.to_owned(), once, !q.is_final)
            } else {
                let once = (q.class_var || q.is_final)
                    && class_stores.get(name) == Some(&1)
                    && !decls
                        .classes
                        .get(f.qualname.as_str())
                        .is_some_and(|c| c.rebound_attrs.contains(name));
                (format!("{}.{name}", f.qualname), once, !q.is_final)
            };
            if !once {
                continue;
            }
            let value = match constant_source(&defs, &imports, value) {
                // A module-level name holds the text of one of the module's constants, or no
                // constant (one bound in a loop, or that a star import or `exec` may rebind).
                Some(Ok(_)) if f.is_module_body => match input.ir.constants.strs.get(name) {
                    Some(text) => StrValue::Literal(Arc::clone(text)),
                    None => continue,
                },
                Some(Ok(s)) => StrValue::Literal(Arc::from(s)),
                // As for a literal, the module's IR decides whether the name is fixed.
                Some(Err(_)) if f.is_module_body && !fixed_import(name) => continue,
                Some(Err(fqn)) => StrValue::Alias(fqn),
                None if f.is_module_body => {
                    let fixed = input.ir.constants.str_tuples.get(name);
                    match tuple_source(&shape, &defs, &imports, value, fixed, fixed_import(name)) {
                        Some(items) => StrValue::Tuple(items),
                        None => continue,
                    }
                }
                None => continue,
            };
            let constant = StrConstant {
                value,
                rebindable,
                declares_field: f.is_class_body && q.is_final && !q.class_var,
            };
            out.insert(key, constant);
        }
    }
    out
}

/// [`ModuleDecls::literal_constants`]: the number and boolean constants of the module's IR
/// (`heki_ir::ModuleConstants`: names its body stores once, outside a loop, that nothing deletes
/// and no star import or `exec` may rebind), the one view of a module name bound once that the
/// IR's facts read too. A name not declared `Final` may still be rebound by another module.
fn literal_constants(
    input: &ModuleInput<'_>,
    decls: &ModuleDecls,
) -> BTreeMap<String, LiteralConstant> {
    let resolve = |name: &str| decls.resolve_dotted(name, true);
    let finals: FxHashSet<&str> = input
        .ir
        .functions
        .iter()
        .filter(|f| f.is_module_body)
        .flat_map(|f| &f.local_annotations)
        .filter(|a| qualifiers(&a.annotation, &resolve).0.is_final)
        .map(|a| a.target.as_str())
        .collect();
    let constants = &input.ir.constants;
    let ints = constants
        .ints
        .iter()
        .map(|(name, n)| (name, ConstLiteral::Int(*n)));
    // A dotted key (`t.TYPE_CHECKING`) is no module name.
    let bools = constants
        .bools
        .iter()
        .filter(|(name, _)| !name.contains('.'))
        .map(|(name, b)| (name, ConstLiteral::Bool(*b)));
    let floats = constants
        .floats
        .iter()
        .map(|(name, text)| (name, ConstLiteral::Float(text.clone())));
    ints.chain(bools)
        .chain(floats)
        .map(|(name, value)| {
            let rebindable = !finals.contains(name.as_str());
            (name.clone(), LiteralConstant { value, rebindable })
        })
        .collect()
}

/// Whether `base`, a class outside the project, declares the member `name` for its instances:
/// its stubs (the environment's rows, a bundled library's, or the standard library's) declare
/// it on the class or along its MRO, as a method, a property, or an annotated attribute
/// (`ClassVar` or not), or the ecosystem knowledge base lists it (a method, an attribute it
/// types, a class variable or a class attribute of the base). A name none of them gives is not
/// known to be there.
fn library_declares(kb: &EffectiveEcosystemKb, base: &str, name: &str) -> bool {
    kb.lookup(&format!("{base}.{name}")).is_some()
        || kb
            .lookup(base)
            .is_some_and(|e| e.class_vars.iter().any(|v| v == name))
        || kb.attribute_type(base, name).is_some()
        || kb
            .class_attributes_of(base)
            .any(|row| row.attribute == name)
        || LibraryTypes::of(kb).declares(base, name)
}

/// Whether heki takes `name` to be defined by `base`, a class outside the project: a special
/// method (`__init__`, `__copy__`, ...), whose meaning the protocol fixes; a public method of a
/// builtin type other than `object` (`dict.update`), also one a standard-library class takes
/// from a builtin type without declaring it in its stubs (`collections.defaultdict.get` is
/// `dict.get`); or a member the ecosystem knowledge base lists
/// (`pydantic.BaseModel.model_copy`), a method or an attribute it types
/// (`typing.NamedTuple._fields`). Any other member (`abc.ABC._copy_model_type`,
/// `typing.Generic.result_type`) is not known to be there.
fn external_defines(kb: &EffectiveEcosystemKb, base: &str, name: &str) -> bool {
    let special = name.len() > 4 && name.starts_with("__") && name.ends_with("__");
    let builtin_member = |class: &str| {
        class
            .strip_prefix("builtins.")
            .is_some_and(|t| t != "object" && !name.starts_with('_'))
    };
    // The MRO entry of `base` its stubs find the member at (`builtins.dict[~0, ~1]`).
    let inherited_from_builtin = || {
        let stubs = LibraryTypes::of(kb);
        let found = (stubs.method(base, name).and_then(|m| m.base))
            .or_else(|| stubs.attribute(base, name).and_then(|m| m.base));
        found.is_some_and(|entry| builtin_member(entry.split_once('[').map_or(entry, |(c, _)| c)))
    };
    special
        || builtin_member(base)
        || kb.lookup(&format!("{base}.{name}")).is_some()
        || kb.attribute_type(base, name).is_some()
        || inherited_from_builtin()
}

/// What every `return` of one definition hands back of its parameters ([`handed_back`]).
#[derive(Debug, Clone, PartialEq, Eq)]
enum HandedBack {
    /// The same parameter, or the same attribute of it ([`FunctionDecl::returns_param`]).
    Param(u8, Option<String>),
    /// The same entry of the container an attribute of the same parameter holds
    /// ([`FunctionDecl::returns_entry`]).
    Entry(ReturnedEntry),
    /// That, or the result of calls ([`FunctionDecl::forwards`]).
    Forwarded(Box<ForwardedReturn>),
}

/// [`FunctionDecl::returns_param`] and [`FunctionDecl::forwards`] of one definition: a function
/// (not a generator or a coroutine, decorated by nothing but the decorators that return what the
/// body returns on every call, [`decorators::keeps_returned_value`]: `property` and those that
/// keep the call) whose every `return` returns the same positional parameter, or the same
/// attribute of it, read directly or through what hands a value back as itself (local copies,
/// `typing.cast`, [`ownership::handed_back`]), and which stores or deletes no attribute of that
/// name; or some return the result of a call passing parameters ([`ForwardingCall`]). A
/// `cached_property` is none: a read after the first returns what the instance holds, which an
/// assignment can replace. Every `return` may also return the same entry under a constant key
/// of the container that attribute holds ([`HandedBack::Entry`]), in a function that stores or
/// deletes no entry either.
fn returned_param<'i>(
    f: &'i IrFunction,
    cells: &mut forwarded::Cells<'i>,
    decls: &ModuleDecls,
) -> Option<HandedBack> {
    (f.kind == FunctionKind::Sync)
        .then(|| handed_back(f, cells, decls))
        .flatten()
}

/// What every `return` of one definition, a function or a coroutine function, hands back of its
/// parameters, as [`returned_param`] decides it without excluding a coroutine: awaiting the
/// coroutine gives what the body returns (`ReturnFact::self_attr`).
fn handed_back_param<'i>(
    f: &'i IrFunction,
    cells: &mut forwarded::Cells<'i>,
    decls: &ModuleDecls,
) -> Option<(u8, Option<String>)> {
    match handed_back(f, cells, decls)? {
        HandedBack::Param(param, attr) => Some((param, attr)),
        HandedBack::Entry(_) | HandedBack::Forwarded(_) => None,
    }
}

/// [`handed_back_param`], with the returns giving a call's result ([`HandedBack::Forwarded`]).
fn handed_back<'i>(
    f: &'i IrFunction,
    cells: &mut forwarded::Cells<'i>,
    decls: &ModuleDecls,
) -> Option<HandedBack> {
    if !matches!(f.kind, FunctionKind::Sync | FunctionKind::Async)
        || !decorators::keeps_returned_value(&f.decorators, decls)
    {
        return None;
    }
    let defs: FxHashMap<VarId, &InstKind> = f
        .blocks
        .iter()
        .flat_map(|b| &b.insts)
        .filter_map(|i| Some((i.kind.dst()?, &i.kind)))
        .collect();
    // The variable each value is handed back from in the end, found once per variable: returns
    // of one value share the walk. Copies in dead code can close a cycle, where the walk ends.
    let mut roots: FxHashMap<VarId, VarId> = FxHashMap::default();
    let mut handed_back_from = |var: VarId| {
        let mut walked = Vec::new();
        let mut cur = var;
        let root = loop {
            if let Some(&root) = roots.get(&cur) {
                break root;
            }
            match defs
                .get(&cur)
                .and_then(|kind| decl_same_object(kind, &defs, decls))
            {
                Some(src) if walked.len() <= defs.len() => {
                    walked.push(cur);
                    cur = src;
                }
                _ => break cur,
            }
        };
        for v in walked {
            roots.insert(v, root);
        }
        root
    };
    let param_of = |var: VarId| {
        let i = f
            .params
            .iter()
            .position(|p| p.var == var && !p.is_vararg && !p.is_kwarg && !p.kw_only)?;
        u8::try_from(i).ok()
    };
    let mut returned = None;
    let mut calls = BTreeSet::new();
    // The values a return gives that may be an attribute (an attribute's load, a call's result),
    // with the block of the return.
    let mut attr_reads: Vec<(VarId, BlockId)> = Vec::new();
    for bb in &f.blocks {
        let Terminator::Return(value) = &bb.terminator else {
            continue;
        };
        let root = handed_back_from((*value)?);
        let def = defs.get(&root).copied();
        let mut param = |var: VarId| param_of(handed_back_from(var));
        let call = def.and_then(|kind| {
            ForwardingCall::of(kind, &defs, decls, &mut param).or_else(|| {
                ForwardingCall::through_partial(kind, f, cells, &defs, decls, &mut param)
            })
        });
        if let Some(call) = call {
            calls.insert(call);
            attr_reads.push((root, bb.id));
            continue;
        }
        let this = match def {
            Some(InstKind::AttrLoad { obj, attr, .. }) => {
                let param = param_of(handed_back_from(*obj))?;
                attr_reads.push((root, bb.id));
                (param, Some((attr.clone(), None)))
            }
            // The entry is the attribute's from the attribute's load on.
            Some(InstKind::SubscriptLoad {
                obj,
                key_const: Some(key),
                is_slice: false,
                ..
            }) => {
                let container = handed_back_from(*obj);
                let Some(InstKind::AttrLoad { obj, attr, .. }) = defs.get(&container) else {
                    return None;
                };
                let param = param_of(handed_back_from(*obj))?;
                attr_reads.push((container, bb.id));
                (param, Some((attr.clone(), Some(key.clone()))))
            }
            _ => (param_of(root)?, None),
        };
        if returned.get_or_insert_with(|| this.clone()) != &this {
            return None;
        }
    }
    // A function storing or deleting the attribute (`items = self.items; self.items = [];
    // return items`) may return what the attribute held before: no longer the attribute.
    let stores = |attr: Option<&str>| {
        f.blocks
            .iter()
            .flat_map(|b| &b.insts)
            .any(|i| match &i.kind {
                InstKind::AttrStore { attr: a, .. } | InstKind::AttrDelete { attr: a, .. } => {
                    attr.is_none_or(|attr| a == attr)
                }
                _ => false,
            })
    };
    // So may a function running code between the read and the return (`old = items_of(s);
    // reset(s); return old`), which may store it; `return items_of(s)` runs none.
    attr_reads.sort_unstable();
    let after_read = OnceCell::new();
    let rebinds_after_read =
        || *after_read.get_or_init(|| rebinds_after_reads(f, &defs, decls, &attr_reads));
    let returned_attr = (returned.as_ref())
        .and_then(|(_, attr)| attr.as_ref())
        .map(|(attr, _)| attr.as_str());
    if returned_attr.is_some_and(|a| stores(Some(a)) || rebinds_after_read()) {
        return None;
    }
    let direct = match returned {
        Some((param, Some((attr, Some(key))))) => {
            // So may one storing or deleting an entry (`options = self.data["options"];
            // self.data["options"] = []; return options`).
            let stores_entries = (f.blocks.iter().flat_map(|b| &b.insts)).any(|i| {
                matches!(
                    i.kind,
                    InstKind::SubscriptStore { .. } | InstKind::SubscriptDelete { .. }
                )
            });
            let entry = ReturnedEntry { param, attr, key };
            return (calls.is_empty() && !stores_entries).then_some(HandedBack::Entry(entry));
        }
        returned => returned.map(|(param, attr)| (param, attr.map(|(attr, _)| attr))),
    };
    if calls.is_empty() {
        let (param, attr) = direct?;
        return Some(HandedBack::Param(param, attr));
    }
    let rebinds_attrs = stores(None) || rebinds_after_read();
    Some(HandedBack::Forwarded(Box::new(ForwardedReturn {
        direct,
        calls: calls.into_iter().collect(),
        rebinds_attrs,
    })))
}

/// The owner of the budget of [`rebinds_after_reads`].
const AFTER_READS_OWNER: &str = "heki_effect::resolver::rebinds_after_reads";

/// The owner of the budget of the walks to a method's overrides
/// ([`ProjectDecls::overriding_definitions`]).
const DEFINITIONS_OWNER: &str = "heki_effect::resolver::ProjectDecls::overriding_definitions";

/// The owner of the budget of the walks to the subclasses an instance of two classes may be
/// ([`ProjectDecls::first_subclasses_where`]).
const INTERSECTION_OWNER: &str = "heki_effect::resolver::ProjectDecls::first_subclasses_where";

/// The owner of the budget of the walks along an MRO to a name's first definition
/// ([`ProjectDecls::first_definition`]).
const FIRST_DEFINITION_OWNER: &str = "heki_effect::resolver::ProjectDecls::first_definition";

/// Whether `f` may rebind an attribute ([`may_rebind_attrs`]) on some path from one of `reads`
/// (a value and the block returning it, in the order of the values) to that return: after the
/// value's instruction in its
/// block, and in the blocks walked back from the return up to that block, which a value's
/// definition dominates. The returns of one value share a walk; past a budget proportional to
/// `f`, it may.
fn rebinds_after_reads(
    f: &IrFunction,
    defs: &FxHashMap<VarId, &InstKind>,
    decls: &ModuleDecls,
    reads: &[(VarId, BlockId)],
) -> bool {
    let rebinds = |insts: &[Inst]| (insts.iter()).any(|i| may_rebind_attrs(&i.kind, defs, decls));
    if !f.blocks.iter().any(|b| rebinds(&b.insts)) {
        return false;
    }
    let shape = FnShape::new(f);
    let budget = Budget::of_function(AFTER_READS_OWNER, f);
    // Each value is an instruction's result (an attribute load, a call).
    let read_at: FxHashMap<VarId, (BlockId, usize)> = (f.blocks.iter())
        .flat_map(|b| (b.insts.iter().enumerate()).map(move |(i, inst)| (b.id, i, inst)))
        .filter_map(|(b, i, inst)| Some((inst.kind.dst()?, (b, i))))
        .filter(|(v, _)| reads.binary_search_by_key(v, |(read, _)| *read).is_ok())
        .collect();
    (reads.chunk_by(|a, b| a.0 == b.0)).any(|returns| {
        let (read_block, i) = read_at[&returns[0].0];
        let insts = &f.block(read_block).insts;
        if !budget.take(insts.len()) || rebinds(&insts[i + 1..]) {
            return true;
        }
        let starts = (returns.iter()).filter_map(|(_, ret)| (*ret != read_block).then_some(*ret));
        let next = |b: BlockId, out: &mut Vec<BlockId>| out.extend_from_slice(shape.preds(b));
        let walked = reach(&budget, starts, next, |b| {
            let insts = &f.block(b).insts;
            if b == read_block {
                Visit::Prune
            } else if !budget.take(insts.len()) || rebinds(insts) {
                Visit::Stop(())
            } else {
                Visit::Expand
            }
        });
        walked != Answer::Known(None)
    })
}

/// Whether the instruction `kind` of a function of the module `decls` may rebind an attribute of
/// an object it does not name: a call (but one handing its argument back,
/// [`decl_same_object`]), which may store one, directly or through what it calls; the entry or
/// the exit of a `with` block, which calls the manager's `__enter__` or `__exit__` (`__aenter__`
/// or `__aexit__`, awaited); or an `await`, while which other code runs.
fn may_rebind_attrs(
    kind: &InstKind,
    defs: &FxHashMap<VarId, &InstKind>,
    decls: &ModuleDecls,
) -> bool {
    matches!(
        kind,
        InstKind::Call { .. }
            | InstKind::MethodCall { .. }
            | InstKind::EnterWith { .. }
            | InstKind::ExitWith { .. }
            | InstKind::Await { .. }
    ) && decl_same_object(kind, defs, decls).is_none()
}

/// The value whose object the instruction `kind` of a function of the module `decls` describes
/// gives as itself, as the declarations see it: a copy, or a call [`ownership::handed_back`]
/// knows whose callee is an import of the module nothing rebinds (`cast(...)` after
/// `from typing import cast`, `t.cast(...)` after `import typing as t`).
fn decl_same_object(
    kind: &InstKind,
    defs: &FxHashMap<VarId, &InstKind>,
    decls: &ModuleDecls,
) -> Option<VarId> {
    let imported = |var: &VarId| match defs.get(var) {
        Some(InstKind::LoadGlobal { name, .. }) => decls.fixed_import(name),
        _ => None,
    };
    match kind {
        InstKind::Copy { src, .. } => Some(*src),
        InstKind::Call {
            callee_var: Some(c),
            args,
            star_from,
            ..
        } => ownership::handed_back(imported(c)?, args, *star_from),
        InstKind::MethodCall {
            recv,
            method,
            args,
            star_from,
            ..
        } => ownership::handed_back(&format!("{}.{method}", imported(recv)?), args, *star_from),
        _ => None,
    }
}

/// [`ModuleDecls::unknown_globals`]: the globals the module stores or deletes (`stores`) that are
/// no runtime import, class, or function of it.
/// [`FunctionDecl::returned_import`] of `f`: every `return` gives what one import binds, an
/// import of the function (`import_targets`, by the span of the import) or a module-level one
/// nothing rebinds. The function's decorators keep what its body returns: those that keep
/// calling it as defined, and a `functools` cache, which hands out the object a call returned.
fn returned_import(
    f: &IrFunction,
    decls: &ModuleDecls,
    import_targets: &FxHashMap<Span, String>,
) -> Option<Box<str>> {
    if !matches!(f.kind, FunctionKind::Sync) || is_generator_function(f, decls) {
        return None;
    }
    if !keeps_body_result(f, decls) {
        return None;
    }
    let shape = FnShape::new(f);
    let mut out: Option<String> = None;
    for bb in &f.blocks {
        let Terminator::Return(value) = bb.terminator else {
            continue;
        };
        let imported = |var: VarId| {
            let inst = shape.inst(shape.copy_root(var))?;
            match &inst.kind {
                InstKind::Import { .. } => import_targets.get(&inst.span),
                InstKind::LoadGlobal { name, .. } => decls.fixed_import(name),
                _ => None,
            }
        };
        let root = shape.copy_root(value?);
        let target = match shape.inst(root).map(|i| &i.kind) {
            // `import pkg.ops` binds `pkg`; `return pkg.ops` gives the submodule.
            Some(InstKind::AttrLoad { obj, attr, .. }) => format!("{}.{attr}", imported(*obj)?),
            _ => imported(root)?.clone(),
        };
        if out.as_ref().is_some_and(|o| *o != target) {
            return None;
        }
        out = Some(target);
    }
    out.map(Box::from)
}

/// Calling `f` gives what its body returns: its decorators keep calling it as defined, or are a
/// `functools` cache, which hands out the object a call returned.
fn keeps_body_result(f: &IrFunction, decls: &ModuleDecls) -> bool {
    f.decorators.iter().all(|d| {
        decorators::is(d, decls, |k| k.keeps_call) || decorators::is_functools_cache(d, decls)
    })
}

/// [`ModuleDecls::type_checking_only`]: the names whose every module-level store is one of the
/// module's `if TYPE_CHECKING:` imports, each of which stores the name once.
fn type_checking_only(
    semantic: &SemanticModel,
    stores: &GlobalStores<'_>,
    decls: &ModuleDecls,
) -> BTreeSet<String> {
    let module_scope = module_scope(semantic);
    let mut imported: BTreeMap<&str, u32> = BTreeMap::new();
    for imp in &semantic.imports {
        if imp.in_type_checking && Some(imp.scope) == module_scope {
            *imported.entry(&imp.bound_name).or_default() += 1;
        }
    }
    imported
        .into_iter()
        .filter(|(name, times)| {
            decls.type_checking_imports.contains_key(*name) && stores.exactly(name, *times)
        })
        .map(|(name, _)| name.to_owned())
        .collect()
}

fn unknown_globals(stores: &GlobalStores<'_>, decls: &ModuleDecls) -> BTreeSet<String> {
    stores
        .names()
        .filter(|name| {
            !decls.imports.contains_key(*name)
                && !decls.classes.contains_key(*name)
                && !decls.functions.contains_key(*name)
        })
        .map(str::to_owned)
        .collect()
}

/// [`ModuleDecls::file_constants`], in the order the module body binds them: a constant may be
/// built from one bound before it (`DB_PATH = DATA_DIR / "app.db"`).
fn file_constants(
    input: &ModuleInput<'_>,
    decls: &ModuleDecls,
    stores: &GlobalStores<'_>,
) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    if input.ir.constants.dynamic || input.ir.has_star_import {
        return out;
    }
    let body = input.ir.function(input.ir.module_fn);
    let shape = FnShape::new(body);
    let imports: FxHashMap<Span, String> = input
        .semantic
        .imports
        .iter()
        .filter(|imp| !imp.in_type_checking)
        .filter_map(|imp| Some((imp.span, import_target(imp, input)?)))
        .collect();
    let name_of = |v: VarId| match module_read(&shape, &imports, v)? {
        ModuleRead::Name(text) => decls.resolve_dotted(&text, true),
        ModuleRead::Imported(fqn) => Some(fqn),
    };
    fn loaded(inst: &Inst) -> Option<&str> {
        match &inst.kind {
            InstKind::LoadGlobal { name, .. } | InstKind::LoadName { name, .. } => Some(name),
            _ => None,
        }
    }
    // A string constant is bound once to a literal before it is read: one naming a file is
    // already among `out`, and any other names a database in memory.
    let globals = |_: &Inst| None;
    for bb in body.blocks.iter().filter(|b| shape.loop_depth(b.id) == 0) {
        for inst in &bb.insts {
            let InstKind::StoreGlobal { name, value } = &inst.kind else {
                continue;
            };
            let files = |inst: &Inst| loaded(inst).is_some_and(|n| out.contains(n));
            let names_file = stores.once(name)
                && names_a_file(&|v| shape.inst(v), &name_of, &globals, &files, *value);
            if names_file {
                out.insert(name.clone());
            }
        }
    }
    out
}

/// [`ModuleDecls::rebound_imports`]: the import's own store is one of the module's stores of
/// the name (`stores`).
fn rebound_imports(
    input: &ModuleInput<'_>,
    stores: &GlobalStores<'_>,
    decls: &ModuleDecls,
) -> BTreeSet<String> {
    let unfixed = input.ir.constants.dynamic || input.ir.has_star_import;
    let rebound = |name: &str| unfixed || (stores.binds(name) && !stores.once(name));
    decls
        .imports
        .keys()
        .filter(|name| rebound(name))
        .cloned()
        .collect()
}

/// [`ModuleDecls::aliases`]: the module-level names bound exactly once besides the imports
/// that binding always replaces (`from . import parse`, then `parse = parse.parse`), to a name
/// the module reads as another object at run time (an import, a builtin, a class or function
/// the module defines) or to an attribute of one (`object.__setattr__`, `helpers.run`). A
/// name bound by an import that stays (also one under `if TYPE_CHECKING:`), bound in two
/// other places, or deleted is none, and neither is one bound to anything else (a call's
/// result, a decorated function, a choice between two objects).
///
/// A class or function the module body binds again ([`definitions_bound_again`]) is an alias of
/// what binds it last on every path, and [`ModuleDecls::alias_paths`] when that differs by
/// path.
fn module_aliases(
    input: &ModuleInput<'_>,
    decls: &ModuleDecls,
    bindings: &BodyBindings<'_>,
    stores: &GlobalStores<'_>,
) -> (BTreeMap<String, String>, BTreeMap<String, Vec<String>>) {
    let module = module_scope(input.semantic);
    let module_imports = || {
        input
            .semantic
            .imports
            .iter()
            .filter(move |imp| Some(imp.scope) == module)
    };
    // What a runtime import binds; an `if TYPE_CHECKING:` import binds nothing at run time.
    let imports: FxHashMap<Span, String> = module_imports()
        .filter(|imp| !imp.in_type_checking)
        .filter_map(|imp| Some((imp.span, import_target(imp, input)?)))
        .collect();
    // The number of imports binding each name, when a later statement always rebinds every one
    // of them at run time (`ModuleImport::rebound_at`).
    let mut replaced: FxHashMap<&str, Option<u32>> = FxHashMap::default();
    for imp in module_imports() {
        let count = replaced.entry(imp.bound_name.as_str()).or_insert(Some(0));
        *count = count
            .filter(|_| imp.rebound_at.is_some() && !imp.in_type_checking)
            .map(|n| n + 1);
    }
    // A star import may bind any name the module reads: then none is known to be a builtin.
    let builtins: FxHashSet<&str> = input
        .semantic
        .scopes
        .iter()
        .filter(|sc| sc.kind == ScopeKind::Module)
        .flat_map(|sc| &sc.reads)
        .filter(|(_, how)| *how == heki_semantic::NameResolution::Builtin)
        .map(|(name, _)| name.as_str())
        .collect();
    let insts = || {
        input
            .ir
            .functions
            .iter()
            .filter(|f| f.is_module_body)
            .flat_map(|f| f.blocks.iter().flat_map(|b| &b.insts))
    };
    let defs: FxHashMap<VarId, &Inst> = insts().filter_map(|i| Some((i.kind.dst()?, i))).collect();
    let named = Named {
        input,
        decls,
        defs: &defs,
        imports: &imports,
        builtins: &builtins,
    };
    let mut known = FxHashMap::default();
    let mut out = BTreeMap::new();
    for inst in insts() {
        let InstKind::StoreGlobal { name, value } = &inst.kind else {
            continue;
        };
        // An import's own store is no alias; the store replacing every import is.
        if imports.contains_key(&inst.span) {
            continue;
        }
        let Some(imports_replaced) = replaced.get(name.as_str()).copied().unwrap_or(Some(0)) else {
            continue;
        };
        if !stores.exactly(name, imports_replaced + 1) {
            continue;
        }
        let Some(target) = named.object(*value, &mut known) else {
            continue;
        };
        // `def f` and `class C` bind their own name.
        if target != format!("{}.{name}", decls.module_name) {
            out.insert(name.clone(), target);
        }
    }
    let mut paths = BTreeMap::new();
    for (name, objects) in
        definitions_bound_again(input, decls, bindings, stores, &named, &mut known)
    {
        match <[String; 1]>::try_from(objects) {
            Ok([target]) => {
                if target != format!("{}.{name}", decls.module_name) {
                    out.insert(name.to_owned(), target);
                }
            }
            Err(objects) => {
                paths.insert(name.to_owned(), objects);
            }
        }
    }
    (out, paths)
}

/// The module-level classes, functions, and imported names the module body binds again (`def
/// fetch(...)`, then `fetch = _quiet`), each with the objects it may hold once the module has
/// run (sorted, the
/// definition as its own fqn): what the bindings that may be the last one bind
/// ([`LastBindings::last_of`]; a path leaving the name unbound raises where it is called), where
/// running a scope that binds the definition under `global` binds the definition itself
/// ([`BodyBindings`]). A name another function stores or deletes, or one of those bindings
/// binds to anything but a named object, is none, and neither is an imported name all of whose
/// bindings bind one object (`import os`, `import os.path`; a `typing` name and its
/// `typing_extensions` fallback), nor any name where a
/// star import, `exec`, or `globals()` may bind any. A definition of the module among the
/// objects is the object its statement made, whatever its name holds later
/// ([`ProjectDecls::named_on_paths`]).
fn definitions_bound_again<'i>(
    input: &ModuleInput<'_>,
    decls: &ModuleDecls,
    bindings: &BodyBindings<'i>,
    stores: &GlobalStores<'_>,
    named: &Named<'_>,
    known: &mut FxHashMap<VarId, Option<String>>,
) -> Vec<(&'i str, Vec<String>)> {
    let mut out = Vec::new();
    if input.ir.constants.dynamic || input.ir.has_star_import {
        return out;
    }
    let candidates = bindings
        .by_name
        .iter()
        .filter(|(name, binds)| binds.at.len() > 1 && stores.exactly(name, binds.stores));
    for (name, binds) in candidates {
        let (reaching, _) = bindings.last().last_of(&bindings.shape, &binds.at);
        // A binding under `if TYPE_CHECKING:` never runs.
        let runs = |i: &&usize| !input.semantic.in_type_checking(binds.at[**i].1);
        let objects: Option<Vec<String>> = (reaching.iter().filter(runs))
            .map(|&i| match binds.values[i] {
                Some(value) => named.object(value, known),
                None => Some(format!("{}.{name}", decls.module_name)),
            })
            .collect();
        let Some(mut objects) = objects else { continue };
        objects.sort();
        objects.dedup();
        // `typing_extensions` gives the object `typing` does where both define it (a backport
        // of it, or the same object): a fallback from one to the other binds one object.
        let typing = objects.clone();
        objects.retain(|o| {
            !o.strip_prefix("typing_extensions.")
                .is_some_and(|rest| typing.contains(&format!("typing.{rest}")))
        });
        let least = 1 + usize::from(decls.imports.contains_key(*name));
        if (least..=crate::types::MAX_NAMED).contains(&objects.len()) {
            out.push((*name, objects));
        }
    }
    out.sort();
    out
}

/// Where the module body binds each of the module's classes and functions: its stores of the
/// name, and where it runs a scope binding the name's definition on every path through it, by
/// its `class` or `def` statement under a `global` declaration of the name, the scope's one
/// store of the name ([`global_binders`]): a call of a module-level function (`_define()`
/// running `global Config`, then `class Config: ...`), or the `class` statement of a class
/// body.
struct BodyBindings<'i> {
    shape: FnShape<'i>,
    /// Built on first use: most modules bind no definition again.
    last: OnceCell<LastBindings>,
    by_name: FxHashMap<&'i str, NameBindings>,
}

/// The module body's bindings of one name ([`BodyBindings`]).
#[derive(Default)]
struct NameBindings {
    /// Each binding's block and start, in the module body's order.
    at: Vec<(BlockId, u32)>,
    /// What each binding binds: a store's value, or `None` for a scope binding the definition.
    values: Vec<Option<VarId>>,
    /// The stores of the name the bindings run: the module body's own, and one for each scope
    /// they run.
    stores: u32,
}

impl<'i> BodyBindings<'i> {
    fn of(input: &'i ModuleInput<'_>, decls: &ModuleDecls) -> Self {
        let body = input.ir.function(input.ir.module_fn);
        let shape = FnShape::new(body);
        let defines = |name: &str| {
            decls.classes.contains_key(name)
                || decls.functions.contains_key(name)
                || decls.imports.contains_key(name)
        };
        let binders = global_binders(input, decls);
        let mut by_name: FxHashMap<&'i str, NameBindings> = FxHashMap::default();
        let mut runs: FxHashSet<(FunctionId, &str)> = FxHashSet::default();
        for bb in &body.blocks {
            for inst in &bb.insts {
                let mut bind = |name: &'i str, value: Option<VarId>, stores: u32| {
                    let binds = by_name.entry(name).or_default();
                    binds.at.push((bb.id, inst.span.start));
                    binds.values.push(value);
                    binds.stores += stores;
                };
                // The binder the instruction runs: a function it calls, or a class body its
                // `class` statement runs.
                let runs_binder = match &inst.kind {
                    InstKind::StoreGlobal { name, value } if defines(name) => {
                        bind(name, Some(*value), 1);
                        continue;
                    }
                    _ if binders.is_empty() => continue,
                    InstKind::Call {
                        callee_var: Some(callee),
                        ..
                    } => match shape.inst(shape.copy_root(*callee)).map(|i| &i.kind) {
                        Some(InstKind::MakeClosure {
                            func_id: Some(id), ..
                        }) if !input.ir.function(*id).is_class_body => *id,
                        _ => continue,
                    },
                    InstKind::MakeClosure {
                        func_id: Some(id), ..
                    } if input.ir.function(*id).is_class_body => *id,
                    _ => continue,
                };
                for &name in binders.get(&runs_binder).into_iter().flatten() {
                    bind(name, None, u32::from(runs.insert((runs_binder, name))));
                }
            }
        }
        Self {
            shape,
            last: OnceCell::new(),
            by_name,
        }
    }

    fn last(&self) -> &LastBindings {
        self.last.get_or_init(|| LastBindings::of(&self.shape))
    }

    /// Where the module body's first binding of `name` starts, in source order.
    fn first_binding(&self, name: &str) -> Option<u32> {
        (self.by_name.get(name)?.at.iter())
            .map(|&(_, start)| start)
            .min()
    }

    /// Whether the module body's binding of `name` by the statement starting at `start` runs on
    /// every path ([`LastBindings::always_runs`]): no binding before it is the name's once the
    /// body has run.
    fn always_binds_at(&self, name: &str, start: u32) -> bool {
        self.by_name.get(name).is_some_and(|binds| {
            (binds.at.iter())
                .any(|&(block, s)| s == start && self.last().always_runs(&self.shape, block))
        })
    }

    /// Whether the module body binds `name` on every path ([`LastBindings::always_runs`]).
    fn always_binds(&self, name: &str) -> bool {
        self.by_name.get(name).is_some_and(|binds| {
            (binds.at.iter()).any(|&(block, _)| self.last().always_runs(&self.shape, block))
        })
    }
}

/// The scopes the module body may run that bind definitions of the module under `global` on
/// every path through them, with the names they bind: a module-level function the module body
/// can call (a plain `def`: no decorator, which could replace it, and no generator or coroutine
/// function, whose call runs nothing of its body) or a class body of a module-level `class`
/// statement, storing the name once, by the `class` or `def` statement of a definition with
/// that qualname ([`ModuleDecls::made_in`]), in a block every path through it to a return runs.
fn global_binders<'i>(
    input: &'i ModuleInput<'_>,
    decls: &ModuleDecls,
) -> FxHashMap<FunctionId, Vec<&'i str>> {
    let mut out: FxHashMap<FunctionId, Vec<&'i str>> = FxHashMap::default();
    let Some(made_in) = decls.made_in.as_deref() else {
        return out;
    };
    let makers: FxHashSet<&str> = made_in.values().map(String::as_str).collect();
    let binders = input.ir.functions.iter().filter(|f| {
        f.enclosing == Some(input.ir.module_fn)
            && makers.contains(f.qualname.as_str())
            && (f.is_class_body
                || (matches!(f.kind, FunctionKind::Sync) && f.decorators.is_empty()))
    });
    for f in binders {
        // Each global's stores in `f`, with a deletion as a store of no value.
        let mut stores: FxHashMap<&str, Vec<(BlockId, Option<VarId>)>> = FxHashMap::default();
        for bb in &f.blocks {
            for inst in &bb.insts {
                let (name, value) = match &inst.kind {
                    InstKind::StoreGlobal { name, value } => (name, Some(*value)),
                    InstKind::Delete {
                        name, global: true, ..
                    } => (name, None),
                    _ => continue,
                };
                stores.entry(name).or_default().push((bb.id, value));
            }
        }
        let shape = FnShape::new(f);
        let last = LastBindings::of(&shape);
        let makes = |value: VarId| match shape.inst(value).map(|i| &i.kind) {
            Some(InstKind::MakeClosure {
                func_id: Some(id), ..
            }) => Some(input.ir.function(*id).qualname.as_str()),
            _ => None,
        };
        let bound: Vec<&'i str> = stores
            .into_iter()
            .filter_map(|(name, at)| match at[..] {
                [(block, Some(value))]
                    if makes(value) == Some(name)
                        && made_in.get(name) == Some(&f.qualname)
                        && last.always_runs(&shape, block) =>
                {
                    Some(name)
                }
                _ => None,
            })
            .collect();
        if !bound.is_empty() {
            out.insert(f.id, bound);
        }
    }
    out
}

/// [`ModuleDecls::made_in`]: the definitions named as module-level ones (a `class` or a named
/// `def`) whose scope is made by a function or a class body, with its qualname.
fn made_in(input: &ModuleInput<'_>) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for f in &input.ir.functions {
        let Some(maker) = f.enclosing.map(|id| input.ir.function(id)) else {
            continue;
        };
        if !maker.is_module_body && !f.qualname.contains('.') && !f.qualname.starts_with('<') {
            out.entry(f.qualname.clone())
                .or_insert_with(|| maker.qualname.clone());
        }
    }
    out
}

/// What the module body knows of its names, for [`module_aliases`].
struct Named<'n> {
    input: &'n ModuleInput<'n>,
    decls: &'n ModuleDecls,
    defs: &'n FxHashMap<VarId, &'n Inst>,
    /// `Import` instruction span -> bound fqn.
    imports: &'n FxHashMap<Span, String>,
    /// The names the module body reads as builtins.
    builtins: &'n FxHashSet<&'n str>,
}

impl Named<'_> {
    /// The fqn of the object the module-body variable `var` holds when it is a name or an
    /// attribute of one, or a builtin container class subscripted with types, an alias of the
    /// class (`Names = frozenset[str]`, [`crate::types::runtime_generic`]). Each variable is
    /// resolved once (`known`): a chain of aliases bound to one another (`a1 = a0`, `a2 = a1`,
    /// ...) shares the walk.
    fn object(&self, var: VarId, known: &mut FxHashMap<VarId, Option<String>>) -> Option<String> {
        /// How a variable walked through holds what its operand does.
        enum Through<'a> {
            Copy,
            Attr(&'a str),
            Subscript,
        }
        let mut walked: Vec<(VarId, Through<'_>)> = Vec::new();
        let mut cur = var;
        // SSA definitions form no cycle without a phi, which ends the walk.
        let mut object = loop {
            if let Some(object) = known.get(&cur) {
                break object.clone();
            }
            let Some(inst) = self.defs.get(&cur) else {
                break None;
            };
            let base = match &inst.kind {
                InstKind::Copy { src, .. } => {
                    walked.push((cur, Through::Copy));
                    cur = *src;
                    continue;
                }
                InstKind::AttrLoad { obj, attr, .. } => {
                    walked.push((cur, Through::Attr(attr.as_str())));
                    cur = *obj;
                    continue;
                }
                InstKind::SubscriptLoad {
                    obj,
                    is_slice: false,
                    ..
                } => {
                    walked.push((cur, Through::Subscript));
                    cur = *obj;
                    continue;
                }
                InstKind::Import { .. } => self.imports.get(&inst.span).cloned(),
                // A module body loads the names it never binds (and lazily imported ones).
                InstKind::LoadGlobal {
                    name,
                    is_lazy_import: false,
                    ..
                } if self.builtins.contains(name.as_str()) => Some(format!("builtins.{name}")),
                InstKind::MakeClosure {
                    func_id: Some(id), ..
                } if self.defines(*id) => {
                    let f = self.input.ir.function(*id);
                    Some(format!("{}.{}", self.decls.module_name, f.qualname))
                }
                _ => None,
            };
            known.insert(cur, base.clone());
            break base;
        };
        for (v, through) in walked.into_iter().rev() {
            object = match through {
                Through::Copy => object,
                // A name of more than a few dotted segments is no alias anyone writes; the cap
                // keeps a chain of attribute loads (`a2 = a1.x`) linear.
                Through::Attr(attr) => object
                    .filter(|base| base.matches('.').count() < MAX_ALIAS_SEGMENTS)
                    .map(|base| format!("{base}.{attr}")),
                Through::Subscript => object.filter(|class| crate::types::runtime_generic(class)),
            };
            known.insert(v, object.clone());
        }
        object
    }

    /// Whether the function or class body `id` is a module-level `def` or `class` statement
    /// (not a lambda, whose name all lambdas of the module share).
    fn defines(&self, id: heki_ir::FunctionId) -> bool {
        let qualname = &self.input.ir.function(id).qualname;
        !qualname.contains('.')
            && !qualname.starts_with('<')
            && (self.decls.classes.contains_key(qualname)
                || self.decls.functions.contains_key(qualname))
    }
}

/// The runtime star imports of the module, in source order: each statement's span and the module
/// it names ([`ModuleDecls::star_imports`]).
fn runtime_star_imports(input: &ModuleInput<'_>) -> Vec<(Span, String)> {
    (input.semantic.star_imports.iter())
        .filter(|star| !star.in_type_checking)
        .filter_map(|star| Some((star.span, star_import_module(input, star)?)))
        .collect()
}

/// [`ModuleDecls::late_stars`]: a star import binds the names it imports when it runs, so it
/// binds a definition's name again when it runs after the definition's statement (later in the
/// module body), or on a path where the body leaves the name unbound.
fn late_stars(
    decls: &ModuleDecls,
    bindings: &BodyBindings<'_>,
    stars: &[(Span, String)],
) -> BTreeMap<String, u32> {
    if stars.is_empty() {
        return BTreeMap::new();
    }
    (decls.classes.keys())
        .chain(decls.functions.keys())
        .filter(|q| !q.contains('.'))
        .filter_map(|q| {
            let first = bindings
                .first_binding(q)
                .filter(|_| bindings.always_binds(q));
            let from = match first {
                Some(start) => stars.iter().position(|(span, _)| span.start > start)?,
                None => 0,
            };
            Some((q.clone(), u32::try_from(from).ok()?))
        })
        .collect()
}

/// [`ModuleDecls::rebound_definitions`]. A `def` or `class` statement binds its name to the
/// object it makes (`MakeClosure` of a function of that name), at module level by a store
/// (`stores` counts every store of a module global), in a class body by the value itself; any
/// other store of the name is another object, unless the module body binds the name to named
/// objects only, and so is a class-body name bound as a named copy (`m = other`,
/// `m = staticmethod(m)`).
fn rebound_definitions(
    input: &ModuleInput<'_>,
    stores: &GlobalStores<'_>,
    decls: &ModuleDecls,
    bindings: &BodyBindings<'_>,
) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut by_statement: FxHashMap<&str, u32> = FxHashMap::default();
    let defines = |qualname: &str| decls.functions.contains_key(qualname);
    for f in &input.ir.functions {
        let insts = || f.blocks.iter().flat_map(|b| &b.insts);
        let made: FxHashMap<VarId, &str> = insts()
            .filter_map(|i| match &i.kind {
                InstKind::MakeClosure {
                    dst,
                    func_id: Some(id),
                    ..
                } => Some((*dst, input.ir.function(*id).name.as_str())),
                _ => None,
            })
            .collect();
        for inst in insts() {
            match &inst.kind {
                InstKind::StoreGlobal { name, value }
                    if made.get(value) == Some(&name.as_str()) =>
                {
                    *by_statement.entry(name).or_default() += 1;
                }
                InstKind::Copy { dst, .. } if f.is_class_body => out.extend(
                    f.var_name(*dst)
                        .map(|name| format!("{}.{name}", f.qualname))
                        .filter(|member| defines(member)),
                ),
                InstKind::Delete { name, .. } if f.is_class_body => {
                    let member = format!("{}.{name}", f.qualname);
                    if defines(&member) {
                        out.insert(member);
                    }
                }
                _ => {}
            }
        }
        out.extend(code_replaced(input, f, decls));
    }
    let dynamic = input.ir.constants.dynamic;
    // A name the module body binds again to named objects only holds them
    // (`ModuleDecls::aliases`, `ModuleDecls::alias_paths`): a call through the name runs them,
    // and a value naming the definition is the object its statement made.
    let resolved = |q: &str| decls.aliases.contains_key(q) || decls.alias_paths.contains_key(q);
    // A definition whose statement a function runs holds the name once that function has run
    // (`ModuleDecls::made_in`): unless the module body binds the name on every path, a read
    // may find it unbound, or bound to what that function binds at some other time.
    let made_in = decls.made_in.as_deref();
    let bound_late =
        |q: &str| made_in.is_some_and(|m| m.contains_key(q)) && !bindings.always_binds(q);
    out.extend(
        decls
            .functions
            .keys()
            .chain(decls.classes.keys())
            .filter(|q| !q.contains('.'))
            .filter(|q| {
                dynamic
                    || !(resolved(q)
                        || (stores.exactly(q, by_statement.get(q.as_str()).copied().unwrap_or(0))
                            && !bound_late(q)))
            })
            .cloned(),
    );
    out
}

/// The functions of the module whose `__code__` `f` stores or deletes, by qualname: a
/// module-level function read by name (`f.__code__ = g.__code__`), or a method read on its
/// class (`C.m.__code__ = ...`); in the module body, the name is the object its statement
/// made. Calling either runs that code from then on.
fn code_replaced(input: &ModuleInput<'_>, f: &IrFunction, decls: &ModuleDecls) -> Vec<String> {
    let insts = || f.blocks.iter().flat_map(|b| &b.insts);
    let replaces_code = |kind: &InstKind| matches!(kind, InstKind::AttrStore { attr, .. } | InstKind::AttrDelete { attr, .. } if attr == "__code__");
    if !insts().any(|i| replaces_code(&i.kind)) {
        return Vec::new();
    }
    let defs: FxHashMap<VarId, &InstKind> = insts()
        .filter_map(|i| Some((i.kind.dst()?, &i.kind)))
        .collect();
    let shape = FnShape::new(f);
    let global = |v: VarId| match defs.get(&shape.copy_root(v)) {
        Some(InstKind::LoadGlobal { name, .. } | InstKind::LoadName { name, .. }) => {
            Some(name.as_str())
        }
        Some(InstKind::MakeClosure {
            func_id: Some(id), ..
        }) => Some(input.ir.function(*id).qualname.as_str()),
        _ => None,
    };
    insts()
        .filter_map(|inst| match &inst.kind {
            InstKind::AttrStore { obj, attr, .. } | InstKind::AttrDelete { obj, attr }
                if attr == "__code__" =>
            {
                let qualname = match defs.get(&shape.copy_root(*obj)) {
                    Some(InstKind::AttrLoad { obj, attr, .. }) => {
                        format!("{}.{attr}", global(*obj)?)
                    }
                    _ => global(*obj)?.to_owned(),
                };
                decls.functions.contains_key(&qualname).then_some(qualname)
            }
            _ => None,
        })
        .collect()
}

/// The class attributes the module stores into or deletes outside their class bodies, as
/// `(class qualname, attribute)`: on the class object (`Keys.KEY = "x"` in a function, or in
/// the module body after the `class` statement, where the name holds the class it made;
/// `cls.KEY = "x"` in a class method) or on an instance in a method of the class
/// (`self.KEY = "x"`, which shadows the class attribute for that instance), also through a call
/// (`setattr(Keys, "KEY", "x")`, [`attr_calls`]).
fn class_attrs_rebound(
    input: &ModuleInput<'_>,
    decls: &ModuleDecls,
    import_targets: &FxHashMap<Span, String>,
    kb: &EffectiveEcosystemKb,
) -> RebindingStores {
    let imports = ImportNames {
        globals: &decls.imports,
        statements: import_targets,
    };
    let mut rebound = FxHashSet::default();
    let mut swaps: FxHashMap<String, BTreeSet<String>> = FxHashMap::default();
    for f in &input.ir.functions {
        let insts = || f.blocks.iter().flat_map(|b| &b.insts);
        let defs: FxHashMap<VarId, &InstKind> = insts()
            .filter_map(|i| Some((i.kind.dst()?, &i.kind)))
            .collect();
        let ix = FnIndex::new(f, &input.ir.constants);
        let shape = &ix.shape;
        let receiver = match (&f.owner_class_qualname, f.params.first()) {
            (Some(owner), Some(p))
                if is_summarized_function(f)
                    && !f.has_decorator(&["staticmethod"], heki_ast::Branches::Any) =>
            {
                Some((owner.as_str(), self_aliases(f, p.var)))
            }
            _ => None,
        };
        let class_of = |obj: VarId| match defs.get(&shape.copy_root(obj)) {
            Some(InstKind::LoadGlobal { name, .. } | InstKind::LoadName { name, .. })
                if decls.classes.contains_key(name.as_str()) =>
            {
                Some(name.clone())
            }
            Some(InstKind::MakeClosure {
                func_id: Some(id), ..
            }) if input.ir.function(*id).is_class_body => {
                Some(input.ir.function(*id).qualname.clone())
            }
            _ => receiver
                .as_ref()
                .filter(|(_, selfs)| selfs.contains(&obj))
                .map(|(owner, _)| (*owner).to_owned()),
        };
        for inst in insts() {
            if let InstKind::AttrStore { obj, attr, .. } | InstKind::AttrDelete { obj, attr } =
                &inst.kind
                && let Some(class) = class_of(*obj)
            {
                let swap = match &inst.kind {
                    InstKind::AttrStore { obj, value, .. }
                        if receiver
                            .as_ref()
                            .is_some_and(|(_, selfs)| selfs.contains(obj)) =>
                    {
                        own_class_swap(decls, shape, *obj, attr, *value)
                    }
                    _ => None,
                };
                match swap {
                    Some(keys) => {
                        let names = swaps.entry(class).or_default();
                        names.insert("__class__".to_owned());
                        names.extend(keys);
                    }
                    None => {
                        rebound.insert((class, attr.clone()));
                    }
                }
            }
        }
        for (holder, attr) in attr_calls(input, &ix, &imports, decls, kb) {
            if let CallHolder::Var(obj) = holder
                && let Some(class) = class_of(obj)
            {
                rebound.insert((class, attr));
            }
        }
    }
    RebindingStores { rebound, swaps }
}

/// The names the namespace binds when `value`, stored in the attribute `attr` of the receiver
/// `obj` (through copies) as its `__class__`, gives it a new subclass of its own class: a call
/// of the builtin `type` with a name, the one base `type(obj)` or `obj.__class__`, and a dict
/// display whose keys are string constants and whose values are constants, strings built from
/// parts, or displays (`type(name, (type(self),), {"__doc__": text})`), which nothing changes
/// after it is built and which binds no special name but [`INERT_CLASS_NAMES`]. Such a value
/// has no `__set_name__` the new class would run. `None` for any other store.
pub(crate) fn own_class_swap(
    decls: &ModuleDecls,
    shape: &FnShape<'_>,
    obj: VarId,
    attr: &str,
    value: VarId,
) -> Option<Vec<String>> {
    if attr != "__class__" {
        return None;
    }
    let def = |v: VarId| shape.inst(shape.copy_root(v)).map(|i| &i.kind);
    let is_obj = |v: VarId| shape.copy_root(v) == shape.copy_root(obj);
    let calls_type = |f: Option<VarId>| {
        matches!(
            f.and_then(def),
            Some(InstKind::LoadGlobal { name, .. } | InstKind::LoadName { name, .. })
                if name == "type"
        ) && !decls.binds("type")
    };
    let Some(InstKind::Call {
        callee_var,
        args,
        kwargs,
        star_from: None,
        ..
    }) = def(value)
    else {
        return None;
    };
    let [_, bases, namespace] = args[..] else {
        return None;
    };
    let own_class = |v: VarId| match def(v) {
        Some(InstKind::Call {
            callee_var,
            args,
            kwargs,
            star_from: None,
            ..
        }) => calls_type(*callee_var) && kwargs.is_empty() && matches!(args[..], [a] if is_obj(a)),
        Some(InstKind::AttrLoad { obj, attr, .. }) => attr == "__class__" && is_obj(*obj),
        _ => false,
    };
    let one_own_base = matches!(
        def(bases),
        Some(InstKind::AllocBuiltin { kind: BuiltinKind::Tuple, elems, .. }) if matches!(elems[..], [b] if own_class(b))
    );
    if !calls_type(*callee_var) || !kwargs.is_empty() || !one_own_base {
        return None;
    }
    let plain_value = |v: VarId| {
        matches!(
            def(v),
            Some(
                InstKind::Const { .. }
                    | InstKind::BuildString { .. }
                    | InstKind::Format { .. }
                    | InstKind::AllocBuiltin { .. }
                    | InstKind::DictLiteral { .. }
            )
        )
    };
    // The display holds the names only while nothing else reads it: an item store, `update`,
    // `setdefault` or a call it is handed to may add any name before the class is made.
    let call = shape.inst(shape.copy_root(value))?;
    if !read_only_by(shape, shape.copy_root(namespace), call) {
        return None;
    }
    // `{}` is a display without entries. A dict comprehension builds its dict otherwise, from
    // an accumulator its loop fills, and is no display.
    let keys: Vec<String> = match def(namespace)? {
        InstKind::DictLiteral { entries, .. } => (entries.iter())
            .map(|entry| match entry {
                DictEntry::KeyValue { key, value } if plain_value(*value) => match def(*key) {
                    Some(InstKind::Const {
                        literal: ConstLiteral::Str(k),
                        ..
                    }) => Some(k.clone()),
                    _ => None,
                },
                _ => None,
            })
            .collect::<Option<_>>()?,
        _ => return None,
    };
    // A special name changes more than its own lookup (`__getattribute__`, `__getattr__` and
    // the descriptor methods change every lookup, `__eq__` unbinds `__hash__`), apart from the
    // ones the class only keeps.
    let special = |k: &String| k.starts_with("__") && k.ends_with("__") && k.len() > 4;
    if keys
        .iter()
        .any(|k| special(k) && !INERT_CLASS_NAMES.contains(&k.as_str()))
    {
        return None;
    }
    Some(keys)
}

/// The special names a class namespace may bind that change no lookup but their own.
const INERT_CLASS_NAMES: [&str; 4] = ["__doc__", "__module__", "__qualname__", "__annotations__"];

/// Whether every read of `root` and of the copies of it is a copy or the instruction `call`:
/// a walk over the copies, each value read once.
fn read_only_by(shape: &FnShape<'_>, root: VarId, call: &Inst) -> bool {
    let reader = |read: &Use| match *read {
        Use::Inst(b, i) => Some(&shape.f.block(b).insts[i as usize]),
        Use::Phi(..) | Use::Terminator(_) => None,
    };
    let budget = Budget::unmetered("heki_effect::resolver::read_only_by");
    let other = reach(
        &budget,
        [root],
        |v, out| {
            out.extend(
                shape
                    .readers(v)
                    .iter()
                    .filter_map(|r| match reader(r)?.kind {
                        InstKind::Copy { dst, .. } => Some(dst),
                        _ => None,
                    }),
            );
        },
        |v| {
            let other = |r: &Use| {
                reader(r).is_none_or(|inst| {
                    !std::ptr::eq(inst, call) && !matches!(inst.kind, InstKind::Copy { .. })
                })
            };
            match shape.readers(v).iter().any(other) {
                true => Visit::Stop(()),
                false => Visit::Expand,
            }
        },
    );
    other == Answer::Known(None)
}

/// What [`class_attrs_rebound`] finds: the attributes a module's code binds on its classes or
/// their instances, and the stores giving an instance a new subclass of its own class
/// ([`own_class_swap`]), with the names their namespaces bind, `__class__` included.
struct RebindingStores {
    rebound: FxHashSet<(String, String)>,
    swaps: FxHashMap<String, BTreeSet<String>>,
}

/// What a module-level constant is bound to, behind `var` (through copies): a string literal
/// (`Ok`), or the fully qualified name of another constant (`Err`): an imported name
/// (`from pkg.keys import OTHER`) or an attribute of an imported module (`keys.OTHER`). A
/// name the module body loads by name instead of by its value is not bound on every path
/// before (a star import, a branch), so it is no constant. The walk takes at most
/// `MAX_ALIAS_CHASE` instructions before and between attribute loads, and at most
/// `MAX_CONSTANT_ATTRS` of those (`a1 = a0.x`, `a2 = a1.x`, ...): past either the value is no
/// constant, so each binding costs a bounded walk and keeps a bounded name.
fn constant_source<'a>(
    defs: &FxHashMap<VarId, &'a Inst>,
    imports: &FxHashMap<Span, String>,
    var: VarId,
) -> Option<Result<&'a str, String>> {
    // The attributes loaded on the way, the last one first.
    let mut attrs: Vec<&str> = Vec::new();
    let mut cur = var;
    let mut steps = 0;
    loop {
        if steps == MAX_ALIAS_CHASE {
            return None;
        }
        steps += 1;
        let inst = defs.get(&cur)?;
        match &inst.kind {
            InstKind::Const {
                literal: heki_ir::ConstLiteral::Str(s),
                ..
            } => return attrs.is_empty().then_some(Ok(s)),
            InstKind::Copy { src, .. } => cur = *src,
            InstKind::Import { .. } => {
                let mut fqn = imports.get(&inst.span)?.clone();
                for attr in attrs.iter().rev() {
                    fqn.push('.');
                    fqn.push_str(attr);
                }
                return Some(Err(fqn));
            }
            InstKind::AttrLoad { obj, attr, .. } => {
                if attrs.len() == MAX_CONSTANT_ATTRS {
                    return None;
                }
                attrs.push(attr);
                cur = *obj;
                steps = 0;
            }
            _ => return None,
        }
    }
}

/// The items of the tuple display of string constants behind `var` (through copies, `shape`),
/// bound to a name by the module body `f` ([`StrValue::Tuple`]): each a literal or another constant
/// ([`constant_source`]). A tuple of literals is one of the module's constants (`fixed`,
/// `heki_ir::ModuleConstants::str_tuples`), shared with it, and one naming another module's
/// constants is one only where the module's IR fixes the name (`fixed_import`,
/// `heki_ir::ModuleConstants::imported`), as for a string.
fn tuple_source(
    shape: &FnShape<'_>,
    defs: &FxHashMap<VarId, &Inst>,
    imports: &FxHashMap<Span, String>,
    var: VarId,
    fixed: Option<&Arc<[Arc<str>]>>,
    fixed_import: bool,
) -> Option<Box<[StrValue]>> {
    let f = shape.f;
    let InstKind::AllocBuiltin {
        dst,
        kind: BuiltinKind::Tuple,
        elems,
    } = &shape.inst(shape.copy_root(var))?.kind
    else {
        return None;
    };
    let dst = *dst;
    let sources: Vec<Result<&str, String>> = (elems.iter().enumerate())
        .map(|(i, e)| (!f.is_starred(dst, i)).then(|| constant_source(defs, imports, *e))?)
        .collect::<Option<_>>()?;
    if sources.iter().all(Result::is_ok) {
        return Some(
            fixed?
                .iter()
                .map(|t| StrValue::Literal(Arc::clone(t)))
                .collect(),
        );
    }
    let item = |source: Result<&str, String>| match source {
        Ok(text) => StrValue::Literal(Arc::from(text)),
        Err(fqn) => StrValue::Alias(fqn),
    };
    fixed_import.then(|| sources.into_iter().map(item).collect())
}

/// The annotation of the one parameter of the module function `f` when it is also its return
/// annotation (`def late(f: Callable[Q, R]) -> Callable[Q, R]`): `f` is identity-typed
/// ([`SparseDecls::identity_typed`]) when it names a type variable of its module, so the signature
/// says a call returns a value of its argument's type. A decorator replacing `f`, or a body
/// returning another value of that type, is not read.
fn identity_annotation(f: &IrFunction) -> Option<&str> {
    let [param] = f.params.as_slice() else {
        return None;
    };
    let words = |text: &str| -> String { text.split_whitespace().collect() };
    let annotation = param.annotation.as_deref()?;
    let same = (f.return_annotation.as_deref()).is_some_and(|r| words(r) == words(annotation));
    (same && f.owner_class_qualname.is_none() && !param.is_vararg && !param.is_kwarg)
        .then_some(annotation)
}

/// The parameters of `f` annotated `Callable[[A, B], R]`
/// ([`SparseDecls::callable_annotations`]).
fn callable_params_of(f: &IrFunction, decls: &ModuleDecls) -> Vec<CallableAnnotation> {
    (f.params.iter())
        .filter(|p| !p.is_vararg && !p.is_kwarg)
        .filter_map(|p| {
            Some(CallableAnnotation {
                site: CallableSite::Parameter,
                owner: f.qualname.as_str().into(),
                name: p.name.as_str().into(),
                classes: decls.callable_classes(p.annotation.as_deref()?)?,
            })
        })
        .collect()
}

/// [`SparseDecls::method_signature_classes`] of the method `f`: `None` when no annotation names
/// a class. A variadic parameter's annotation names the class of each item it takes, not of a
/// position, so it names none here.
fn signature_classes_of(f: &IrFunction, decls: &ModuleDecls) -> Option<SignatureClasses> {
    let classes = |annotation: Option<&str>| -> DeclaredClasses {
        match annotation.and_then(|a| decls.resolve_signature_ty(f, a)) {
            Some(Ty::Inst(obj)) => Box::new([obj.class.as_str().into()]),
            Some(Ty::Union(objs)) => objs.iter().map(|o| o.class.as_str().into()).collect(),
            _ => Box::default(),
        }
    };
    let params: Box<[DeclaredClasses]> = (f.params.iter())
        .map(|p| {
            classes(
                p.annotation
                    .as_deref()
                    .filter(|_| !p.is_vararg && !p.is_kwarg),
            )
        })
        .collect();
    let returns = classes(f.return_annotation.as_deref());
    let qualname = f.qualname.as_str().into();
    (params.iter().any(|p| !p.is_empty()) || !returns.is_empty()).then_some(SignatureClasses {
        qualname,
        params,
        returns,
    })
}

/// `FunctionDecl::readonly_params` and `FunctionDecl::mutable_params` of `f`.
fn param_accesses(f: &IrFunction, decls: &ModuleDecls) -> (u64, u64) {
    let resolve = |name: &str| decls.resolve_dotted(name, true);
    let (mut readonly, mut mutable) = (0, 0);
    for (i, p) in f.params.iter().enumerate().take(64) {
        let access = p
            .annotation
            .as_deref()
            .filter(|_| !p.is_vararg && !p.is_kwarg)
            .and_then(|a| param_access(a, &resolve));
        match access {
            Some(ParamAccess::ReadOnly) => readonly |= 1u64 << i,
            Some(ParamAccess::Mutable) => mutable |= 1u64 << i,
            None => {}
        }
    }
    (readonly, mutable)
}

/// `MUT108` metadata of the module's classes (`ClassDecl::is_frozen`, `container_fields`,
/// `readonly_attrs`, `decorators`, and `transform`), resolved through the module's imports, and
/// `MUT120`'s `ClassDecl::only_getters`.
fn readonly_metadata(input: &ModuleInput<'_>, decls: &mut ModuleDecls) {
    struct Found {
        qualname: String,
        is_frozen: bool,
        dataclass: Option<Dataclass>,
        fields: BTreeSet<String>,
        readonly: BTreeSet<String>,
        decorators: Vec<ClassDecorator>,
        transform: Option<Transform>,
    }
    let resolve = |name: &str| decls.resolve_dotted(name, true);
    let mut found: Vec<Found> = Vec::new();
    for body in input.ir.functions.iter().filter(|f| f.is_class_body) {
        let dataclass_call = (body.decorators.iter()).find_map(|d| dataclass_args(d, &resolve));
        let dataclass =
            (dataclass_call.as_deref()).map(|args| keyword_bool(args, "frozen") == Some(true));
        let named_tuple = decls.classes.get(&body.qualname).is_some_and(|c| {
            c.bases
                .iter()
                .any(|b| NAMED_TUPLE_BASES.contains(&b.as_str()))
        });
        let (mut fields, mut readonly) = (BTreeSet::new(), BTreeSet::new());
        let shape = FnShape::new(body);
        for ann in &body.local_annotations {
            let (q, container) = container_annotation(&ann.annotation, &resolve);
            if ann.target.contains('.') || container.is_none() {
                continue;
            }
            if !compares_false(&shape, ann.span, &resolve) {
                fields.insert(ann.target.clone());
            }
            // `Final` in the body of other classes declares a class-level constant.
            if q.read_only || q.is_final && (named_tuple || dataclass.is_some()) {
                readonly.insert(ann.target.clone());
            }
        }
        let decorators = body
            .decorators
            .iter()
            .filter_map(|d| {
                let (head, args) = decorator_parts(d);
                Some(ClassDecorator {
                    // A conditional decorator, of either branch, stays as one heki does not
                    // know: its empty head names nothing.
                    head: resolve(head).or_else(|| head.is_empty().then(String::new))?,
                    frozen: keyword_bool(args, "frozen"),
                    kw_only: PassedFlag::of_args(args, "kw_only"),
                    hash: dataclass_args(d, &resolve).map(|args| DataclassHash::of_args(&args)),
                })
            })
            .collect();
        found.push(Found {
            qualname: body.qualname.clone(),
            is_frozen: named_tuple || dataclass == Some(true),
            dataclass: dataclass_call.map(|args| {
                if keyword_bool(&args, "slots") == Some(true) {
                    Dataclass::Slots
                } else {
                    Dataclass::Defaults
                }
            }),
            fields,
            readonly,
            decorators,
            transform: body
                .decorators
                .iter()
                .find_map(|d| transform_decorator(d, &resolve)),
        });
    }
    // Instance attributes declared `self.x: Final[...]` in `__init__`.
    for f in &input.ir.functions {
        if let (Some(owner), Some(self_param)) = (&f.owner_class_qualname, f.params.first())
            && f.name == "__init__"
            && is_summarized_function(f)
            && !f.has_decorator(&["staticmethod", "classmethod"], heki_ast::Branches::Any)
        {
            let prefix = format!("{}.", self_param.name);
            let readonly = f
                .local_annotations
                .iter()
                .filter_map(|a| {
                    let (q, container) = container_annotation(&a.annotation, &resolve);
                    let attr = a.target.strip_prefix(&prefix)?;
                    (!attr.contains('.') && q.is_final && container.is_some())
                        .then(|| attr.to_owned())
                })
                .collect();
            found.push(Found {
                qualname: owner.clone(),
                is_frozen: false,
                dataclass: None,
                fields: BTreeSet::new(),
                readonly,
                decorators: Vec::new(),
                transform: None,
            });
        }
    }
    for f in found {
        if let Some(c) = decls.classes.get_mut(&f.qualname) {
            c.is_frozen |= f.is_frozen;
            c.dataclass = c.dataclass.or(f.dataclass);
            c.container_fields.extend(f.fields);
            c.readonly_attrs.extend(f.readonly);
            c.decorators.extend(f.decorators);
            c.transform = Transform::join(c.transform.take(), f.transform);
        }
    }
    // `MUT120`: the classes defining nothing but property getters.
    let only_getters: Vec<String> = decls
        .classes
        .iter()
        .filter(|(qualname, c)| {
            !c.members.is_empty()
                && c.members.iter().all(|m| {
                    let getter = decls
                        .definition_path(&format!("{qualname}.{m}"))
                        .into_owned();
                    c.properties.contains(m)
                        && decls.functions.get(&getter).is_some_and(|f| f.is_property)
                })
        })
        .map(|(qualname, _)| qualname.clone())
        .collect();
    for qualname in only_getters {
        if let Some(c) = decls.classes.get_mut(&qualname) {
            c.only_getters = true;
        }
    }
}

/// `ClassDecl::properties` of the module's classes: their methods decorated with `property`
/// (`abc.abstractproperty`) or with an accessor of one (`@x.setter`, `@x.deleter`,
/// `@x.getter`), and the class-body names bound to a call of the builtin `property`.
/// `functools.cached_property` is no data descriptor: a store sets the instance's attribute.
/// Also `ClassDecl::container_properties`: the getters among them annotated to return a
/// container.
fn class_properties(input: &ModuleInput<'_>, decls: &mut ModuleDecls) {
    let builtin_property = !decls.imports.contains_key("property")
        && !decls.functions.contains_key("property")
        && !decls.classes.contains_key("property");
    let resolve = |name: &str| decls.resolve_dotted(name, true);
    let mut found: Vec<(String, String)> = Vec::new();
    let mut containers: Vec<(String, String, ParamAccess)> = Vec::new();
    for f in &input.ir.functions {
        if f.is_class_body {
            let calls: FxHashSet<VarId> = f
                .blocks
                .iter()
                .flat_map(|b| &b.insts)
                .filter_map(|i| match &i.kind {
                    InstKind::Call { dst, callee, .. }
                        if builtin_property && callee == "property" =>
                    {
                        Some(*dst)
                    }
                    _ => None,
                })
                .collect();
            for inst in f.blocks.iter().flat_map(|b| &b.insts) {
                if let InstKind::Copy { dst, src } = &inst.kind
                    && calls.contains(src)
                    && let Some(name) = f.var_name(*dst).filter(|n| !n.starts_with('.'))
                {
                    found.push((f.qualname.clone(), name.to_owned()));
                }
            }
            continue;
        }
        // A method defined directly in its class (`C.m`, not `C.m.<locals>.f`), by the name the
        // class holds it under (`_C__key` of `def __key`), as the IR spells the attribute.
        let method = f.owner_class_qualname.as_deref().and_then(|owner| {
            let name = f.qualname.strip_prefix(owner)?.strip_prefix('.')?;
            (!name.contains('.')).then(|| (owner, mangling::member_name(&f.qualname)))
        });
        let Some((owner, name)) = method else {
            continue;
        };
        let getter = f.decorators.iter().any(|d| {
            decls.decorator_is(
                d,
                &["property", "abstractproperty"],
                heki_ast::Branches::Every,
            )
        });
        let accessor = f.decorators.iter().any(|d| {
            decorator_parts(d)
                .0
                .rsplit_once('.')
                .is_some_and(|(_, a)| matches!(a, "setter" | "deleter" | "getter"))
        });
        let container = f
            .return_annotation
            .as_deref()
            .filter(|_| getter)
            .and_then(|a| container_annotation(a, &resolve).1);
        if let Some(access) = container {
            containers.push((owner.to_owned(), name.clone().into_owned(), access));
        }
        if getter || accessor {
            found.push((owner.to_owned(), name.into_owned()));
        }
    }
    for (class, name) in found {
        if let Some(c) = decls.classes.get_mut(&class) {
            c.properties.insert(name);
        }
    }
    for (class, name, access) in containers {
        if let Some(c) = decls.classes.get_mut(&class) {
            c.container_properties.insert(name, access);
        }
    }
}

/// Whether the class-body statement at `span` assigns `field(..., compare=False)`
/// (`dataclasses.field`): the field is state outside the instance's value.
fn compares_false(
    shape: &FnShape<'_>,
    span: Span,
    resolve: &impl Fn(&str) -> Option<String>,
) -> bool {
    let body = shape.f;
    let insts = || body.blocks.iter().flat_map(|b| &b.insts);
    insts()
        .filter(|i| span.start <= i.span.start && i.span.end <= span.end)
        .any(|i| {
            let (name, kwargs) = match &i.kind {
                InstKind::Call { callee, kwargs, .. } => (Some(callee.clone()), kwargs),
                // `dataclasses.field(...)`: the receiver is a module-level name.
                InstKind::MethodCall {
                    recv,
                    method,
                    kwargs,
                    ..
                } => {
                    let module = insts().find_map(|j| match &j.kind {
                        InstKind::LoadGlobal { dst, name, .. } if dst == recv => Some(name),
                        _ => None,
                    });
                    (module.map(|m| format!("{m}.{method}")), kwargs)
                }
                _ => return false,
            };
            name.and_then(|n| resolve(&n)).as_deref() == Some("dataclasses.field")
                && kwargs.iter().any(|(k, v)| {
                    k.as_deref() == Some("compare") && shape.bool_const(*v) == Some(false)
                })
        })
}

/// Whether calling `f`, a function of the module `decls` describes, returns a fresh (async)
/// generator: a generator function whose every decorator keeps the call
/// ([`is_called_as_defined`]; a `@contextmanager` generator returns a context manager, which
/// runs the body at `with`). A generator expression is no generator function: its scope is
/// never called, and its body counts where it is written, where it is almost always consumed
/// (`sum(x for x in xs)`).
pub(crate) fn is_generator_function(f: &IrFunction, decls: &ModuleDecls) -> bool {
    f.name != "<genexpr>"
        && matches!(
            f.kind,
            FunctionKind::Generator | FunctionKind::AsyncGenerator
        )
        && is_called_as_defined(f, decls)
}

/// Every decorator of `f`, as the module `decls` describes binds it, keeps calling it what its
/// definition makes it ([`decorators::Decorator::keeps_call`]).
fn is_called_as_defined(f: &IrFunction, decls: &ModuleDecls) -> bool {
    decorators::all_keep(&f.decorators, decls, |d| d.keeps_call)
}

/// The qualnames of `ir` whose every definition past the `typing.overload` signatures runs its
/// body as written ([`FunctionDecl::runs_as_written`]).
fn definitions_run_as_written<'i>(ir: &'i ModuleIr, decls: &ModuleDecls) -> FxHashSet<&'i str> {
    // Per qualname: every decorator is known to keep the body, one names an accessor of the
    // name's property, and one definition is a builtin `property`.
    let mut seen: FxHashMap<&str, (bool, bool, bool)> = FxHashMap::default();
    for f in (ir.functions.iter()).filter(|f| is_summarized_function(f) && !is_overload(f)) {
        let accessor = |d: &String| {
            (decorator_parts(d).0.strip_prefix(f.name.as_str()))
                .and_then(|rest| rest.strip_prefix('.'))
                .is_some_and(|a| matches!(a, "setter" | "deleter" | "getter"))
        };
        let (kept, accessors, property) = seen.entry(&f.qualname).or_insert((true, false, false));
        for d in &f.decorators {
            if accessor(d) {
                *accessors = true;
            } else if decorators::is(d, decls, |k| k.name == "property") {
                *property = true;
            } else {
                *kept &= decorators::is(d, decls, |k| {
                    k.keeps_call || k.getter && k.modules.is_some()
                });
            }
        }
    }
    (seen.into_iter())
        .filter(|(_, (kept, accessors, property))| *kept && (!accessors || *property))
        .map(|(qualname, _)| qualname)
        .collect()
}

/// The objects the module `decls` binds the heads of `f`'s decorators to through its runtime
/// imports (`FunctionDecl::decorator_objects`), but the table's decorators that keep the call.
fn replacing_decorator_objects(f: &IrFunction, decls: &ModuleDecls) -> DecoratorObjects {
    (f.decorators.iter())
        .filter(|d| !decorators::is(d, decls, |k| k.keeps_call))
        .filter_map(|d| decls.resolve_dotted(decorator_parts(d).0, false))
        .map(Box::from)
        .collect()
}

/// The qualnames of `ir` with definitions a call binds differently
/// ([`FunctionDecl::definitions_differ`]): two that are no `typing.overload` signatures take
/// other parameters (names, kinds, which have defaults) or bind the receiver otherwise (the
/// receiver of a plain method, the class of a class method, nothing for a static method), or
/// one is not called as defined.
fn differing_definitions<'i>(ir: &'i ModuleIr, decls: &ModuleDecls) -> FxHashSet<&'i str> {
    let same = |a: &heki_ir::ParamInfo, b: &heki_ir::ParamInfo| {
        (a.name == b.name && a.has_default == b.has_default && a.kw_only == b.kw_only)
            && (a.pos_only == b.pos_only && a.is_vararg == b.is_vararg && a.is_kwarg == b.is_kwarg)
    };
    let receiver = |f: &IrFunction| {
        (
            f.has_decorator(&["staticmethod"], heki_ast::Branches::Any),
            f.has_decorator(&["classmethod"], heki_ast::Branches::Any),
        )
    };
    let alike = |a: &IrFunction, b: &IrFunction| {
        a.params.len() == b.params.len()
            && receiver(a) == receiver(b)
            && a.params.iter().zip(&b.params).all(|(p, q)| same(p, q))
            && is_called_as_defined(a, decls)
            && is_called_as_defined(b, decls)
    };
    let mut first: FxHashMap<&str, &IrFunction> = FxHashMap::default();
    let mut out = FxHashSet::default();
    for f in (ir.functions.iter()).filter(|f| is_summarized_function(f) && !is_overload(f)) {
        let seen = *first.entry(f.qualname.as_str()).or_insert(f);
        if !std::ptr::eq(seen, f) && !alike(seen, f) {
            out.insert(f.qualname.as_str());
        }
    }
    out
}

/// The qualnames of `ir` with definitions whose literal `True` / `False` defaults of the
/// parameters `init` and `kw_only` differ ([`FunctionDecl::flag_defaults_differ`]), past the
/// `typing.overload` signatures. A parameter one definition lacks is no literal there.
fn differing_flag_defaults(ir: &ModuleIr) -> FxHashSet<&str> {
    let flags = |f: &IrFunction| {
        ["init", "kw_only"].map(|name| {
            let default = f.params.iter().find(|p| p.name == name)?.default.as_ref()?;
            match crate::guards::literal_fact(default)?.literal {
                Some(LiteralValue::Bool(flag)) => Some(flag),
                _ => None,
            }
        })
    };
    let mut first: FxHashMap<&str, [Option<bool>; 2]> = FxHashMap::default();
    let mut out = FxHashSet::default();
    for f in (ir.functions.iter()).filter(|f| is_summarized_function(f) && !is_overload(f)) {
        let seen = *first.entry(f.qualname.as_str()).or_insert_with(|| flags(f));
        if seen != flags(f) {
            out.insert(f.qualname.as_str());
        }
    }
    out
}

/// Pass 2: Priority 3 class attribute types and module global instance types.
fn complete_decls(
    input: &ModuleInput<'_>,
    mut decls: ModuleDecls,
    project: &ProjectDecls,
    kb: &EffectiveEcosystemKb,
) -> ModuleDecls {
    // The types the store types' first round infers, which the field values read again.
    let kept = crate::infer::KeptTypes::default();
    let cx = TypeCtx::new(input, project, kb);
    // A base imported from a project module that re-exports a library class is known only now
    // that the project is: its chase ends at the name the re-export imported
    // (`django.db.models.QuerySet`), which names the class the catalog lists as it does when a
    // module imports that name itself (`structural_decls`).
    for class in decls.classes.values_mut() {
        for base in &mut class.bases {
            if let Some(listed) = kb.class_aliases.get(&project.canonical(base)) {
                base.clone_from(listed);
            }
        }
    }
    for d in decls.functions.values_mut() {
        d.offloaded_by = d.offloading(project, kb);
    }
    // Classes come from the semantic model, IR classes and methods from the IR of the same
    // AST, so every IR class is declared; one that is not gets no attribute types.
    let mut optional_attrs: Vec<(&str, &str)> = Vec::new();
    for f in &input.ir.functions {
        if f.is_class_body {
            // Class-body annotations (`fields: list[Field]`, dataclass / pydantic fields).
            for ann in &f.local_annotations {
                if ann.target.contains('.') {
                    continue;
                }
                if annotation_allows_none(&ann.annotation) {
                    optional_attrs.push((&f.qualname, &ann.target));
                }
                if let Some(t) = cx.module.resolve_annotation_ty(&ann.annotation)
                    && let Some(class) = decls.classes.get_mut(&f.qualname)
                {
                    class.attr_types.entry(ann.target.clone()).or_insert(t);
                }
            }
            continue;
        }
        if f.is_module_body {
            continue;
        }
        let (Some(class), Some(self_param)) = (
            f.owner_class_qualname
                .as_ref()
                .and_then(|owner| decls.classes.get_mut(owner)),
            f.params.first(),
        ) else {
            continue;
        };
        if f.has_decorator(&["staticmethod", "classmethod"], heki_ast::Branches::Any) {
            continue;
        }
        let prefix = format!("{}.", self_param.name);
        for ann in &f.local_annotations {
            let attr = ann.target.strip_prefix(&prefix);
            let Some(attr) = attr.filter(|a| !a.contains('.')) else {
                continue;
            };
            if annotation_allows_none(&ann.annotation)
                && let Some(owner) = &f.owner_class_qualname
            {
                optional_attrs.push((owner, attr));
            }
            if let Some(t) = cx.module.resolve_annotation_ty(&ann.annotation) {
                class.attr_types.insert(attr.to_owned(), t);
            }
        }
    }
    // After the annotations, which type every store of the attributes they declare.
    stores::record(input, project, kb, &mut decls, &kept);
    for (qualname, attr) in optional_attrs {
        if let Some(class) = decls.classes.get_mut(qualname) {
            let mut unowned: Vec<Box<str>> = std::mem::take(&mut class.unowned_attrs).into();
            unowned.push(Box::from(attr));
            unowned.sort_unstable();
            unowned.dedup();
            class.unowned_attrs = unowned.into_boxed_slice();
        }
    }
    crate::capacity::record(input, &cx, &mut decls);
    let cx = cx.keeping_types(&kept, crate::infer::Keeping::Shares);
    decls.field_values = fields::field_values(input, &cx, &decls);
    forwarded::complete(input, &mut decls, project);
    handed::complete(input, &mut decls, project, kb);
    decls
}

/// Whether the declarations keep an inferred type of a global or a `self` attribute: an
/// instance, a union of instances, a class object (`FACTORY: type[Model] = Model`,
/// `self.kind = kind` of a `kind: type[Model]`), or a coroutine of one (`self.ready =
/// self.setup()`, awaited in another method), or a `functools.partial` object of named objects
/// (`MARK: Final = partial(mark, deep=True)`), which a call through the name calls
/// ([`Ty::Partial`]), or a getter object (`_KEY = attrgetter("name")`, [`Ty::Getter`]). A name
/// bound to a named object itself is an alias ([`module_aliases`]).
fn kept_in_declarations(t: &Ty) -> bool {
    match t {
        Ty::Inst(_) | Ty::Union(_) | Ty::Class(_) | Ty::Getter(_) => true,
        Ty::Partial(callable, ..) => !Ty::named(callable).is_empty(),
        Ty::Coroutine(result) => kept_in_declarations(result),
        _ => false,
    }
}

/// The library method a call of the getter object `getter` runs.
pub(crate) fn getter_call(getter: &Getter) -> String {
    format!("{}.__call__", getter.class())
}

fn module_scope(semantic: &SemanticModel) -> Option<heki_semantic::ScopeId> {
    semantic
        .scopes
        .iter()
        .find(|s| s.kind == ScopeKind::Module)
        .map(|s| s.id)
}

/// Functions that get their own `FuncKey` summary (class bodies are folded away).
pub(crate) fn is_summarized_function(f: &IrFunction) -> bool {
    !f.is_class_body && !f.is_module_body
}

/// A `@typing.overload` signature.
pub(crate) fn is_overload(f: &IrFunction) -> bool {
    f.has_decorator(&["overload"], heki_ast::Branches::Every)
}

/// `FuncKey` qualname of an IR function (`<module>` for the module body).
pub fn func_qualname(f: &IrFunction) -> &str {
    if f.is_module_body {
        "<module>"
    } else {
        &f.qualname
    }
}

/// A bound method a variable holds ([`TypeCtx::held_method`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeldMethod {
    /// The receiver the method is bound to.
    pub recv: VarId,
    /// The method's name.
    pub name: String,
    /// Whether `getattr` gives a default where the receiver lacks the method.
    pub default: bool,
}

/// An attribute read an instruction makes ([`TypeCtx::attr_read_of`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadOfAttr {
    /// The variable the read value goes to.
    pub dst: VarId,
    /// The object read.
    pub obj: VarId,
    /// The attribute's name.
    pub attr: String,
    /// Whether the read is a call of `getattr`, not an attribute load.
    pub by_getattr: bool,
    /// Whether `getattr` gives a default where the object lacks the attribute.
    pub default: bool,
}

/// `(dst, obj)` of an instruction loading the namespace of `obj`, the dict of its attributes:
/// `obj.__dict__`, or `vars(obj)`, which returns it (`val` gives what the called name holds: the
/// builtin itself, not a name shadowing it).
pub(crate) fn namespace_load<'v>(
    kind: &InstKind,
    val: impl FnOnce(VarId) -> Option<&'v Val>,
) -> Option<(VarId, VarId)> {
    if let InstKind::AttrLoad { dst, obj, attr } = kind
        && attr == "__dict__"
    {
        return Some((*dst, *obj));
    }
    plain_call(kind, &["builtins.vars"], val)
        .filter(|(_, _, args)| args.len() == 1)
        .map(|(_, dst, args)| (dst, args[0]))
}

/// Which of the objects `fqns` the call `kind`, without keywords or a `*` argument, calls, with
/// its result and its arguments ([`plain_callee`]; `builtins.setattr(obj, name, v)` calls
/// `builtins.setattr`).
pub(crate) fn plain_call<'k, 'v>(
    kind: &'k InstKind,
    fqns: &[&'static str],
    val: impl FnOnce(VarId) -> Option<&'v Val>,
) -> Option<(&'static str, VarId, &'k [VarId])> {
    let (callee, dst, args) = plain_callee(kind, val)?;
    Some((fqns.iter().copied().find(|fqn| callee.is(fqn))?, dst, args))
}

/// The object the call `kind`, without keywords or a `*` argument, calls, with its result and
/// its arguments: the one its callee holds (`val`, as for [`namespace_load`]), or the member of
/// the module or class a method is called on, as [`TypeCtx::method_call_targets`] names it.
pub(crate) fn plain_callee<'k, 'v>(
    kind: &'k InstKind,
    val: impl FnOnce(VarId) -> Option<&'v Val>,
) -> Option<(PlainCallee<'k, 'v>, VarId, &'k [VarId])> {
    let (callee, dst, args) = match kind {
        InstKind::Call {
            dst,
            callee_var: Some(f),
            args,
            kwargs,
            star_from: None,
            ..
        } if kwargs.is_empty() => match val(*f)? {
            Val::Ref(fqn) => (PlainCallee::Named(fqn), dst, args),
            _ => return None,
        },
        InstKind::MethodCall {
            dst,
            recv,
            method,
            args,
            kwargs,
            star_from: None,
            ..
        } if kwargs.is_empty() => match val(*recv)? {
            Val::Ref(owner) => (PlainCallee::Member { owner, method }, dst, args),
            _ => return None,
        },
        _ => return None,
    };
    Some((callee, *dst, args.as_slice()))
}

/// The object a plain call calls ([`plain_callee`]).
#[derive(Debug, Clone, Copy)]
pub(crate) enum PlainCallee<'k, 'v> {
    /// The one a name holds, by fqn.
    Named(&'v str),
    /// The member `method` of the module or class `owner` (fqn).
    Member { owner: &'v str, method: &'k str },
}

impl<'v> PlainCallee<'_, 'v> {
    /// Whether this is the object `fqn`.
    pub(crate) fn is(self, fqn: &str) -> bool {
        match self {
            Self::Named(named) => named == fqn,
            Self::Member { owner, method } => {
                fqn.strip_suffix(method).and_then(|o| o.strip_suffix('.')) == Some(owner)
            }
        }
    }

    /// Its fqn.
    pub(crate) fn fqn(self) -> Cow<'v, str> {
        match self {
            Self::Named(named) => Cow::Borrowed(named),
            Self::Member { owner, method } => Cow::Owned(format!("{owner}.{method}")),
        }
    }
}

/// Variables that alias `root` through `Copy` and phis whose inputs all alias it.
pub fn self_aliases(f: &IrFunction, root: VarId) -> FxHashSet<VarId> {
    aliases_of(f, [root])
}

/// Variables that are one of `roots` through `Copy` and phis whose inputs all are.
pub fn aliases_of(f: &IrFunction, roots: impl IntoIterator<Item = VarId>) -> FxHashSet<VarId> {
    let mut set: FxHashSet<VarId> = roots.into_iter().collect();
    loop {
        let before = set.len();
        for bb in &f.blocks {
            for phi in &bb.phis {
                if !phi.incoming.is_empty()
                    && phi
                        .incoming
                        .iter()
                        .all(|(_, v)| set.contains(v) || *v == phi.dst)
                {
                    set.insert(phi.dst);
                }
            }
            for inst in &bb.insts {
                if let InstKind::Copy { dst, src } = &inst.kind
                    && set.contains(src)
                {
                    set.insert(*dst);
                }
            }
        }
        if set.len() == before {
            return set;
        }
    }
}

// ------------------------------------------------------------------------------ type inference

/// What a call passes at position `index` (the receiver not counted) or by `keyword`, for the
/// catalog's argument cases (`heki_kb::EcosystemEntry::case_for`), as `fact` describes it;
/// `None` when it passes nothing there. Nothing is known of an argument `*` / `**` unpacking
/// may pass.
pub(crate) fn passed_arg(
    args: &[VarId],
    kwargs: &[(Option<String>, VarId)],
    star_from: Option<u8>,
    at: (Option<u8>, Option<&str>),
    fact: impl Fn(VarId) -> ArgFact,
) -> Option<ArgFact> {
    match bound_arg(args, kwargs, star_from, at) {
        BoundArg::Var(v) => Some(fact(v)),
        BoundArg::Unpacked => Some(ArgFact::default()),
        BoundArg::Unbound => None,
    }
}

/// How deep a call of the library function `symbol` copies its argument through the copy
/// protocol, whose hooks the argument's class decides ([`ProjectDecls::copy_of`]): `copy.copy`
/// shallow, `copy.deepcopy` deep. Other copies make an object of another class (`list(x)`) or
/// run the constructor (`dataclasses.replace`).
pub(crate) fn copy_protocol_depth(symbol: &str) -> Option<CopyDepth> {
    match symbol {
        "copy.copy" => Some(CopyDepth::Shallow),
        "copy.deepcopy" => Some(CopyDepth::Deep),
        _ => None,
    }
}

/// How a call of the library function `symbol` makes a new instance of its argument's class
/// with some fields changed ([`ProjectDecls::replace_constructs`]): `dataclasses.replace` and
/// `copy.replace`, each taking the original first and only by position.
pub(crate) fn replace_protocol(symbol: &str) -> Option<Replace> {
    match symbol {
        "dataclasses.replace" => Some(Replace::Dataclass),
        "copy.replace" => Some(Replace::Method),
        _ => None,
    }
}

/// [`replace_protocol`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Replace {
    /// `dataclasses.replace`: it calls the class of a dataclass instance with the fields, and
    /// raises `TypeError` for an instance of any other class.
    Dataclass,
    /// `copy.replace`: it calls `__replace__` of the original's class, which raises
    /// `TypeError` where no class along the MRO defines it.
    Method,
}

/// The variable a call passes at position `index` or by `keyword` ([`passed_arg`]).
pub(crate) fn passed_var(
    args: &[VarId],
    kwargs: &[(Option<String>, VarId)],
    star_from: Option<u8>,
    at: (Option<u8>, Option<&str>),
) -> Option<VarId> {
    match bound_arg(args, kwargs, star_from, at) {
        BoundArg::Var(v) => Some(v),
        BoundArg::Unbound | BoundArg::Unpacked => None,
    }
}

/// Whether the value `names` holds, passed as the names an import takes from its module
/// (`__import__`'s `fromlist`), is empty: `None` or an empty display, against a display of
/// elements none of which unpacks an iterable. A list counts only when the call is all that
/// reads it ([`read_once`]). `None` for any other value.
fn takes_no_names(shape: &FnShape<'_>, names: VarId) -> Option<bool> {
    let root = shape.copy_root(names);
    let displayed =
        |elems: &[VarId]| (shape.first_starred(root).is_none()).then_some(elems.is_empty());
    match &shape.inst(root)?.kind {
        InstKind::Const {
            literal: ConstLiteral::None,
            ..
        } => Some(true),
        InstKind::AllocBuiltin {
            kind: BuiltinKind::Tuple,
            elems,
            ..
        } => displayed(elems),
        InstKind::AllocBuiltin {
            kind: BuiltinKind::List,
            elems,
            ..
        } if read_once(shape, root) => displayed(elems),
        _ => None,
    }
}

/// Whether one instruction, and copies, are all that read the value `root`: the call passing
/// it then gets the object as it was made. Another reader may change it first
/// (`names.clear()`, `names.append(n)`, a callee or a closure holding it), and a phi or a
/// terminator hands it on.
fn read_once(shape: &FnShape<'_>, root: VarId) -> bool {
    let f = shape.f;
    let copied = |read: &Use| match *read {
        Use::Inst(b, i) => match &f.block(b).insts[i as usize].kind {
            InstKind::Copy { dst, .. } => Some(Some(*dst)),
            _ => Some(None),
        },
        Use::Phi(..) | Use::Terminator(_) => None,
    };
    let copies = |v: VarId, out: &mut Vec<VarId>| {
        out.extend(shape.readers(v).iter().filter_map(|r| copied(r).flatten()));
    };
    let budget = Budget::of_function("heki_effect::resolver::read_once", f);
    let mut reads = 0;
    let walked = reach(&budget, [root], copies, |v| {
        let only_once = shape.readers(v).iter().all(|r| match copied(r) {
            Some(Some(_)) => true,
            Some(None) => {
                reads += 1;
                reads == 1
            }
            None => false,
        });
        match only_once {
            true => Visit::Expand,
            false => Visit::Stop(()),
        }
    });
    walked == Answer::Known(None) && reads == 1
}

/// What a call binds to a parameter of the callable ([`bound_arg`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BoundArg {
    Var(VarId),
    /// No argument: the parameter keeps its default.
    Unbound,
    /// `*` or `**` unpacking may pass the argument.
    Unpacked,
}

/// What a call binds to the parameter at position `index` that the keyword `keyword` also
/// names (`None`: a parameter taken by position only, which a `**` mapping does not bind, as
/// for `list(iterable)`).
pub(crate) fn bound_arg(
    args: &[VarId],
    kwargs: &[(Option<String>, VarId)],
    star_from: Option<u8>,
    (index, keyword): (Option<u8>, Option<&str>),
) -> BoundArg {
    if let Some(k) = keyword
        && let Some((_, v)) = kwargs.iter().find(|(name, _)| name.as_deref() == Some(k))
    {
        return BoundArg::Var(*v);
    }
    let position = index.map(|i| (i, args.get(usize::from(i))));
    match position {
        Some((i, _)) if star_from.is_some_and(|s| i >= s) => BoundArg::Unpacked,
        Some((_, Some(v))) => BoundArg::Var(*v),
        _ if keyword.is_some() && kwargs.iter().any(|(name, _)| name.is_none()) => {
            BoundArg::Unpacked
        }
        _ => BoundArg::Unbound,
    }
}

/// The constant `var` holds (through copies), with `def` giving each variable's definition: a
/// literal, or the module constant `globals` gives the read of ([`TypeCtx::module_constant`]).
pub(crate) fn literal<'i>(
    def: impl Fn(VarId) -> Option<&'i Inst>,
    globals: &dyn Fn(&Inst) -> Option<LiteralValue>,
    var: VarId,
) -> Option<LiteralValue> {
    let inst = copy_root(def, var)?;
    match &inst.kind {
        InstKind::Const { literal, .. } => literal_value(literal),
        _ => globals(inst),
    }
}

/// The literal of the constant `var` holds (through copies), with `def` giving each variable's
/// definition.
pub(crate) fn const_literal<'i>(
    def: impl Fn(VarId) -> Option<&'i Inst>,
    var: VarId,
) -> Option<&'i ConstLiteral> {
    match copy_root_kind(def, var)? {
        InstKind::Const { literal, .. } => Some(literal),
        _ => None,
    }
}

/// What defines the value `var` copies, through local copies.
fn copy_root_kind<'i>(def: impl Fn(VarId) -> Option<&'i Inst>, var: VarId) -> Option<&'i InstKind> {
    copy_root(def, var).map(|inst| &inst.kind)
}

/// The instruction defining the value `var` copies, through local copies.
fn copy_root<'i>(def: impl Fn(VarId) -> Option<&'i Inst>, var: VarId) -> Option<&'i Inst> {
    let mut cur = var;
    // Copies of an SSA variable form a tree, so the walk ends.
    loop {
        let inst = def(cur)?;
        match &inst.kind {
            InstKind::Copy { src, .. } => cur = *src,
            _ => return Some(inst),
        }
    }
}

/// A literal's value, as a catalog case compares it.
pub(crate) fn literal_value(literal: &ConstLiteral) -> Option<LiteralValue> {
    match literal {
        ConstLiteral::Bool(b) => Some(LiteralValue::Bool(*b)),
        ConstLiteral::Int(n) => Some(LiteralValue::Int(*n)),
        ConstLiteral::Float(f) => f.parse().ok().map(LiteralValue::Float),
        ConstLiteral::Str(s) => Some(LiteralValue::Str(s.clone())),
        _ => None,
    }
}

/// [`ArgFact`] of `var`: its constant (a literal, or a module constant bound once that
/// `globals` gives, [`TypeCtx::module_constant`]), the class `class_of` gives it, the flags it
/// sets through the named objects `name_of` gives its operands, and whether it names a file
/// ([`names_a_file`], `files` giving the module constants that do,
/// [`TypeCtx::names_file_constant`]). A library module variable passed as it is has the class
/// `variable_class` gives its name ([`ProjectDecls::followed_module_variable`]).
pub(crate) fn arg_fact<'i>(
    def: impl Fn(VarId) -> Option<&'i Inst>,
    class_of: impl Fn(VarId) -> Option<String>,
    name_of: impl Fn(VarId) -> Option<String>,
    variable_class: &dyn Fn(&str) -> Option<String>,
    globals: &dyn Fn(&Inst) -> Option<LiteralValue>,
    files: &dyn Fn(&Inst) -> bool,
    var: VarId,
) -> ArgFact {
    ArgFact {
        literal: literal(&def, globals, var),
        names_file: names_a_file(&def, &name_of, globals, files, var),
        class: none_class(&def, var)
            .or_else(|| class_of(var))
            .or_else(|| variable_class(&name_of(var)?)),
        flags: set_flags(&def, &name_of, var),
        ..ArgFact::default()
    }
}

/// The class of `var` when it is the constant `None`, so a catalog case can test for an
/// argument left out by passing `None`.
fn none_class<'i>(def: &impl Fn(VarId) -> Option<&'i Inst>, var: VarId) -> Option<String> {
    matches!(const_literal(def, var), Some(ConstLiteral::None))
        .then(|| "builtins.NoneType".to_owned())
}
/// Functions whose result is a path or text made only from their arguments, by the name the
/// module resolves them to.
const PATH_FUNCTIONS: &[&str] = &[
    "builtins.str",
    "os.fspath",
    "os.path.join",
    "os.path.abspath",
    "os.path.dirname",
    "os.path.realpath",
    "os.path.normpath",
    "pathlib.Path",
    "pathlib.PurePath",
];

/// `pathlib.Path` methods whose result is a path made from the receiver and the arguments.
const PATH_METHODS: &[&str] = &[
    "joinpath",
    "with_suffix",
    "with_name",
    "resolve",
    "absolute",
];

/// How a value is built, as far as [`names_a_file`] reads it.
pub(crate) enum PathStep<'i> {
    /// A string literal.
    Text(&'i str),
    /// `__file__`, the module's own file.
    ModuleFile,
    Copy(VarId),
    /// `lhs + rhs`.
    Concat(VarId, VarId),
    /// `lhs / rhs`.
    Join(VarId, VarId),
    /// `obj.parent`.
    Parent(VarId),
    /// A [`PATH_FUNCTIONS`] call (the called object or receiver resolved by `name_of`), with
    /// its arguments.
    Function(&'i [VarId]),
    /// A [`PATH_METHODS`] call on the receiver, with its arguments.
    Method(VarId, &'i [VarId]),
    /// Anything else: a module constant, a parameter, a phi, an f-string, another call.
    Other(Option<&'i Inst>),
}

/// The step `var` is built by: a copy, `+`, `/`, and `.parent` are made from their operands, a
/// [`PATH_FUNCTIONS`] call from its arguments, and a [`PATH_METHODS`] call from its receiver and
/// arguments.
pub(crate) fn path_step<'i>(
    def: &impl Fn(VarId) -> Option<&'i Inst>,
    name_of: &impl Fn(VarId) -> Option<String>,
    var: VarId,
) -> PathStep<'i> {
    let path_function =
        |name: Option<String>| name.filter(|n| PATH_FUNCTIONS.contains(&n.as_str()));
    let inst = def(var);
    match inst.map(|i| &i.kind) {
        Some(InstKind::Const {
            literal: ConstLiteral::Str(text),
            ..
        }) => PathStep::Text(text),
        Some(InstKind::LoadGlobal { name, .. }) if name == "__file__" => PathStep::ModuleFile,
        Some(InstKind::Copy { src, .. }) => PathStep::Copy(*src),
        Some(InstKind::BinOp {
            op: BinOpKind::Add,
            lhs,
            rhs,
            ..
        }) => PathStep::Concat(*lhs, *rhs),
        Some(InstKind::BinOp {
            op: BinOpKind::Div,
            lhs,
            rhs,
            ..
        }) => PathStep::Join(*lhs, *rhs),
        Some(InstKind::AttrLoad { obj, attr, .. }) if attr == "parent" => PathStep::Parent(*obj),
        Some(InstKind::Call {
            callee_var, args, ..
        }) => match path_function(callee_var.and_then(name_of)) {
            Some(_) => PathStep::Function(args),
            None => PathStep::Other(inst),
        },
        Some(InstKind::MethodCall {
            recv, method, args, ..
        }) => match path_function(name_of(*recv).map(|m| format!("{m}.{method}"))) {
            Some(_) => PathStep::Function(args),
            None if PATH_METHODS.contains(&method.as_str()) => PathStep::Method(*recv, args),
            None => PathStep::Other(inst),
        },
        _ => PathStep::Other(inst),
    }
}

/// How a value is built, as far as [`names_a_file`] reads it.
enum FilePart {
    /// A part that names a file by itself (`true`), or one that may not.
    Leaf(bool),
    /// A value made only from these parts.
    Made(Vec<VarId>),
}

/// What `var` is built from ([`path_step`]): a string literal or a module string constant bound
/// once (`globals`, read by name, through an import, or as a module's attribute) names a file
/// when it does by itself ([`heki_kb::sqlite::part_names_file`]), a module constant that names one
/// (`files`, [`ModuleDecls::file_constants`]) names one, and so does `__file__`. Anything else (a
/// parameter, a phi, an f-string, an environment lookup, another attribute or call) may name an
/// in-memory database.
fn file_part<'i>(
    def: &impl Fn(VarId) -> Option<&'i Inst>,
    name_of: &impl Fn(VarId) -> Option<String>,
    globals: &dyn Fn(&Inst) -> Option<LiteralValue>,
    files: &dyn Fn(&Inst) -> bool,
    var: VarId,
) -> FilePart {
    let names_file = |inst: &Inst| {
        files(inst)
            || matches!(globals(inst), Some(LiteralValue::Str(text)) if part_names_file(&text))
    };
    match path_step(def, name_of, var) {
        PathStep::Text(text) => FilePart::Leaf(part_names_file(text)),
        PathStep::ModuleFile => FilePart::Leaf(true),
        PathStep::Copy(src) | PathStep::Parent(src) => FilePart::Made(vec![src]),
        PathStep::Concat(lhs, rhs) | PathStep::Join(lhs, rhs) => FilePart::Made(vec![lhs, rhs]),
        PathStep::Function(args) => FilePart::Made(args.to_vec()),
        PathStep::Method(recv, args) => {
            FilePart::Made(std::iter::once(recv).chain(args.iter().copied()).collect())
        }
        PathStep::Other(inst) => FilePart::Leaf(inst.is_some_and(names_file)),
    }
}

/// Whether `var` is established to name a file (`ArgFact::names_file`): every part it is built
/// from ([`file_part`]) names one, within [`MAX_PARAMETER_STEPS`] values.
pub(crate) fn names_a_file<'i>(
    def: &impl Fn(VarId) -> Option<&'i Inst>,
    name_of: &impl Fn(VarId) -> Option<String>,
    globals: &dyn Fn(&Inst) -> Option<LiteralValue>,
    files: &dyn Fn(&Inst) -> bool,
    var: VarId,
) -> bool {
    let budget = Budget::unmetered("heki_effect::resolver::names_a_file");
    let mut steps = 0usize;
    let mut leaves = 0usize;
    let part = |v| file_part(def, name_of, globals, files, v);
    let not_a_file = reach(
        &budget,
        [var],
        |v, next| {
            if let FilePart::Made(parts) = part(v) {
                next.extend(parts);
            }
        },
        |v| {
            steps += 1;
            match part(v) {
                _ if steps > MAX_PARAMETER_STEPS => Visit::Stop(()),
                FilePart::Leaf(true) => {
                    leaves += 1;
                    Visit::Prune
                }
                FilePart::Leaf(false) => Visit::Stop(()),
                FilePart::Made(_) => Visit::Expand,
            }
        },
    );
    not_a_file == Answer::Known(None) && leaves > 0
}

/// Builtins whose result is text made from their argument (`str(path)`, `os.fspath(path)`).
const TEXT_OF_ARGUMENT: &[&str] = &["str", "os.fspath", "Path", "pathlib.Path"];

/// Whether `var` may hold a value its function computes from one of its parameters (`is_param`):
/// the parameter, through copies, the phis `phi_inputs` lists the inputs of (it returns whether
/// the value is a phi), operators (`name + ".db"`), and [`TEXT_OF_ARGUMENT`]. Any other value,
/// an f-string included, is opaque: an argument heki cannot evaluate is one the call waits on
/// (R6). Past its budget the value may be.
pub(crate) fn from_parameter<'i>(
    def: &impl Fn(VarId) -> Option<&'i Inst>,
    phi_inputs: &dyn Fn(VarId, &mut Vec<VarId>) -> bool,
    is_param: &dyn Fn(VarId) -> bool,
    var: VarId,
) -> bool {
    let budget = Budget::unmetered("heki_effect::resolver::from_parameter");
    let mut steps = 0usize;
    let found = reach(
        &budget,
        [var],
        |v, next| {
            if phi_inputs(v, next) {
                return;
            }
            match def(v).map(|i| &i.kind) {
                Some(InstKind::Copy { src, .. }) => next.push(*src),
                Some(InstKind::BinOp { lhs, rhs, .. }) => next.extend([*lhs, *rhs]),
                Some(InstKind::Call { callee, args, .. })
                    if TEXT_OF_ARGUMENT.contains(&callee.as_str()) =>
                {
                    next.extend(args.iter().copied());
                }
                _ => {}
            }
        },
        |v| {
            steps += 1;
            if is_param(v) || steps > MAX_PARAMETER_STEPS {
                Visit::Stop(())
            } else {
                Visit::Expand
            }
        },
    );
    found != Answer::Known(None)
}

/// The values [`from_parameter`] and [`names_a_file`] look at, at most: past them the value may
/// come from a parameter, or name an in-memory database.
const MAX_PARAMETER_STEPS: usize = 64;

/// The named objects `var` sets with `|` (`ArgFact::flags`), through copies. Each value is
/// visited once: `f1 = f0 | f0` shares its operands.
fn set_flags<'i>(
    def: &impl Fn(VarId) -> Option<&'i Inst>,
    name_of: &impl Fn(VarId) -> Option<String>,
    var: VarId,
) -> Vec<String> {
    let mut flags: Vec<String> = Vec::new();
    let mut seen: FxHashSet<VarId> = FxHashSet::default();
    let mut stack = vec![var];
    while let Some(v) = stack.pop() {
        if !seen.insert(v) {
            continue;
        }
        match def(v).map(|i| &i.kind) {
            Some(InstKind::Copy { src, .. }) => stack.push(*src),
            Some(InstKind::BinOp {
                op: BinOpKind::BitOr,
                lhs,
                rhs,
                ..
            }) => stack.extend([*lhs, *rhs]),
            _ => {
                if let Some(name) = name_of(v)
                    && !flags.contains(&name)
                {
                    flags.push(name);
                }
            }
        }
    }
    flags
}

/// Inferred value of an SSA variable.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Val {
    /// A named object: module, class, function, or external symbol (by fqn).
    Ref(String),
    /// An instance of the class `fqn`, and which classes it may be.
    Inst(String, InstReach),
    /// A class object that is `fqn` or one of its subclasses ([`Ty::Class`]).
    Class(String),
    /// `super()` inside a method of class `fqn`.
    Super(String),
    /// An instance of one of the classes of a [`Ty::Union`] (sorted).
    Union(UnionMembers),
    /// One of several named objects ([`Ty::OneOf`]).
    OneOf(Arc<[String]>),
    /// A value of an open type ([`Ty::is_open`]): the value it holds is one candidate only.
    Open(Box<Val>),
}

/// The members of a [`Val::Union`]: it reads as their classes (sorted), and keeps the classes
/// each member rules out ([`crate::types::Obj::excluded`]), which a call on a protocol member
/// honours as on a lone instance of the protocol ([`TypeCtx::dispatch_classes`]).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct UnionMembers {
    classes: Vec<String>,
    /// What each class rules out, by position. `None` when no member rules out a class.
    excluded: Option<Box<[Excluded]>>,
}

impl UnionMembers {
    /// Each class with the classes it rules out.
    pub(crate) fn with_excluded(&self) -> impl Iterator<Item = (&String, &Excluded)> {
        let excluded = |i: usize| self.excluded.as_ref().map_or(Excluded::NONE, |e| &e[i]);
        (self.classes.iter().enumerate()).map(move |(i, class)| (class, excluded(i)))
    }
}

/// Members ruling out no class.
impl From<Vec<String>> for UnionMembers {
    fn from(classes: Vec<String>) -> Self {
        UnionMembers {
            classes,
            excluded: None,
        }
    }
}

impl std::ops::Deref for UnionMembers {
    type Target = [String];

    fn deref(&self) -> &[String] {
        &self.classes
    }
}

/// The classes an instance ([`Val::Inst`]) may be an instance of.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum InstReach {
    /// Its class or a project subclass, but none the classes ruled out are or derive from.
    Subclasses(Excluded),
    /// Exactly its class, never a subclass: the function constructs it by calling the class by
    /// name (`Inferred::exact`).
    Exact,
}

impl InstReach {
    /// May be its class or any project subclass.
    pub(crate) const ANY_SUBCLASS: &'static InstReach = &InstReach::Subclasses(Excluded::EMPTY);

    pub(crate) fn is_exact(&self) -> bool {
        matches!(self, InstReach::Exact)
    }
}

/// Where a method lookup starts ([`ProjectDecls::instance_targets_complete`]): on an instance,
/// whose own attributes Python reads first, or on a class object (`Service.fetch(service)`,
/// `cls.fetch(obj)`), which never reads an instance's.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum LookupOn {
    Instance,
    Class,
}

/// A receiver or callee as call resolution sees it, borrowed from a [`Val`].
#[derive(Debug, Clone, Copy)]
pub(crate) enum Recv<'v> {
    Ref(&'v str),
    /// An instance of the class or of a project subclass the classes ruled out do not cover.
    Inst(&'v str, &'v Excluded),
    /// An instance of exactly the class: a call on it runs what the class's MRO finds, and no
    /// subclass's override.
    Exact(&'v str),
    Class(&'v str),
    Super(&'v str),
}

impl Recv<'_> {
    /// Whether the receiver says nothing of the code a call on it runs: a value of `Any` or
    /// `object` ([`of_any_class`]), of `Callable` ([`is_any_callable`]), or of
    /// `types.ModuleType` ([`is_any_module`]), or a name nothing heki sees binds
    /// ([`is_unbound_name`]: one a star import of a library binds, or none, and the call raises
    /// `NameError`). Its library name (`typing.Any.save`, `types.ModuleType.run`,
    /// `builtins.undefined`) is no library's function, so the call is unresolved, with effects
    /// heki does not know.
    fn says_nothing(self) -> bool {
        match self {
            Recv::Inst(class, _) | Recv::Exact(class) | Recv::Class(class) => {
                of_any_class(class) || is_any_callable(class) || is_any_module(class)
            }
            Recv::Ref(fqn) => is_unbound_name(fqn),
            Recv::Super(_) => false,
        }
    }
}

/// Whether a value of `class` may be an object of any class: `Any` and `object` say nothing of
/// the methods it has.
pub(crate) fn of_any_class(class: &str) -> bool {
    matches!(
        class,
        "typing.Any" | "typing_extensions.Any" | "builtins.object"
    )
}

/// Whether `None` is a value of `class`: one of any class ([`of_any_class`]), or `Hashable`,
/// which `None` implements.
pub(crate) fn none_is_instance(class: &str) -> bool {
    of_any_class(class)
        || matches!(
            class,
            "collections.abc.Hashable" | "typing.Hashable" | "typing_extensions.Hashable"
        )
}

/// Whether a value of `class` may be any module: `types.ModuleType` says nothing of the names
/// the module binds.
pub(crate) fn is_any_module(class: &str) -> bool {
    class == "types.ModuleType"
}

/// Whether a value of `class` may be any function: `Callable` says nothing of the function.
pub(crate) fn is_any_callable(class: &str) -> bool {
    matches!(class, "typing.Callable" | "collections.abc.Callable")
}

/// Whether `fqn` is a name heki looks up in `builtins` because nothing it sees binds it, and
/// that Python's `builtins` does not define.
pub(crate) fn is_unbound_name(fqn: &str) -> bool {
    fqn.strip_prefix("builtins.")
        .is_some_and(|n| !heki_ir::is_builtin_name(n.split('.').next().unwrap_or(n)))
}

impl Val {
    /// The value calls through the value resolve on: the one a [`Val::Open`] holds, any other
    /// as it is. Only resolution reads through: whether the targets found are every target is
    /// asked of the value itself, and an open one never has every target.
    pub(crate) fn closed(&self) -> &Val {
        match self {
            Val::Open(held) => held,
            _ => self,
        }
    }

    /// The classes the value may be an instance of: the one of `Inst`, those of `Union`, none for
    /// any other value.
    pub(crate) fn instance_classes(&self) -> &[String] {
        match self {
            Self::Inst(c, _) => std::slice::from_ref(c),
            Self::Union(cs) => cs,
            _ => &[],
        }
    }

    /// Whether the value is an instance of one of the classes of `other`, which is an instance
    /// too, and of none of the subclasses `other` rules out for that class (a union member by
    /// member): `other` covers it.
    pub(crate) fn within(&self, other: &Val) -> bool {
        let mut own = self.instance_members().peekable();
        own.peek().is_some()
            && own.all(|(class, ours, exact)| {
                // An exact instance is of no subclass.
                other.instance_members().any(|(c, theirs, _)| {
                    c == class
                        && (exact
                            || (theirs.ruled_out().iter()).all(|x| ours.ruled_out().contains(x)))
                })
            })
    }

    /// Each class the value may be an instance of, with the subclasses it rules out
    /// ([`Excluded`]), and whether it is of exactly that class.
    fn instance_members(&self) -> impl Iterator<Item = (&String, &Excluded, bool)> {
        let one = match self {
            Val::Inst(c, InstReach::Subclasses(excluded)) => Some((c, excluded, false)),
            Val::Inst(c, InstReach::Exact) => Some((c, Excluded::NONE, true)),
            _ => None,
        };
        let union = if let Val::Union(members) = self {
            Some(members.with_excluded())
        } else {
            None
        };
        (one.into_iter()).chain(union.into_iter().flatten().map(|(c, e)| (c, e, false)))
    }

    /// The project class the value is the class object of: a class named exactly, or one that
    /// may be a subclass (`cls`). Calling it constructs that class.
    pub(crate) fn class_object<'v>(&'v self, project: &ProjectDecls) -> Option<&'v str> {
        match self {
            Val::Ref(class) | Val::Class(class) if project.is_project_class(class) => Some(class),
            _ => None,
        }
    }

    /// The view call resolution takes (`None` for a union, resolved class by class).
    pub(crate) fn recv(&self) -> Option<Recv<'_>> {
        match self {
            Val::Ref(f) => Some(Recv::Ref(f)),
            Val::Inst(c, InstReach::Subclasses(excluded)) => Some(Recv::Inst(c, excluded)),
            Val::Inst(c, InstReach::Exact) => Some(Recv::Exact(c)),
            Val::Class(c) => Some(Recv::Class(c)),
            Val::Super(c) => Some(Recv::Super(c)),
            // A call through an open value resolves on the value it holds, read through by the
            // resolution that asks ([`Val::closed`]): no answer of whether those are every
            // target is given on the value itself.
            Val::Union(_) | Val::OneOf(_) | Val::Open(_) => None,
        }
    }
}

/// The targets of a call on a value of one of `classes` (`each` resolves it on one class): the
/// project functions of every class resolving it, or the one external function they all
/// resolve it to; a class not resolving it adds nothing when it has no such member (`absent`),
/// and leaves the call unresolved otherwise, as project and external targets together do.
fn union_targets(
    classes: &[String],
    each: impl Fn(&str) -> Callee,
    absent: impl Fn(&str) -> bool,
) -> Callee {
    let mut keys: Vec<FuncKey> = Vec::new();
    let mut binds = None;
    let mut external: Option<String> = None;
    for (i, class) in classes.iter().enumerate() {
        match each(class) {
            Callee::Project(found, b) => {
                // A method call on an instance binds the receiver (a static method's binding
                // is decided where the call binds its arguments).
                binds.get_or_insert(b);
                for k in found {
                    if !keys.contains(&k) {
                        keys.push(k);
                    }
                }
            }
            Callee::External(symbol) => {
                if external.as_ref().is_some_and(|e| *e != symbol) {
                    return Callee::Unresolved;
                }
                external = Some(symbol);
            }
            // Past the cap: the call runs too many functions whatever the other classes give,
            // and they only tell whether heki lists them all.
            too_many @ Callee::TooMany(_) => {
                let rest = classes[i + 1..].iter().filter_map(|c| match each(c) {
                    Callee::Unresolved if absent(c) => None,
                    callee => Some(callee),
                });
                let listed = external
                    .is_none()
                    .then(|| listed_rest(keys, std::iter::once(too_many).chain(rest)));
                return Callee::TooMany(listed.flatten());
            }
            Callee::Unresolved if absent(class) => {}
            Callee::Unresolved => return Callee::Unresolved,
        }
    }
    match (binds, external) {
        (Some(_), None) if keys.len() > CHA_CANDIDATE_LIMIT => Callee::TooMany(Some(keys.into())),
        (Some(b), None) => Callee::Project(keys, b),
        (None, Some(symbol)) => Callee::External(symbol),
        _ => Callee::Unresolved,
    }
}

/// The targets of a call on a value that is one of the named objects `fqns` (`each` resolves it
/// on one): the project functions of all, when they bind the receiver alike, or the one external
/// function they all resolve it to; anything else leaves the call unresolved.
fn named_targets(fqns: &[String], each: impl Fn(&str) -> Callee) -> Callee {
    join_all(None, fqns.iter().map(|f| each(f))).unwrap_or(Callee::Unresolved)
}

/// The distinct `callees` of the objects a call runs one of, when there are several and heki
/// resolves one of them ([`TypeCtx::alternative_callees`]). Unless they are every
/// implementation the call can run (`complete`), one more target heki does not resolve stands
/// for the others: it has no site, so no must-fact holds for the call.
fn alternatives(callees: impl Iterator<Item = Callee>, complete: bool) -> Option<Vec<Callee>> {
    let mut out: Vec<Callee> = Vec::new();
    let others = (!complete).then_some(Callee::Unresolved);
    for callee in callees.chain(others) {
        if !out.contains(&callee) {
            out.push(callee);
        }
    }
    let resolved = out.iter().any(|c| !matches!(c, Callee::Unresolved));
    (out.len() > 1 && resolved).then_some(out)
}

/// [`join_either`] of `out` and each of `callees` in turn, up to the first that ends the join.
/// A join ending past [`CHA_CANDIDATE_LIMIT`] functions still lists the rest
/// ([`listed_rest`]).
fn join_all(mut out: Option<Callee>, mut callees: impl Iterator<Item = Callee>) -> Option<Callee> {
    while let Some(callee) = callees.next() {
        match join_either(out, callee) {
            Ok(joined) => out = Some(joined),
            Err(Callee::TooMany(Some(keys))) => {
                return Some(Callee::TooMany(listed_rest(keys.to_vec(), callees)));
            }
            Err(targets) => return Some(targets),
        }
    }
    out
}

/// The project functions a call past [`CHA_CANDIDATE_LIMIT`] functions may run ([`Callee::TooMany`]):
/// `keys`, and those of each of `rest`, the values not joined yet; `None` once one of them is not
/// a project function heki lists (a library function, a value heki does not resolve). How the
/// functions bind the receiver does not matter here: the list names what the call may run.
fn listed_rest(
    mut keys: Vec<FuncKey>,
    rest: impl Iterator<Item = Callee>,
) -> Option<Arc<[FuncKey]>> {
    for callee in rest {
        let more: &[FuncKey] = match &callee {
            Callee::Project(more, _) => more,
            Callee::TooMany(Some(more)) => more,
            Callee::TooMany(None) | Callee::External(_) | Callee::Unresolved => return None,
        };
        for k in more {
            if !keys.contains(k) {
                keys.push(k.clone());
            }
        }
    }
    Some(keys.into())
}

/// The targets of a call that may run what `out` resolves (the objects before, if any) or what
/// `callee` does: the project functions of both, when they bind the receiver alike, or the one
/// external function both are. `Err` holds the targets that end the join: too many past
/// [`CHA_CANDIDATE_LIMIT`] functions, and unresolved for anything else.
fn join_either(out: Option<Callee>, callee: Callee) -> Result<Callee, Callee> {
    match (out, callee) {
        (None, callee) => Ok(callee),
        (Some(Callee::Project(mut keys, binds)), Callee::Project(more, b)) if binds == b => {
            for k in more {
                if !keys.contains(&k) {
                    keys.push(k);
                }
            }
            if keys.len() > CHA_CANDIDATE_LIMIT {
                return Err(Callee::TooMany(Some(keys.into())));
            }
            Ok(Callee::Project(keys, binds))
        }
        (Some(Callee::External(a)), Callee::External(b)) if a == b => Ok(Callee::External(a)),
        _ => Err(Callee::Unresolved),
    }
}

impl Ty {
    /// The value consumers see: the class of an instance (the classes of a union), the fqn of a
    /// named object (none for a partial object).
    pub(crate) fn val(&self) -> Option<Val> {
        let val = self.closed_val()?;
        Some(if self.is_open() {
            Val::Open(Box::new(val))
        } else {
            val
        })
    }

    /// [`Self::val`] of the value an open one holds.
    fn closed_val(&self) -> Option<Val> {
        match self.through_open() {
            Ty::Ref(f) => Some(Val::Ref(f.clone())),
            Ty::Class(c) => Some(Val::Class(c.clone())),
            Ty::Inst(o) => Some(Val::Inst(
                o.class.clone(),
                InstReach::Subclasses(o.excluded.clone()),
            )),
            Ty::Super(c) => Some(Val::Super(c.clone())),
            Ty::Union(os) => Some(Val::Union(UnionMembers {
                classes: os.iter().map(|o| o.class.clone()).collect(),
                excluded: (os.iter().any(|o| !o.excluded.is_empty()))
                    .then(|| os.iter().map(|o| o.excluded.clone()).collect()),
            })),
            Ty::OneOf(fqns) => Some(Val::OneOf(fqns.clone())),
            // Neither getter class can be subclassed.
            Ty::Getter(getter) => Some(Val::Inst(getter.class().to_owned(), InstReach::Exact)),
            // An open value holds no other open value ([`Ty::opened`]).
            Ty::SelfType | Ty::Partial(..) | Ty::Coroutine(_) | Ty::Open(_) => None,
        }
    }
}

/// Where a member no project class of an MRO defines comes from
/// ([`ProjectDecls::inherited_external`]).
enum Inherited {
    /// The symbol of the base outside the project that defines it.
    External(String),
    /// A base outside the project that heki knows nothing of may define it.
    Unknown,
    /// No class of the MRO has it.
    Absent,
}

/// The lookup of a name along an MRO ([`ProjectDecls::first_binding`]).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Lookup {
    /// The `def` only type checkers see (`if TYPE_CHECKING:`) of a class before every candidate:
    /// the method a type checker takes the call's type from ([`ProjectDecls::first_definition`]).
    declared: Option<FuncKey>,
    /// The methods of the classes before `own` whose bodies bind the name on some paths only, in
    /// MRO order: the lookup goes on past each on the others.
    partly: Box<[FuncKey]>,
    /// The first binding every path through its class body leaves ([`Own::Unbound`]: none).
    own: Own,
    /// The method `own` holds, or where it names none the first `def` of the name from its class
    /// on: a candidate an object heki does not name may come from (a `def` the body wraps again,
    /// one a binding on some paths leaves bound).
    first: Option<FuncKey>,
}

impl Lookup {
    /// The methods the lookup may find, in MRO order: where it finds none, the `def` only type
    /// checkers see stands for what something heki does not see gives at run time.
    fn candidates(&self) -> impl Iterator<Item = &FuncKey> {
        let found = self.partly.iter().chain(&self.first);
        let stand_in = (self.partly.is_empty() && self.first.is_none()).then_some(&self.declared);
        found.chain(stand_in.into_iter().flatten())
    }

    /// Whether no class along the MRO binds the name, also for type checkers.
    fn unbound(&self) -> bool {
        self.partly.is_empty() && self.own == Own::Unbound && self.declared.is_none()
    }
}

/// What `super()` in a project class finds along the MRO of a class an instance may be
/// ([`ProjectDecls::super_lookups`]).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct SuperLookup {
    /// The lookup past the class ([`ProjectDecls::first_binding`]); `None` where the MRO does
    /// not have the class ([`after_owner`]).
    lookup: Option<Lookup>,
    /// The bases outside the project the lookup passes before the class binding the name on
    /// every path, or along the rest of the MRO where none does: one of them may define it
    /// first ([`ProjectDecls::inherited_external`]).
    passed: Box<[String]>,
    /// Whether code binds the name again along the MRO ([`ProjectDecls::lookup_rebound`]).
    rebound: bool,
}

/// What the body of a project class binds a name to ([`ProjectDecls::own_binding`]).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Own {
    /// Nothing: a lookup along an MRO goes on to the next class.
    Unbound,
    /// A method of the class.
    Method(FuncKey),
    /// A method of the class its body binds on some paths only ([`ClassDecl::defined_on`]).
    Partly(FuncKey),
    /// A method of the class only type checkers see (`if TYPE_CHECKING:`): the body binds
    /// nothing at run time.
    Declared(FuncKey),
    /// Methods of another class the binding holds (`flush = Platform.flush`, of a class defining
    /// it on some paths only): the first ones on some paths, the last on the others.
    Methods(Box<[FuncKey]>, FuncKey),
    /// Named objects the class alias lookup resolves ([`ProjectDecls::class_aliases`]).
    Named,
    /// An attribute of another class, by the class's fqn ([`ProjectDecls::body_binding`]).
    Member(String, String),
    /// An object heki does not name.
    Other,
}

impl Own {
    fn method(self) -> Option<FuncKey> {
        match self {
            Self::Method(k) => Some(k),
            _ => None,
        }
    }
}

impl Inherited {
    /// The call targets of the member: unresolved unless a known base defines it
    /// ([`ProjectDecls::outside`]: none under a project module heki could not read).
    fn callee(self, project: &ProjectDecls) -> Callee {
        match self {
            Self::External(symbol) => project.outside(symbol),
            Self::Unknown | Self::Absent => Callee::Unresolved,
        }
    }
}

/// The targets of constructing `class` from its `__init__` targets: they bind the new
/// instance; a class without a project `__init__` is called by its own name.
fn constructor(project: &ProjectDecls, class: &str, init: Callee) -> Callee {
    match init {
        Callee::Project(keys, _) => Callee::Project(keys, true),
        _ => project.outside(class.to_owned()),
    }
}

/// The shape of the sequence or mapping pattern testing `obj` for which the builder emits the
/// subscript of `obj` at `span` (`case [a, b]:`, `case {"k": v}:`): the subscript lies inside
/// the pattern, whose test is lowered at the pattern's own location. A subscript written in the
/// source is never inside a pattern.
fn pattern_taking(shape: &FnShape<'_>, obj: VarId, span: Span) -> Option<PatternShape> {
    let inside = |test: &Inst| test.span.start <= span.start && span.end <= test.span.end;
    (shape.f.shape_patterns.iter())
        .find(|p| p.subject == obj && shape.inst(p.test).is_some_and(inside))
        .map(|p| p.shape)
}

/// How the subscript of `obj` by `index` at `span` reads its item ([`subscript_read`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SubscriptRead {
    /// By `obj.__getitem__(index)`: a subscript written in the source, and an item a sequence
    /// pattern with `*_` tests (`case [first, *_]:`).
    Indexed,
    /// As the next item iterating `obj` yields: a target of an unpacking (`a, b = obj`,
    /// `first, *rest = obj`) and an item a sequence pattern without `*_` takes
    /// (`case [a, b]:`), which CPython unpacks.
    Iterated,
    /// By `obj.get(key, default)`: a value a mapping pattern takes (`case {"k": v}:`).
    MappingGet,
}

/// How the subscript of `obj` by `index` the instruction at `span` makes reads its item: the
/// builder lowers unpackings and the items of patterns to subscripts.
pub(crate) fn subscript_read(
    shape: &FnShape<'_>,
    obj: VarId,
    index: VarId,
    span: Span,
) -> SubscriptRead {
    match pattern_taking(shape, obj, span) {
        Some(PatternShape::Sequence) => SubscriptRead::Iterated,
        Some(PatternShape::Mapping) => SubscriptRead::MappingGet,
        Some(PatternShape::IndexedSequence) => SubscriptRead::Indexed,
        None if crate::consumption::is_unpacking(shape, index, span) => SubscriptRead::Iterated,
        None => SubscriptRead::Indexed,
    }
}

/// The library bases whose `get` reads the object's own subscript (`Mapping.get` runs
/// `self[key]`; `MutableMapping` takes it from `Mapping`).
const MAPPING_GET_BASES: &[&str] = &[
    "collections.abc.Mapping",
    "collections.abc.MutableMapping",
    "typing.Mapping",
    "typing.MutableMapping",
];

/// The methods of a builtin container that read the items it stores without calling a method of
/// the instance (`list.__iter__`, `dict.get`), whatever its class binds `__getitem__` to.
const STORED_READS: &[&str] = &["__iter__", "get"];

/// The library bases whose `__iter__` reads the object's own subscript (`Sequence.__iter__`
/// yields `self[0]`, `self[1]`, ... until `IndexError`; `MutableSequence` takes it from
/// `Sequence`).
const SEQUENCE_ITER_BASES: &[&str] = &[
    "collections.abc.Sequence",
    "collections.abc.MutableSequence",
    "typing.Sequence",
    "typing.MutableSequence",
];

/// How a call reaches a library container's method on an instance of a project class past the
/// class's own bindings ([`ProjectDecls::reached_view`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReachedMethod<'s> {
    /// `super().method(...)` in a method of the class: the lookup starts past it.
    PastClass,
    /// `dict.get(self, key)`: the method of this library class itself.
    OfLibrary(&'s str),
}

/// How a mapping pattern reads a value of its subject ([`TypeCtx::pattern_get`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PatternGet {
    /// As the subscript `obj[key]` does, running what it runs and giving what it gives.
    Subscript,
    /// As `dict.get` does, whatever a project `__getitem__` gives: a value the instance of this
    /// library container holds ([`ProjectDecls::stored_view`]).
    Stored(Obj),
    /// As the call `obj.get(key)` does: a project `get` reads what it chooses.
    Method,
    /// By code heki does not follow: another library's `get` over a project `__getitem__`.
    Open,
}

/// Resolution of a call target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Callee {
    /// Project functions; `true` when the receiver binds to the callee's first parameter.
    Project(Vec<FuncKey>, bool),
    External(String),
    /// More project functions than [`CHA_CANDIDATE_LIMIT`]: every one of them when heki lists
    /// them all, `None` when a value is not one heki lists (a library function, a value it does
    /// not resolve, a class past [`DISPATCH_CLASS_LIMIT`]).
    TooMany(Option<Arc<[FuncKey]>>),
    Unresolved,
}

impl Callee {
    /// The project functions the call runs and whether the receiver binds to their first
    /// parameter, when heki resolves it to project functions only.
    pub(crate) fn into_project(self) -> Option<(Vec<FuncKey>, bool)> {
        match self {
            Callee::Project(keys, binds_recv) => Some((keys, binds_recv)),
            _ => None,
        }
    }
}

/// Per-module receiver type inference and call resolution (Advisory lane).
pub struct TypeCtx<'a> {
    pub project: &'a ProjectDecls,
    pub module: &'a ModuleDecls,
    pub kb: &'a EffectiveEcosystemKb,
    /// The library declarations the module's calls are typed with: the environment's rows only
    /// when the module takes the environment ([`LibraryTypes::of_module`]).
    pub(crate) library: LibraryTypes<'a>,
    /// Layer 1, which lists the library calls that only read an argument
    /// (`EffectSummary::only_read_params`); `None` reads none as only reading.
    pub layer1: Option<&'a EffectiveSoundnessKb>,
    module_name: String,
    /// Whether the module's own file is a test module (`ModuleInput::test_module`): `module`
    /// may be the declarations of another file of the same module name.
    test_module: bool,
    ir: &'a ModuleIr,
    pub(crate) semantic: &'a SemanticModel,
    /// `Import` instruction span -> bound fqn (relative imports resolved).
    import_by_span: FxHashMap<Span, String>,
    /// Inference state shared by the functions of the module (child scopes and their parents).
    pub(crate) scopes: crate::infer::Scopes,
    /// The module's functions whose variables nested functions capture, by qualname, as indices
    /// into the module's functions ([`Self::captures`]); built on first use.
    captured: std::sync::OnceLock<FxHashMap<String, Vec<usize>>>,
    /// The module's sort key definitions and what distinguishes their results, on first use.
    pub(crate) sort_keys: crate::order_flow::SortKeys,
    /// The module's bindings for the path facts, built on first use.
    bindings: std::cell::OnceCell<heki_ir::ModuleBindings>,
    /// [`ProjectDecls::function_taken`] by class and name, asked once per module (the module's
    /// summaries are one recording, which the first answer's reads join).
    taken: RefCell<FxHashMap<(String, String), Option<FuncKey>>>,
    /// What reading the module's globals and its classes' attributes gives while
    /// [`stores::record`] decides their types.
    store_reads: Option<&'a dyn stores::StoreReads>,
    /// Parameter types a registration context assumes (`heki inspect` only): the type of an
    /// unannotated parameter of one function, by qualname and position.
    seeded: Option<&'a SeededParams>,
    /// Per fixture name, the join of the types of every project fixture of that name (`None`:
    /// heki cannot tell; `Some(None)`: there is none), built on first use
    /// ([`Self::fixture_param`]).
    fixture_joins: RefCell<FxHashMap<String, Option<Option<Ty>>>>,
    /// Per module and fixture name, the fixture renamed to that name by `name=` that the module
    /// binds to another name, built on first use (`fixtures::TypeCtx::renamed_binding`).
    fixture_renames: RefCell<FxHashMap<(String, String), fixtures::Step>>,
    /// Per module, the names it binds by the canonical fqn of their object (`None`: past the
    /// budget), built on first use (`fixtures::TypeCtx::bindings_by_target`).
    fixture_bindings: RefCell<FxHashMap<String, Option<fixtures::BindingIndex>>>,
    /// Per fixture name, the plugin modules giving a fixture of that name, with its type (`None`:
    /// heki cannot tell), built on first use (`fixtures::TypeCtx::plugin_fixtures`).
    fixture_plugins: RefCell<FxHashMap<String, Option<fixtures::PluginFixtures>>>,
    /// The plugins pytest loads before it collects the module's tests, built on first use
    /// (`fixtures::TypeCtx::loaded_plugins`).
    loaded_plugins: OnceCell<FxHashSet<String>>,
    /// The types of the parameters of the module's lambdas that a lambda scope selects, by
    /// lambda and position ([`crate::lambdas::lambda_param_types`]), and whether heki guessed
    /// the classes rather than read them from an annotation.
    pub(crate) lambda_params: FxHashMap<(heki_ir::FunctionId, usize), (Ty, bool)>,
    /// The types this context keeps for, or shares with, the contexts of the same pass that
    /// infer alike ([`Self::keeping_types`]).
    kept: Option<(&'a crate::infer::KeptTypes, crate::infer::Keeping)>,
}

/// The parameter types one registration context assumes, by function qualname and position.
pub type SeededParams = FxHashMap<(String, usize), Ty>;

/// Declarations used when a module is missing from `ProjectDecls`.
/// Where the value of a module global a function reads is decided ([`TypeCtx::global_read`]).
pub(crate) enum GlobalRead<'i> {
    /// A module-level name read in the reading module.
    Own(&'i str),
    /// A name of another module, by its fqn.
    Other(String),
}

static EMPTY_DECLS: ModuleDecls = ModuleDecls {
    module_name: String::new(),
    is_package: false,
    imports: BTreeMap::new(),
    type_checking_imports: BTreeMap::new(),
    type_checking_only: BTreeSet::new(),
    classes: BTreeMap::new(),
    functions: BTreeMap::new(),
    private_members: false,
    global_types: BTreeMap::new(),
    tables: BTreeMap::new(),
    declared_items: BTreeMap::new(),
    aliases: BTreeMap::new(),
    alias_paths: BTreeMap::new(),
    type_names: BTreeMap::new(),
    nullable_type_names: BTreeSet::new(),
    metadata_type_names: BTreeSet::new(),
    unknown_globals: BTreeSet::new(),
    rebound_imports: None,
    small_globals: BTreeMap::new(),
    grown_globals: BTreeSet::new(),
    rebound_globals: BTreeSet::new(),
    test_module: false,
    getattr_loads: BTreeSet::new(),
    getattr_rebinds: false,
    rebound_definitions: BTreeSet::new(),
    made_in: None,
    stores_elsewhere: None,
    field_values: None,
    store_fallbacks: None,
    calls_setstate: false,
    construction: None,
    exports: None,
    star_imports: None,
    late_stars: None,
    pytest: None,
    getattr_exports: None,
    hook_factories: None,
    lazy_listing: None,
    hook_cache_tables: BTreeMap::new(),
    key_tables: BTreeMap::new(),
    path_changes: None,
    str_constants: BTreeMap::new(),
    literal_constants: BTreeMap::new(),
    file_constants: BTreeSet::new(),
    object_sentinels: BTreeSet::new(),
    copy_registrations: BTreeSet::new(),
    abc_registrations: BTreeMap::new(),
    global_capacities: BTreeMap::new(),
    unread: false,
    sparse: None,
};

impl<'a> TypeCtx<'a> {
    /// The code the module's calls are in, for R1 ([`Asker`]).
    pub fn asker(&self) -> Asker {
        Asker::of(self.test_module)
    }

    /// Whether nested functions of the module's function `qualname` capture its variable
    /// `name` (a closure cell of it).
    pub(crate) fn captures(&self, qualname: &str, name: &str) -> bool {
        let functions = &self.ir.functions;
        let captured = self.captured.get_or_init(|| {
            let mut by_qualname: FxHashMap<String, Vec<usize>> = FxHashMap::default();
            for (i, f) in functions.iter().enumerate() {
                if !f.captured_vars.is_empty() {
                    by_qualname
                        .entry(func_qualname(f).to_owned())
                        .or_default()
                        .push(i);
                }
            }
            by_qualname
        });
        captured.get(qualname).is_some_and(|ids| {
            ids.iter()
                .any(|&i| functions[i].captured_vars.iter().any(|c| c == name))
        })
    }

    pub fn new(
        input: &'a ModuleInput<'a>,
        project: &'a ProjectDecls,
        kb: &'a EffectiveEcosystemKb,
    ) -> Self {
        let mut import_by_span = FxHashMap::default();
        for imp in &input.semantic.imports {
            if imp.in_type_checking {
                continue;
            }
            if let Some(t) = import_target(imp, input) {
                import_by_span.insert(imp.span, t);
            }
        }
        Self {
            project,
            module: project.module(&input.module_name).unwrap_or(&EMPTY_DECLS),
            kb,
            library: LibraryTypes::of_module(kb, input.source),
            layer1: None,
            module_name: input.module_name.clone(),
            test_module: input.test_module,
            ir: input.ir,
            semantic: input.semantic,
            import_by_span,
            scopes: crate::infer::Scopes::default(),
            captured: std::sync::OnceLock::new(),
            sort_keys: crate::order_flow::SortKeys::default(),
            bindings: std::cell::OnceCell::new(),
            taken: RefCell::default(),
            store_reads: None,
            seeded: None,
            fixture_joins: RefCell::default(),
            fixture_renames: RefCell::default(),
            fixture_bindings: RefCell::default(),
            fixture_plugins: RefCell::default(),
            loaded_plugins: OnceCell::default(),
            lambda_params: FxHashMap::default(),
            kept: None,
        }
    }

    /// This context keeping the types it infers in `kept`, and with [`Keeping::Shares`] reading
    /// the types kept there before. Every context given one `kept` reads the same project and
    /// module with the same catalog and infers alike ([`crate::infer::KeptTypes`]).
    ///
    /// [`Keeping::Shares`]: crate::infer::Keeping::Shares
    pub(crate) fn keeping_types(
        self,
        kept: &'a crate::infer::KeptTypes,
        keeping: crate::infer::Keeping,
    ) -> Self {
        Self {
            kept: Some((kept, keeping)),
            ..self
        }
    }

    /// This context sharing the types kept in `kept` with the other contexts given it
    /// ([`Self::keeping_types`] with [`Keeping::Shares`]). Every context given one `kept` reads
    /// the same module input, project declarations and catalog.
    ///
    /// [`Keeping::Shares`]: crate::infer::Keeping::Shares
    pub fn sharing_types(self, kept: &'a crate::infer::KeptTypes) -> Self {
        self.keeping_types(kept, crate::infer::Keeping::Shares)
    }

    /// The types kept for this context, when nothing set on it since changes what it infers.
    pub(crate) fn kept_types(
        &self,
    ) -> Option<(&'a crate::infer::KeptTypes, crate::infer::Keeping)> {
        let alike = self.layer1.is_none()
            && self.seeded.is_none()
            && self.lambda_params.is_empty()
            && !self.library.records()
            && self.store_reads.is_none_or(|reads| !reads.answers());
        self.kept.filter(|_| alike)
    }

    /// The context reading `layer1` for the library calls that only read an argument.
    /// The context with the parameter types of `seeded`.
    pub(crate) fn with_seeded(self, seeded: Option<&'a SeededParams>) -> Self {
        Self { seeded, ..self }
    }

    /// The type a registration context gives parameter `i` of `f`, or a lambda scope a
    /// parameter of a lambda, and whether its classes are heki's guess rather than an
    /// annotation's: a registration context's and a `lambda-parameters` pattern's are.
    pub(crate) fn seeded_param(&self, f: &IrFunction, i: usize) -> Option<(Ty, bool)> {
        if let Some(t) = self.lambda_params.get(&(f.id, i)) {
            return Some(t.clone());
        }
        Some((self.seeded?.get(&(f.qualname.clone(), i))?.clone(), true))
    }

    pub fn with_layer1(self, layer1: Option<&'a EffectiveSoundnessKb>) -> Self {
        Self { layer1, ..self }
    }

    /// This context with `used` set whenever an answer rests on the Python environment's
    /// declarations ([`LibraryTypes::recording`]).
    pub(crate) fn recording_environment(self, used: &'a std::cell::Cell<bool>) -> Self {
        Self {
            library: self.library.recording(used),
            ..self
        }
    }

    /// Starts the analysis of another function of the module: in a module that takes the
    /// environment, the answers kept for other functions are forgotten, so that each lookup an
    /// answer of this function rests on is made again, under this function's recording.
    pub(crate) fn start_function(&self) {
        if self.library.reads_environment() {
            self.scopes.forget();
            self.fixture_joins.borrow_mut().clear();
            self.fixture_renames.borrow_mut().clear();
        }
    }

    /// The module's bindings ([`heki_ir::ModuleBindings`]).
    pub(crate) fn bindings(&self) -> &heki_ir::ModuleBindings {
        self.bindings
            .get_or_init(|| heki_ir::ModuleBindings::of(self.ir))
    }

    pub fn module_name(&self) -> &str {
        &self.module_name
    }

    pub fn ir(&self) -> &'a ModuleIr {
        self.ir
    }

    /// Fqn of the class owning method `f` (`module.Outer.Inner`).
    pub fn owner_fqn(&self, f: &IrFunction) -> Option<String> {
        f.owner_class_qualname
            .as_ref()
            .map(|q| format!("{}.{q}", self.module_name()))
    }

    /// The fully qualified name of the object a module-level name read inside this module is:
    /// what an import or a star import binds (`from pkg.locks import LOCK`), or this module's
    /// own global.
    pub fn global_fqn(&self, name: &str) -> String {
        match self.module.imports.get(name) {
            Some(t) => self.project.canonical(t),
            None => self
                .project
                .canonical(&format!("{}.{name}", self.module_name())),
        }
    }

    /// This context with the reads of the module's globals and attributes going to `reads`.
    pub(crate) fn reading_stores(mut self, reads: &'a dyn stores::StoreReads) -> Self {
        self.store_reads = Some(reads);
        self
    }

    /// Forget the types inferred so far, which depend on what the reads of the stores gave.
    pub(crate) fn forget_inferred(&self) {
        self.scopes.forget();
    }

    /// What reading the module global `name` gives while [`stores::record`] decides it, past
    /// the names whose value the module's declarations fix (imports, classes, functions, module
    /// aliases): `None` for what the declarations give.
    pub(crate) fn store_read_global(&self, name: &str) -> Option<stores::Read> {
        let reads = self.store_reads?;
        let m = self.module;
        let fixed = m.imports.contains_key(name)
            || m.classes.contains_key(name)
            || m.functions.contains_key(name)
            || (m.aliases.contains_key(name)
                && !self
                    .project
                    .alias_rebound(self.module_name(), name, self.asker()));
        if fixed {
            return None;
        }
        match reads.global(name)? {
            stores::Read::Pending => Some(stores::Read::Pending),
            stores::Read::Of(t) => self.project.declared_ty(&t).map(stores::Read::Of),
        }
    }

    /// What reading `attr` on an instance of `class` (past `class` itself with `skip_self`)
    /// gives while [`stores::record`] decides the module's attributes: `None` for what the
    /// declarations give.
    pub(crate) fn store_read_member(
        &self,
        class: &str,
        attr: &str,
        skip_self: bool,
    ) -> Option<stores::Read> {
        self.store_reads?.member(class, attr, skip_self)
    }

    /// Value of a module-level name read inside this module.
    pub(crate) fn global(&self, name: &str) -> Ty {
        // A name the module body binds to different objects on different paths holds one of
        // them, also when an import is among them.
        let own = || format!("{}.{name}", self.module_name());
        if self.module.alias_paths.contains_key(name) {
            return self.named(&own());
        }
        if let Some(t) = self.module.imports.get(name) {
            return self.named(t);
        }
        if self.module.classes.contains_key(name) || self.module.functions.contains_key(name) {
            // A definition the module body binds again holds what binds it last.
            if self.module.aliases.contains_key(name) {
                return self.named(&own());
            }
            return Ty::Ref(own());
        }
        if let Some(t) = (self.project.global_type(self.module, name, self.asker()))
            .and_then(|t| self.project.declared_ty(&t))
        {
            return t;
        }
        // Through the name, not its target: past an alias naming a definition the module binds
        // again, the target is that definition ([`ProjectDecls::object_named`]).
        if self.module.aliases.contains_key(name)
            && !self
                .project
                .alias_rebound(self.module_name(), name, self.asker())
        {
            return self.named(&format!("{}.{name}", self.module_name()));
        }
        // A global the module binds is its own, of no known value ([`Symbol::Unknown`]).
        if self.module.unknown_globals.contains(name) {
            return Ty::Ref(format!("{}.{name}", self.module_name()));
        }
        // A name a star import binds is the object other modules read through this one.
        if self.project.star_binding(self.module, name) != StarBinding::Unbound {
            return self.named(&format!("{}.{name}", self.module_name()));
        }
        Ty::Ref(format!("builtins.{name}"))
    }

    /// The value of the module-level constant `name` read inside this module, bound once to a
    /// literal: a string ([`Self::global_str`]), or a number or boolean
    /// ([`ModuleDecls::literal_constants`]) of its own or one it imports.
    pub fn global_literal(&self, name: &str) -> Option<LiteralValue> {
        if let Some(text) = self.global_str(name) {
            return Some(LiteralValue::Str(text.to_owned()));
        }
        let fqn = match self.module.imports.get(name) {
            Some(_) => self.module.fixed_import(name)?.clone(),
            None => format!("{}.{name}", self.module.module_name),
        };
        self.project.literal_constant(&fqn, self.asker())
    }

    /// The value of the module-level string constant `name` read inside this module: one of
    /// its own constants, or one it imports (`from pkg.keys import KEY`, also through a star
    /// import).
    pub fn global_str(&self, name: &str) -> Option<&'a str> {
        self.global_constant(name)?.text()
    }

    /// The texts of the items of the module-level tuple constant `name` read inside this
    /// module, of its own or one it imports, as [`Self::global_str`] reads a string.
    pub fn global_str_tuple(&self, name: &str) -> Option<Vec<&'a str>> {
        self.project
            .tuple_texts(self.global_constant(name)?, self.asker())
    }

    /// What the module-level constant `name` read inside this module is bound to
    /// ([`Self::global_str`]).
    fn global_constant(&self, name: &str) -> Option<&'a StrValue> {
        let Some(constant) = self.module.str_constants.get(name) else {
            return match self.project.star_binding(self.module, name) {
                StarBinding::Bound { target, .. } => {
                    self.project.constant_value(&target, self.asker())
                }
                _ => self
                    .module
                    .fixed_import(name)
                    .and_then(|fqn| self.project.constant_value(fqn, self.asker())),
            };
        };
        let fqn = || format!("{}.{name}", self.module.module_name);
        if (self.project).constant_rebound(&fqn(), constant.rebindable, self.asker()) {
            return None;
        }
        match &constant.value {
            StrValue::Alias(next) => self.project.constant_value(next, self.asker()),
            value => Some(value),
        }
    }

    /// A named fqn: a project global holding an instance becomes that instance, a module
    /// alias the object it names, and a name outside the project the object it is
    /// ([`Self::outside_object`]).
    pub(crate) fn named(&self, fqn: &str) -> Ty {
        match self.project.named_ty(fqn, self.asker()) {
            Ty::Ref(name) => Ty::Ref(self.outside_object(name)),
            ty => ty,
        }
    }

    /// The object the name `name` is: for an attribute of a library function holding a class,
    /// that class (`pytest.fail.Exception` is `_pytest.outcomes.Failed`, [`heki_kb::HeldClass`]).
    pub(crate) fn outside_object(&self, name: String) -> String {
        match self.kb.held_class(&name) {
            Some(class) if !self.project.in_project_module(&name) => class.to_owned(),
            _ => name,
        }
    }

    /// What calling the name `fqn` calls ([`ProjectDecls::symbol`]): a module global that a
    /// `[[tool.heki.ecosystem]]` entry declares (`get = functools.partial(...)` listed as
    /// blocking, with its `return-type`) is the declared symbol.
    /// The [`TypePredicate`] a call of the function `fqn` reads: the name holds that definition
    /// alone ([`ProjectDecls::name_holds`]), and calling it runs that one signature
    /// ([`decl_predicate`]).
    pub(crate) fn called_predicate(&self, fqn: &str) -> Option<&'a TypePredicate> {
        let Symbol::Function(_, decl) = self.called_symbol(fqn) else {
            return None;
        };
        // A method named as a function may be called with its receiver first (`f = C.is_x;
        // f(c, v)`): only a static method's first positional argument is the one it tests.
        let receiver_first = decl.is_method && !decl.is_staticmethod;
        (!receiver_first && self.project.name_holds(fqn, self.asker()) == NameHolds::Definition)
            .then(|| decl_predicate(decl))
            .flatten()
    }

    /// The [`TypePredicate`] a call of `method` on an instance of the class `class` reads: every
    /// definition the call may run declares the same one, and heki lists every such definition
    /// ([`ProjectDecls::instance_targets_complete`]), as a premise through a method call needs.
    pub(crate) fn method_predicate(&self, class: &str, method: &str) -> Option<&'a TypePredicate> {
        let project = self.project;
        let callee =
            project.method_targets(class, method, false, Excluded::NONE, self.kb, self.asker());
        let Callee::Project(keys, _) = &callee else {
            return None;
        };
        if !project.instance_targets_complete(
            (class, LookupOn::Instance),
            method,
            Excluded::NONE,
            &callee,
            self.kb,
            self.asker(),
        ) {
            return None;
        }
        let mut each = keys
            .iter()
            .map(|k| project.function_decl(k).and_then(decl_predicate));
        let first = each.next()??;
        each.all(|p| p == Some(first)).then_some(first)
    }

    fn called_symbol(&self, fqn: &str) -> Symbol<'a> {
        match self.project.symbol(fqn) {
            Symbol::Unknown if self.kb.declared(fqn).is_some() => Symbol::External,
            symbol => symbol,
        }
    }

    /// The least type covering `a` and `b` ([`Ty::join`]). A read of a class's name joined with
    /// a class object of that class (`factory or Base`) is the class object only while the name
    /// holds the class ([`ProjectDecls::holds_definition`]): the class object covers neither an
    /// object another binding puts in the name nor one heki cannot name. An open value joins as
    /// the type it holds, and the result is open ([`Ty::opened`]). A module the name names joined
    /// with a value that may be any module is that value ([`Self::module_join`]).
    pub(crate) fn join(&self, a: &Ty, b: &Ty) -> Option<Ty> {
        if let Some(any) = self.module_join(a, b) {
            return Some(any);
        }
        match (a, b) {
            (Ty::Open(_), _) | (_, Ty::Open(_)) => self
                .join(a.through_open(), b.through_open())
                .map(|t| t.opened()),
            (Ty::Ref(name), Ty::Class(class)) | (Ty::Class(class), Ty::Ref(name))
                if name == class && self.project.holds_definition(name, self.asker()) =>
            {
                Some(Ty::Class(class.clone()))
            }
            _ => a.join(b),
        }
    }

    /// A module the name names joined with a value that may be any module: that value, since
    /// every module is a `types.ModuleType` (`sys.modules.setdefault(name,
    /// sys.modules[__name__])`). `None` for any other pair.
    fn module_join(&self, a: &Ty, b: &Ty) -> Option<Ty> {
        let ((Ty::Ref(name), any @ Ty::Inst(o)) | (any @ Ty::Inst(o), Ty::Ref(name))) = (a, b)
        else {
            return None;
        };
        (is_any_module(&o.class) && self.project.names_module(name)).then(|| any.clone())
    }

    /// Instance produced by calling the object `fqn` as the call reaches it (`through`), if
    /// known; `arg` tells what the call passes (for the catalog's argument cases). Through a
    /// project name that may hold another object than its definition, the call gives what
    /// calling either object gives, when heki names both ([`ProjectDecls::name_holds`]): never
    /// an instance of the definition's class alone.
    pub(crate) fn call_result(
        &self,
        fqn: &str,
        through: CalledThrough,
        mut arg: impl FnMut(Option<u8>, Option<&str>) -> Option<ArgFact>,
    ) -> Option<Ty> {
        let symbol = self.called_symbol(fqn);
        // A partial object calls its callable, past the arguments it holds, which shift the
        // call's: what the callable gives, its arguments not followed.
        if let Symbol::Global(_) = symbol
            && let Some((callable, ..)) = self.global_partial(fqn)
        {
            let unknown: fn(Option<u8>, Option<&str>) -> Option<ArgFact> = |_, _| None;
            let mut results = Ty::named(&callable).iter().map(|c| {
                (self.project.name_holds(c, self.asker()) == NameHolds::Definition)
                    .then(|| self.symbol_result(c, self.called_symbol(c), unknown))
                    .flatten()
            });
            let first = results.next()??;
            return results.try_fold(first, |acc, t| acc.join(&t?));
        }
        if through == CalledThrough::Name
            && matches!(symbol, Symbol::Class(_) | Symbol::Function(..))
        {
            match self.project.name_holds(fqn, self.asker()) {
                NameHolds::Definition => {}
                NameHolds::Also(other) => {
                    let other = self.symbol_result(&other, self.called_symbol(&other), &mut arg)?;
                    return self.symbol_result(fqn, symbol, arg)?.join(&other);
                }
                NameHolds::Unknown => return None,
            }
        }
        self.symbol_result(fqn, symbol, arg)
    }

    /// Instance produced by calling the object `fqn` names, `symbol` ([`Self::call_result`]).
    fn symbol_result(
        &self,
        fqn: &str,
        symbol: Symbol<'a>,
        arg: impl FnMut(Option<u8>, Option<&str>) -> Option<ArgFact>,
    ) -> Option<Ty> {
        match symbol {
            Symbol::Class(_) => return Some(Ty::inst(fqn)),
            Symbol::Function(_, decl) => {
                let mut arg = arg;
                let first = u8::from(decl.is_classmethod);
                return self
                    .declared_result(fqn, &mut arg)
                    .or_else(|| {
                        let asker = self.asker();
                        decl.declared_return_for(self.project, self.kb, asker, first, arg)
                    })
                    .map(|t| decl.call_type(t));
            }
            Symbol::Module | Symbol::Global(_) | Symbol::Unknown | Symbol::Unread => return None,
            Symbol::External => {}
        }
        let builtin = fqn.strip_prefix("builtins.");
        if builtin.is_some_and(is_builtin_type) {
            return Some(Ty::inst(fqn));
        }
        let last = fqn.rsplit('.').next().unwrap_or(fqn);
        if builtin.is_none() && last.chars().next().is_some_and(char::is_uppercase) {
            // A class whose instances behave differently for an argument is typed as the
            // catalog's class of that case (`anyio.Lock(fast_acquire=True)`).
            let case = self.catalog(fqn).and_then(|e| e.case_for(arg));
            return Some(Ty::inst(
                case.and_then(|c| c.return_type.as_deref()).unwrap_or(fqn),
            ));
        }
        // Layer 2 factory or constructor registered with a lowercase name (`sqlite3.connect`,
        // `boto3.client`, `open`), else what the standard library's stubs declare.
        let declared = || crate::stub_types::function_result(&self.library, fqn);
        let Some(entry) = self.catalog(fqn) else {
            return declared();
        };
        if let Some(rt) = entry.result_class(arg) {
            return Some(Ty::inst(rt));
        }
        if entry.effects.contains(&ExecEffectKind::UnpooledClientAlloc)
            && !entry.effects.contains(&ExecEffectKind::BlockingNet)
        {
            return Some(Ty::inst(fqn));
        }
        declared()
    }

    /// Resolve calling a value (`f(...)`).
    pub fn resolve_call(&self, callee: Option<&Val>) -> Callee {
        let callee = callee.map(Val::closed);
        if let Some(Val::OneOf(fqns)) = callee {
            return named_targets(fqns, |f| self.call_targets(Some(Recv::Ref(f))));
        }
        match self.dispatch_classes(callee) {
            Some(classes) => union_targets(
                &classes,
                |c| self.call_targets(Some(Recv::Inst(c, Excluded::NONE))),
                |c| self.project.lacks_member(c, "__call__", self.kb),
            ),
            None => self.call_targets(callee.and_then(Val::recv)),
        }
    }

    /// The callees a call of `value` runs one of, when it is one of several named objects no one
    /// callee covers ([`named_targets`]): library functions or classes (`{"a": len, "b":
    /// sorted}[key]`, `frozenset if a else set`), a project function and a library one (`try:
    /// from requests import post`, `except ImportError: def post(...)`). Each object's own, as
    /// a call of it alone resolves (`Callee::Unresolved` for one heki does not resolve). `None`
    /// when it is not such a value or heki resolves none of them.
    pub(crate) fn alternative_callees(&self, value: &Val) -> Option<Vec<Callee>> {
        let Val::OneOf(fqns) = value else {
            return None;
        };
        let callees: Vec<Callee> = (fqns.iter())
            .map(|f| self.call_targets(Some(Recv::Ref(f))))
            .collect();
        let complete = (fqns.iter().zip(&callees)).all(|(f, c)| self.name_targets_complete(f, c));
        alternatives(callees.into_iter(), complete)
    }

    /// [`Self::alternative_callees`] of a call of the member `method` of `recv`, one of several
    /// named objects (`_http.get(url)`, where `_http` is `curl_cffi.requests` or, in the
    /// `ImportError` fallback, `requests`) or an instance of one of several classes (what
    /// `_http.Session()` makes) no one callee covers ([`union_targets`]). An object or a class
    /// with no such member adds no target, as in [`Self::resolve_method`]. The targets are every
    /// implementation the call can run as [`Self::method_targets_complete`] judges each object
    /// or class: a protocol's implementations, a project subclass's override of a library
    /// class's method, a class heki finds no such method on, or a library class with catalog
    /// states leave them open.
    pub(crate) fn alternative_method_callees(
        &self,
        recv: &Val,
        method: &str,
    ) -> Option<Vec<Callee>> {
        let has = |owner: &&String| !self.project.lacks_member(owner, method, self.kb);
        let (callees, complete): (Vec<Callee>, bool) = match recv {
            Val::OneOf(fqns) => {
                let owners: Vec<&String> = fqns.iter().filter(has).collect();
                let callees: Vec<Callee> = (owners.iter())
                    .map(|f| self.method_call_targets(Some(Recv::Ref(f)), method))
                    .collect();
                let complete = (owners.iter().zip(&callees))
                    .all(|(f, callee)| self.targets_complete_on(Recv::Ref(f), method, callee));
                (callees, complete)
            }
            _ => {
                let classes = self.dispatch_classes(Some(recv))?;
                let callees: Vec<Callee> = (classes.iter().filter(has))
                    .map(|c| self.method_call_targets(Some(Recv::Inst(c, Excluded::NONE)), method))
                    .collect();
                // An instance of a library class whose catalog tells states apart (a client's
                // transport, a connection's database), or of a project class deriving from one,
                // runs what its state runs, also through an override calling the library's
                // method: a call on one class reads the state from the value its callers pass
                // (`MustExec::given`), a member of a union does not.
                let stateless = |c: &String| {
                    (self.project.mro(c).iter()).all(|b| self.kb.states_of(b).next().is_none())
                };
                let complete = matches!(recv, Val::Union(members)
                    if self.union_targets_complete(members, method) && members.iter().all(stateless));
                (callees, complete)
            }
        };
        alternatives(callees.into_iter(), complete)
    }

    /// The classes a call or a property read on `value` dispatches on, class by class: the
    /// structural implementations of a protocol but those the instance rules out
    /// ([`InstReach::Subclasses`]), and the members of a union, each protocol among them read
    /// the same way with what the member rules out. `None` for a value of one class (or none)
    /// resolved as such. A protocol heki lists no implementations of (past the limit of
    /// [`ProjectDecls::protocol_implementers`]) is dispatched on as its own class, alone or in a
    /// union.
    fn dispatch_classes<'v>(&'v self, value: Option<&'v Val>) -> Option<Cow<'v, [String]>> {
        match value? {
            Val::Union(members) if !members.iter().any(|c| self.project.is_protocol(c)) => {
                Some(Cow::Borrowed(members))
            }
            Val::Union(members) => {
                let mut classes: Vec<String> = Vec::new();
                for (class, excluded) in members.with_excluded() {
                    let found = self.project.protocol_implementers(class, self.asker());
                    for c in found.unwrap_or(std::slice::from_ref(class)) {
                        if !(found.is_some() && self.project.rules_out(excluded, c))
                            && !classes.contains(c)
                        {
                            classes.push(c.clone());
                        }
                    }
                }
                Some(Cow::Owned(classes))
            }
            Val::Inst(class, reach) => {
                let implementers = self.project.protocol_implementers(class, self.asker())?;
                Some(match reach {
                    InstReach::Subclasses(excluded) if !excluded.is_empty() => {
                        let kept = implementers
                            .iter()
                            .filter(|c| !self.project.rules_out(excluded, c));
                        Cow::Owned(kept.cloned().collect())
                    }
                    _ => Cow::Borrowed(implementers),
                })
            }
            Val::Ref(_) | Val::Class(_) | Val::Super(_) | Val::OneOf(_) | Val::Open(_) => None,
        }
    }

    /// What calling a `functools.partial` object of one of the named objects `callables`, holding
    /// `held` and `keywords`, runs, `targets` giving what calling a callable runs: that, with the
    /// call's own positions and the keywords. Held positions shift the call's past ones heki does
    /// not know. A library callable runs only while every keyword held is a constant
    /// ([`HeldKeywords::all_constant`]), which the catalog reads as a call passing it: by another
    /// value the catalog may choose a case, and the library may call it. A project class is
    /// constructed either way.
    pub(crate) fn partial_targets(
        &self,
        callables: &[String],
        held: Held,
        keywords: &HeldKeywords,
        targets: impl Fn(&str) -> Callee,
    ) -> Callee {
        if held == Held::Positions {
            return Callee::Unresolved;
        }
        let constant = keywords.all_constant(|f| self.kb.decides_flag(f));
        named_targets(callables, |c| match targets(c) {
            Callee::External(_)
                if !constant && !matches!(self.called_symbol(c), Symbol::Class(_)) =>
            {
                Callee::Unresolved
            }
            target => target,
        })
    }

    /// The callable a call of the name `fqn` calls, what the object holds, and its keywords,
    /// when the name is a module global holding a `functools.partial` object of functions or
    /// classes ([`ModuleDecls::global_types`]). A partial object of another global, which pass 1
    /// types by its name (`partial(other.MARK)`), is not followed: the names may lead back to it.
    pub(crate) fn global_partial(&self, fqn: &str) -> Option<(Ty, Held, HeldKeywords)> {
        match self.called_symbol(fqn) {
            Symbol::Global(Ty::Partial(callable, held, keywords))
                if (Ty::named(&callable).iter())
                    .all(|c| !matches!(self.called_symbol(c), Symbol::Global(_))) =>
            {
                Some((*callable, held, keywords))
            }
            _ => None,
        }
    }

    /// The getter object the module global `fqn` holds ([`Ty::Getter`]).
    pub(crate) fn global_getter(&self, fqn: &str) -> Option<Getter> {
        match self.called_symbol(fqn) {
            Symbol::Global(Ty::Getter(getter)) => Some(getter),
            _ => None,
        }
    }

    /// The keywords a call of the value `called` passes besides those it writes: those of the
    /// `functools.partial` object a module global it names holds ([`Self::global_partial`]).
    /// Of one of several names, the keywords each passes ([`HeldKeywords::join`]).
    pub(crate) fn called_keywords(&self, called: Option<&Val>) -> HeldKeywords {
        let called = called.map(Val::closed);
        let of = |fqn: &str| {
            self.global_partial(fqn)
                .map(|(.., k)| k)
                .unwrap_or_default()
        };
        match called {
            Some(Val::Ref(fqn)) => of(fqn),
            Some(Val::OneOf(fqns)) => (fqns.iter().map(|f| of(f)))
                .reduce(|a, b| a.join(&b))
                .unwrap_or_default(),
            _ => HeldKeywords::default(),
        }
    }

    /// What calling the name `fqn`, which is `symbol`, runs: a function, the `__init__` a class's
    /// MRO finds, or a library symbol.
    fn definition_targets(&self, fqn: &str, symbol: Symbol<'_>) -> Callee {
        match symbol {
            Symbol::Function(key, _) => Callee::Project(vec![key], false),
            Symbol::Class(_) => constructor(
                self.project,
                fqn,
                self.project.class_targets(fqn, "__init__", self.kb),
            ),
            Symbol::Module | Symbol::Global(_) | Symbol::Unknown | Symbol::Unread => {
                Callee::Unresolved
            }
            Symbol::External => Callee::External(fqn.to_owned()),
        }
    }

    /// Calling a named class constructs exactly that class: its `__init__` is the one its MRO
    /// finds. A class object that may be a subclass (`cls(...)`) runs any of theirs.
    pub(crate) fn call_targets(&self, callee: Option<Recv<'_>>) -> Callee {
        match callee.filter(|c| !c.says_nothing()) {
            Some(Recv::Ref(fqn)) => match self.called_symbol(fqn) {
                // `helpers.MARK(f)` of a module global `MARK = partial(mark, deep=True)`, whose
                // callables are no globals ([`Self::global_partial`]).
                Symbol::Global(_)
                    if let Some((callable, held, keywords)) = self.global_partial(fqn) =>
                {
                    let named = |c: &str| self.definition_targets(c, self.called_symbol(c));
                    self.partial_targets(Ty::named(&callable), held, &keywords, named)
                }
                // `KEY(x)` of `KEY = attrgetter("name")` in another module.
                Symbol::Global(_) if let Some(getter) = self.global_getter(fqn) => {
                    Callee::External(getter_call(&getter))
                }
                symbol => self.definition_targets(fqn, symbol),
            },
            Some(Recv::Class(class)) => constructor(
                self.project,
                class,
                self.project.method_targets(
                    class,
                    "__init__",
                    false,
                    Excluded::NONE,
                    self.kb,
                    self.asker(),
                ),
            ),
            Some(Recv::Inst(class, excluded)) => (self.project).method_targets(
                class,
                "__call__",
                false,
                excluded,
                self.kb,
                self.asker(),
            ),
            Some(Recv::Exact(class)) => self.project.class_targets(class, "__call__", self.kb),
            Some(Recv::Super(_)) | None => Callee::Unresolved,
        }
    }

    /// Whether `callee`, what [`Self::resolve_method`] resolves `recv.method(...)` to, is every
    /// implementation the call can run (`CallSite::complete`): each member of a union resolves
    /// and is complete, a protocol receiver never is, a module member or a class object's own
    /// attribute names one implementation unless the project binds the name to another object
    /// (R1, [`ProjectDecls::call_rebound`], [`ProjectDecls::lookup_rebound`]), and so does
    /// `super()` on each class the instance may be ([`ProjectDecls::super_targets_complete`]).
    /// A call of a property's value is judged by the value ([`Self::targets_complete_on`]).
    pub fn method_targets_complete(
        &self,
        recv: Option<&Val>,
        method: &str,
        callee: &Callee,
    ) -> bool {
        match recv {
            // Classes no one callee covers run one of several targets
            // ([`Self::alternative_method_callees`]): no one of them is the call's.
            Some(Val::Union(classes)) => {
                !matches!(callee, Callee::Unresolved)
                    && self.union_targets_complete(classes, method)
            }
            // An open value may be another object than the one it holds ([`Val::Open`]).
            Some(Val::Open(_)) => false,
            _ => recv
                .and_then(Val::recv)
                .is_some_and(|recv| self.targets_complete_on(recv, method, callee)),
        }
    }

    /// Whether each of the union `classes` resolves a call of `method` to every implementation
    /// that call can run on an instance of it ([`Self::targets_complete_on`]).
    fn union_targets_complete(&self, classes: &UnionMembers, method: &str) -> bool {
        classes.iter().all(|c| {
            let recv = Recv::Inst(c, Excluded::NONE);
            let own = self.method_call_targets(Some(recv), method);
            matches!(own, Callee::Project(..) | Callee::External(_))
                && self.targets_complete_on(recv, method, &own)
        })
    }

    /// Whether `keys`, the property getters [`Self::resolve_attr_load`] resolves reading
    /// `recv.attr` to, are every getter the read can run (`CallSite::complete`): on an instance,
    /// each class the value may be (R2) takes the name from one of them
    /// ([`ProjectDecls::getters_complete`]), on each member of a union too; through `super()`,
    /// each class finds one of them after the class `super()` is in
    /// ([`ProjectDecls::super_getters_complete`]).
    pub fn getter_targets_complete(
        &self,
        recv: Option<&Val>,
        attr: &str,
        keys: &[FuncKey],
    ) -> bool {
        match recv {
            Some(Val::Union(classes)) => classes.iter().all(|c| {
                self.project
                    .getters_complete(c, attr, keys, false, self.asker())
            }),
            Some(Val::Super(owner)) => {
                (self.project).super_getters_complete(owner, attr, keys, self.asker())
            }
            // A read on a class or module object runs no getter (`resolve_attr_load` resolves
            // none).
            _ => {
                matches!(recv, Some(Val::Inst(class, reach)) if self.project.getters_complete(class, attr, keys, reach.is_exact(), self.asker()))
            }
        }
    }

    /// [`Self::method_targets_complete`] on a receiver of one class. A call of a property's value
    /// runs what calling the value runs, whatever class the getter is found in (the getter's run
    /// is a read of its own): it is complete when calling a value of the type the getter
    /// declares is ([`Self::call_targets_complete`]). A call of an attribute's value
    /// ([`Self::attribute_value`]) never is: the instance holds its own value of the name, which
    /// only the declaration ties to a class, and a class the receiver may be (R2) can define a
    /// method of the name.
    fn targets_complete_on(&self, recv: Recv<'_>, method: &str, callee: &Callee) -> bool {
        if let Some(value) = self.property_value(recv, method) {
            return self.call_targets_complete(value.as_ref(), callee);
        }
        if self.attribute_value(recv, method).is_some() {
            return false;
        }
        match recv {
            Recv::Inst(class, excluded) => (self.project).instance_targets_complete(
                (class, LookupOn::Instance),
                method,
                excluded,
                callee,
                self.kb,
                self.asker(),
            ),
            Recv::Exact(class) => {
                self.project
                    .exact_targets_complete(class, method, callee, self.kb, self.asker())
            }
            Recv::Class(class) => {
                self.project.is_project_class(class)
                    && self.project.instance_targets_complete(
                        (class, LookupOn::Class),
                        method,
                        Excluded::NONE,
                        callee,
                        self.kb,
                        self.asker(),
                    )
            }
            // The class alias lookup resolved a name bound to named objects.
            Recv::Ref(owner) if self.project.is_project_class(owner) => {
                !self.project.binds_unnamed(owner, method, false, false)
                    && !self.project.call_rebound(
                        &format!("{}.{method}", self.project.canonical(owner)),
                        self.asker(),
                    )
            }
            Recv::Ref(owner) => match self.followed_class(owner, method) {
                Some(declared) => (self.project).instance_targets_complete(
                    (&declared, LookupOn::Instance),
                    method,
                    Excluded::NONE,
                    callee,
                    self.kb,
                    self.asker(),
                ),
                None => {
                    let named = self
                        .project
                        .object_named(&format!("{owner}.{method}"), self.asker());
                    self.name_targets_complete(&self.outside_object(named), callee)
                }
            },
            // The library method `super()` finds looks names up on the instance, of any class
            // the value may be (R2), and the MRO of a subclass may put another class after the
            // owner.
            Recv::Super(owner) => {
                let owner = self.project.canonical(owner);
                let mro = self.project.mro(&owner);
                let after = mro.iter().position(|c| *c == owner).map_or(0, |i| i + 1);
                !self
                    .project
                    .lookup_rebound(&mro[after..], method, self.asker())
                    && !self.project.binds_unnamed(&owner, method, true, true)
                    && !matches!(callee, Callee::External(symbol) if self.runs_replaced(&owner, symbol))
                    && (self.project).super_targets_complete(
                        &owner,
                        method,
                        callee,
                        self.kb,
                        self.asker(),
                    )
            }
        }
    }

    /// Whether the library method `symbol`, run on an instance of `class` (of any class the
    /// value may be, R2), may run what a project class binds instead of what its row describes
    /// ([`ProjectDecls::replaces_delegate`]): the call `super()` makes in a method of the
    /// class, and the one through the library class object with the instance passed first
    /// (`httpx.Client.get(self, url)`), which runs the same method on the same instance.
    fn runs_replaced(&self, class: &str, symbol: &str) -> bool {
        let names = !replaceable_names(self.kb, symbol).is_empty();
        let effect_through = self.kb.effect_through(symbol).is_some();
        (names || effect_through)
            && (self.project.value_classes(class).iter()).any(|c| {
                let mro = self.project.mro(c);
                (self.project).replaces_delegate(&mro, symbol, self.kb, self.asker())
            })
    }

    /// Whether the call or the property read `kind` has as its targets every implementation it
    /// can run (`CallSite::complete`), `val` giving what its operands hold: what it resolves to
    /// ([`Self::resolve_method`], [`Self::resolve_call`], [`Self::resolve_attr_load`]) judged as
    /// [`Self::method_targets_complete`], [`Self::call_targets_complete`], and
    /// [`Self::getter_targets_complete`] judge it. Any other instruction runs no target.
    ///
    /// A call of a bound method a variable holds ([`Self::held_method`] in the function of
    /// `shape`, whose variables have the inferred values `types`) is judged as the call of the
    /// method on its receiver ([`Self::held_targets_complete`]).
    pub fn inst_targets_complete<'v>(
        &self,
        kind: &InstKind,
        (shape, types): (&FnShape<'_>, &FxHashMap<VarId, Val>),
        val: impl Fn(VarId) -> Option<&'v Val>,
    ) -> bool {
        match kind {
            // `m = obj.method; m(...)` runs what `obj.method(...)` runs: the variable is bound
            // once, so neither the receiver nor the method can change before the call.
            InstKind::Call {
                callee_var: Some(held),
                ..
            } if val(*held).is_none()
                && let Some(method) = self.held_method(*held, shape, types, &val) =>
            {
                let recv = val(method.recv);
                let callee = self.resolve_method(recv, &method.name);
                self.held_targets_complete(&method, recv, &callee)
            }
            // `self.KEY(row)` of a getter object an attribute holds also runs what the getter's
            // reads run.
            InstKind::MethodCall {
                recv,
                method,
                args,
                kwargs,
                star_from,
                ..
            } => {
                let recv = val(*recv);
                let callee = self.resolve_method(recv, method);
                let getter = match (args.as_slice(), kwargs.is_empty(), star_from) {
                    ([obj], true, None) => {
                        self.getter_call_complete(&callee, None, *obj, shape, types, &val)
                    }
                    _ => None,
                };
                // `httpx.Client.get(self, url)` runs the library method on the instance passed
                // first, as `super().get(url)` does.
                let replaced = match (recv, &callee, args.first().and_then(|a| val(*a))) {
                    (Some(Val::Ref(_)), Callee::External(symbol), Some(Val::Inst(class, _))) => {
                        self.runs_replaced(class, symbol)
                    }
                    _ => false,
                };
                self.method_targets_complete(recv, method, &callee)
                    && getter != Some(false)
                    && !replaced
            }
            // A comprehension in a frame of its own (before Python 3.12) runs the code written
            // there and no other.
            InstKind::Call {
                callee_var, callee, ..
            } if heki_ir::comprehension_id(*callee_var, callee).is_some() => true,
            // A property read, also `getattr(obj, "prop")`, which runs the getters `obj.prop` runs.
            InstKind::AttrLoad { .. } | InstKind::Call { .. }
                if let Some(read) = self.attr_read_of(kind, &|v| shape.inst(v), types, &val)
                    && let Some(getters) = self.resolve_attr_load(val(read.obj), &read.attr) =>
            {
                let recv = val(read.obj);
                matches!(getters, Callee::Project(keys, _) if self.getter_targets_complete(recv, &read.attr, &keys))
            }
            InstKind::Call {
                callee_var: Some(getter),
                args,
                kwargs,
                star_from: None,
                ..
            } if kwargs.is_empty()
                && let [obj] = args.as_slice()
                && let Some(complete) = self.getter_call_complete(
                    &self.resolve_call(val(*getter)),
                    Some(*getter),
                    *obj,
                    shape,
                    types,
                    &val,
                ) =>
            {
                complete
            }
            InstKind::Call { callee_var, .. } => {
                let value = callee_var.and_then(&val);
                let callee = self.resolve_call(value);
                self.call_targets_complete(value, &callee)
            }
            // A generator expression runs the code written there and no other.
            InstKind::MakeGenExpr {
                func_id: Some(_), ..
            } => true,
            // An item iterating `obj` yields runs `__getitem__` only where iterating reads
            // subscripts, and a mapping pattern's value only where `get` does
            // ([`Self::pattern_get`]).
            InstKind::SubscriptLoad {
                dst, obj, index, ..
            } => {
                let complete = || self.subscript_targets_complete(val(*obj));
                let read = (shape.inst(*dst)).map(|i| subscript_read(shape, *obj, *index, i.span));
                match read {
                    Some(SubscriptRead::Iterated) => {
                        self.iterates_by_subscript(val(*obj)) && complete()
                    }
                    Some(SubscriptRead::MappingGet) => {
                        self.pattern_get(val(*obj)) == PatternGet::Subscript && complete()
                    }
                    Some(SubscriptRead::Indexed) | None => complete(),
                }
            }
            // The next item of a `for` loop or a comprehension runs `__getitem__` where iterating
            // reads subscripts.
            InstKind::IterNext { iter, .. } => shape.inst(*iter).is_some_and(|i| {
                matches!(i.kind, InstKind::MakeIter { iterable, .. }
                    if self.iterates_by_subscript(val(iterable))
                        && self.subscript_targets_complete(val(iterable)))
            }),
            _ => false,
        }
    }

    /// A subscript of an object the code names (`numpy.r_[...]`) runs the library's
    /// `__getitem__`, unless the project binds the name to another object. A subscript of an
    /// instance whose class has a project `__getitem__` runs what the method's own call
    /// `obj.__getitem__(key)` runs ([`Self::method_targets_complete`]). Python looks the method up
    /// on the class alone, and so does the call unless the instance holds a value of the name,
    /// which leaves the call open: the call's targets are every one the subscript can run when
    /// they are every one the call can.
    fn subscript_targets_complete(&self, obj: Option<&Val>) -> bool {
        if let Some(Val::Ref(fqn)) = obj {
            return !self.project.call_rebound(fqn, self.asker());
        }
        let callee = self.resolve_method(obj, "__getitem__");
        matches!(callee, Callee::Project(..))
            && self.method_targets_complete(obj, "__getitem__", &callee)
    }

    /// How a mapping pattern over `obj` (`case {"k": v}:`) reads a value. Python reads it by
    /// `obj.get(key, default)`. That runs `obj[key]` when the class takes `get` from a base of
    /// [`MAPPING_GET_BASES`], the first base outside the project along its MRO. `dict.get` reads
    /// the stored value: what a subscript reads while `__getitem__` is no project function, and
    /// otherwise, for a class whose first base outside the project is `dict` or a
    /// standard-library class deriving from it that keeps its `get` (`defaultdict`), what its
    /// container base holds. Another library's `get` reads what a subscript reads while
    /// `__getitem__` is no project function. A project `get` in the class or a subclass reads
    /// what it chooses: the value is what the call gives.
    pub(crate) fn pattern_get(&self, obj: Option<&Val>) -> PatternGet {
        let Some(Val::Inst(class, _)) = obj.map(Val::closed) else {
            return PatternGet::Open;
        };
        let project = |method| {
            matches!(
                self.resolve_method(obj, method),
                Callee::Project(..) | Callee::TooMany(..)
            )
        };
        if project("get") {
            return PatternGet::Method;
        }
        let base = self.project.library_base(class);
        if base
            .as_deref()
            .is_some_and(|b| MAPPING_GET_BASES.contains(&b))
            || !project("__getitem__")
        {
            return PatternGet::Subscript;
        }
        if base
            .as_deref()
            .and_then(ContainerFamily::of)
            .is_some_and(|f| f.kind == ContainerKind::Dict)
            && let Some(view) = self.project.stored_view(class, "get", self.asker())
        {
            return PatternGet::Stored(view);
        }
        PatternGet::Open
    }

    /// Whether iterating `obj`, an instance of a project class, reads its items by subscripts:
    /// an instance of exactly its class does ([`Self::class_iterates_by_subscript`]), and no
    /// project class it may be binds `__iter__` ([`ProjectDecls::binds_any`]).
    pub(crate) fn iterates_by_subscript(&self, obj: Option<&Val>) -> bool {
        let Some(Val::Inst(class, _)) = obj.map(Val::closed) else {
            return false;
        };
        self.class_iterates_by_subscript(class)
            && !self.project.binds_any(class, &["__iter__"], self.asker())
            && !matches!(
                self.resolve_method(obj, "__iter__"),
                Callee::Project(..) | Callee::TooMany(..)
            )
    }

    /// Whether iterating `obj` may read its items by subscripts: a class it may be reads them so
    /// when its instance is of exactly that class, whatever a subclass binds.
    pub(crate) fn may_iterate_by_subscript(&self, obj: Option<&Val>) -> bool {
        match obj.map(Val::closed) {
            Some(Val::Union(members)) => {
                members.iter().any(|c| self.class_iterates_by_subscript(c))
            }
            Some(Val::Inst(class, _)) => self.class_iterates_by_subscript(class),
            _ => false,
        }
    }

    /// Whether iterating an instance of exactly the project class `class` reads its items by
    /// subscripts: it takes `__iter__` from a base of [`SEQUENCE_ITER_BASES`], the first base
    /// outside the project along its MRO, which `Sequence.__iter__` does by `self[i]`.
    fn class_iterates_by_subscript(&self, class: &str) -> bool {
        let project = self.project;
        project.is_project_class(class)
            && (project.library_base(class))
                .is_some_and(|b| SEQUENCE_ITER_BASES.contains(&b.as_str()))
            && !project.member_rebound(class, "__iter__", false, self.asker())
            && !matches!(
                project.class_targets(class, "__iter__", self.kb),
                Callee::Project(..) | Callee::TooMany(..)
            )
    }

    /// A call resolved to `callee`, that of a getter object (`operator.itemgetter` /
    /// `attrgetter`), with the one argument `obj` runs what the reads it makes run: an item read
    /// what a subscript of `obj` runs, a read of one name what that attribute read runs. `None`
    /// for a call of no getter, and for a getter of one name that runs no property getter, which
    /// runs the library's code alone. A dotted name or several names read objects no variable
    /// holds, so what they run stays open, as it does for a getter whose name is not read where
    /// the variable `made` holds it ([`Self::getter_name`]), and for one an attribute holds
    /// (`self.KEY(obj)`, no `made`).
    fn getter_call_complete<'v>(
        &self,
        callee: &Callee,
        made: Option<VarId>,
        obj: VarId,
        shape: &FnShape<'_>,
        types: &FxHashMap<VarId, Val>,
        val: &dyn Fn(VarId) -> Option<&'v Val>,
    ) -> Option<bool> {
        let Callee::External(symbol) = callee else {
            return None;
        };
        if Getter::class_called(symbol)? == Getter::ITEMS {
            return Some(self.subscript_targets_complete(val(obj)));
        }
        let Some(name) = made.and_then(|getter| self.getter_name(getter, shape, types, val)) else {
            return Some(false);
        };
        let getters = self.resolve_attr_load(val(obj), &name)?;
        Some(
            matches!(getters, Callee::Project(keys, _) if self.getter_targets_complete(val(obj), &name, &keys)),
        )
    }

    /// The one name an `attrgetter` object of one plain name reads, when a call in the function of
    /// `shape` makes it of constants (neither class takes a keyword, and what `*` unpacks is no
    /// constant heki reads). A getter held elsewhere (a module global, an attribute, a parameter)
    /// leaves what its call runs open.
    fn getter_name<'v>(
        &self,
        getter: VarId,
        shape: &FnShape<'_>,
        types: &FxHashMap<VarId, Val>,
        val: &dyn Fn(VarId) -> Option<&'v Val>,
    ) -> Option<String> {
        let def = |v: VarId| shape.inst(v);
        let made = match def(shape.copy_root(getter)).map(|i| &i.kind) {
            Some(InstKind::Call {
                callee_var: Some(class),
                args,
                kwargs,
                star_from: None,
                ..
            }) if kwargs.is_empty()
                && let Some(Val::Ref(class)) = val(*class)
                && Getter::is_class(class) =>
            {
                let names = args.iter().map(|a| {
                    (self.str_constant_with(*a, &def, types)).map(heki_kb::LiteralValue::Str)
                });
                Getter::made(class, names)?
            }
            _ => return None,
        };
        match &made {
            Getter::Attrs(paths)
                if let [path] = paths.as_slice()
                    && let [name] = path.as_slice() =>
            {
                Some(name.clone())
            }
            _ => None,
        }
    }

    /// The bound method the variable `var` of the function of `shape` holds, through copies
    /// (`types` the inferred values, `val` what each variable holds where it is read): its one
    /// binding is an attribute load that runs no property getter (`m = obj.method`) or
    /// `getattr(obj, "method"[, default])` with a constant name. The value of a getter an
    /// attribute load runs is typed (`m = obj.prop`, then `m()` calls what the property returns),
    /// the value `getattr` gives there is not: its call is the call of the name on the object,
    /// which runs what the property returns, as `obj.prop()` does. A variable bound on several
    /// paths has a phi as its binding and holds none. A namespace (`ns = vars(obj)`) is no
    /// callable: calling it raises `TypeError`.
    pub fn held_method<'v>(
        &self,
        var: VarId,
        shape: &FnShape<'_>,
        types: &FxHashMap<VarId, Val>,
        val: &dyn Fn(VarId) -> Option<&'v Val>,
    ) -> Option<HeldMethod> {
        let kind = &shape.inst(shape.copy_root(var))?.kind;
        let read = self.attr_read_of(kind, &|v| shape.inst(v), types, val)?;
        let getter =
            !read.by_getattr && self.resolve_attr_load(val(read.obj), &read.attr).is_some();
        (!getter).then_some(HeldMethod {
            recv: read.obj,
            name: read.attr,
            default: read.default,
        })
    }

    /// The attribute read the instruction `kind` makes (`def` giving each variable's defining
    /// instruction, `types` the inferred values, `val` what each variable holds there):
    /// `obj.attr`, or `getattr(obj, "attr"[, default])` with a constant name, which reads the
    /// attribute as `obj.attr` does and runs the same property getters (a default only stands in
    /// for a missing attribute). `val` tells the builtin from a name shadowing it.
    pub fn attr_read_of<'i, 'v>(
        &self,
        kind: &InstKind,
        def: &dyn Fn(VarId) -> Option<&'i Inst>,
        types: &FxHashMap<VarId, Val>,
        val: &dyn Fn(VarId) -> Option<&'v Val>,
    ) -> Option<ReadOfAttr> {
        match kind {
            InstKind::AttrLoad { dst, obj, attr } => Some(ReadOfAttr {
                dst: *dst,
                obj: *obj,
                attr: attr.clone(),
                by_getattr: false,
                default: false,
            }),
            InstKind::Call {
                dst,
                callee_var: Some(f),
                args,
                star_from: None,
                ..
            } if matches!(val(*f), Some(Val::Ref(s)) if s == "builtins.getattr")
                && (2..=3).contains(&args.len()) =>
            {
                Some(ReadOfAttr {
                    dst: *dst,
                    obj: args[0],
                    attr: self.str_constant_with(args[1], def, types)?,
                    by_getattr: true,
                    default: args.len() == 3,
                })
            }
            _ => None,
        }
    }

    /// Resolve calling the variable `callee_var` of the function of `shape` (`f(...)`, none for a
    /// name no value holds), `types` the inferred values and `val` what each variable holds
    /// there: a bound method it holds ([`Self::held_method`]) calls the method on its receiver,
    /// as [`Self::inst_targets_complete`] judges it, and any other value is resolved by what it
    /// holds ([`Self::resolve_call`]).
    pub fn resolve_held_call<'v>(
        &self,
        callee_var: Option<VarId>,
        (shape, types): (&FnShape<'_>, &FxHashMap<VarId, Val>),
        val: impl Fn(VarId) -> Option<&'v Val>,
    ) -> Callee {
        let value = callee_var.and_then(&val);
        let held = (callee_var.filter(|_| value.is_none()))
            .and_then(|v| self.held_method(v, shape, types, &val));
        match held {
            Some(method) => self.resolve_method(val(method.recv), &method.name),
            None => self.resolve_call(value),
        }
    }

    /// Whether `callee`, what calling the bound method `method` resolves to, is every
    /// implementation that call can run: as for the call of the method on its receiver `recv`
    /// ([`Self::method_targets_complete`]), unless `getattr` gives a default where the object
    /// lacks the method.
    pub fn held_targets_complete(
        &self,
        method: &HeldMethod,
        recv: Option<&Val>,
        callee: &Callee,
    ) -> bool {
        !method.default && self.method_targets_complete(recv, &method.name, callee)
    }

    /// Whether calling the name `fqn` runs only what [`Self::call_targets`] resolves it to: the
    /// project does not bind the name to another object ([`ProjectDecls::call_rebound`]), and
    /// when it holds a `functools.partial` object ([`Self::global_partial`]), its callable is
    /// one name the project does not bind again either. A class it constructs runs one of the
    /// `__init__`s of `callee` ([`ProjectDecls::init_targets_complete`]).
    fn name_targets_complete(&self, fqn: &str, callee: &Callee) -> bool {
        !self.project.call_rebound(fqn, self.asker())
            && self.project.init_targets_complete(fqn, callee)
            && self.global_partial(fqn).is_none_or(
                |(callable, ..)| matches!(callable, Ty::Ref(c) if !self.project.call_rebound(&c, self.asker())),
            )
    }

    /// Whether `callee`, what [`Self::resolve_call`] resolves calling `value` to, is every
    /// implementation the call can run: a function or class named exactly, unless the project
    /// binds the name to another object ([`ProjectDecls::call_rebound`]), or an instance's
    /// `__call__` as for a method.
    pub fn call_targets_complete(&self, value: Option<&Val>, callee: &Callee) -> bool {
        match value {
            Some(Val::Ref(fqn)) => self.name_targets_complete(fqn, callee),
            Some(Val::Inst(class, InstReach::Subclasses(excluded))) => {
                self.project.instance_targets_complete(
                    (class, LookupOn::Instance),
                    "__call__",
                    excluded,
                    callee,
                    self.kb,
                    self.asker(),
                )
            }
            Some(Val::Inst(class, InstReach::Exact)) => self.project.exact_targets_complete(
                class,
                "__call__",
                callee,
                self.kb,
                self.asker(),
            ),
            // An open value may be another object than the one it holds ([`Val::Open`]).
            Some(Val::Union(_) | Val::Class(_) | Val::Super(_) | Val::OneOf(_) | Val::Open(_))
            | None => false,
        }
    }

    /// Resolve `recv.method(...)` where `ty` is the type of `recv` with its arguments: an
    /// instance holding named objects in its field or attribute `method` ([`Self::field_held`])
    /// calls them, binding no receiver; anything else is resolved by its value
    /// ([`Self::resolve_method`]).
    pub(crate) fn resolve_method_of(
        &self,
        recv: Option<&Val>,
        ty: Option<&Ty>,
        method: &str,
    ) -> Callee {
        match ty.and_then(|t| self.field_held(t, method)) {
            Some(FieldHeld::Built(Elem::Of(t))) => self.resolve_call(t.val().as_ref()),
            Some(FieldHeld::Joined(t)) => self.resolve_call(t.val().as_ref()),
            Some(FieldHeld::Built(Elem::Empty | Elem::Unknown)) => Callee::Unresolved,
            Some(FieldHeld::TooMany) => Callee::TooMany(None),
            None => self.resolve_method(recv, method),
        }
    }

    /// What the instance of type `ty` holds in its attribute `attr` while it lives, for typing
    /// and for call targets: what the call constructing it bound to a field, where the type
    /// carries that call ([`crate::types::Args::Fields`], [`ProjectDecls::field_holds_given`]);
    /// otherwise, of a private class, what every construction and every other store binds
    /// there ([`ProjectDecls::constructed_value`]).
    pub(crate) fn field_held<'t>(&self, ty: &'t Ty, attr: &str) -> Option<FieldHeld<'t>> {
        let o = ty.obj()?;
        if let Some(held) = o.args.field(attr)
            && self.project.field_holds_given(&o.class, attr)
        {
            return Some(FieldHeld::Built(held));
        }
        Some(match self.project.constructed_value(&o.class, attr)? {
            fields::ConstructedValue::Of(t) => FieldHeld::Joined(t),
            fields::ConstructedValue::TooMany => FieldHeld::TooMany,
        })
    }

    /// The class of the instance the library module variable `fqn` holds for a call of its
    /// member `method` ([`ProjectDecls::followed_module_variable`]).
    fn followed_class(&self, fqn: &str, method: &str) -> Option<String> {
        let declared = self
            .project
            .followed_module_variable(fqn, Some(method), &self.library)?;
        Some(declared.class)
    }

    /// Resolve `recv.method(...)`.
    pub fn resolve_method(&self, recv: Option<&Val>, method: &str) -> Callee {
        let recv = recv.map(Val::closed);
        if let Some(Val::OneOf(fqns)) = recv {
            // A project class with no such member adds no target, as in a union of instances
            // (`union_targets`): the call fails on it and runs the others.
            let with_member: Vec<String> = (fqns.iter())
                .filter(|f| !self.project.lacks_member(f, method, self.kb))
                .cloned()
                .collect();
            let among: &[String] = if with_member.is_empty() {
                fqns
            } else {
                &with_member
            };
            return named_targets(among, |f| {
                self.method_call_targets(Some(Recv::Ref(f)), method)
            });
        }
        match self.dispatch_classes(recv) {
            Some(classes) => union_targets(
                &classes,
                |c| self.method_call_targets(Some(Recv::Inst(c, Excluded::NONE)), method),
                |c| self.project.lacks_member(c, method, self.kb),
            ),
            None => self.method_call_targets(recv.and_then(Val::recv), method),
        }
    }

    /// What an operation looking up the special methods `chain` on the class of `recv` runs
    /// (`len(x)` runs `type(x).__len__`, a truth test `__bool__` or else `__len__`): each class
    /// `recv` may be runs the first method of `chain` it has, and a later one only when it
    /// certainly lacks the earlier ones ([`ProjectDecls::lacks_member`]). Python looks the
    /// method up on the class, so a value stored on the instance never counts, and a class
    /// object runs its metaclass's method, which heki does not follow. What the classes run are
    /// the candidates of one call, whichever method of the chain each class runs, as for a
    /// method call on a value of one of several classes ([`union_targets`]): a class lacking
    /// every method of the chain adds nothing, and one running a library's method or a method
    /// heki does not resolve leaves the operation unresolved (no call). Only methods that bind
    /// the receiver and methods that do not (a `staticmethod` assigned in the class body) are
    /// separate calls, so that each binds its arguments as its callees take them.
    pub(crate) fn special_method_targets(&self, recv: &Val, chain: &[&str]) -> Vec<Callee> {
        let recv = recv.closed();
        let dispatched = self.dispatch_classes(Some(recv));
        let classes: Vec<(&str, &InstReach)> = match (&dispatched, recv) {
            (Some(classes), _) => (classes.iter())
                .map(|c| (c.as_str(), InstReach::ANY_SUBCLASS))
                .collect(),
            (None, Val::Inst(class, reach)) => vec![(class.as_str(), reach)],
            (None, _) => Vec::new(),
        };
        let mut out: Vec<Callee> = Vec::new();
        for (class, reach) in classes {
            let recv = match reach {
                InstReach::Exact => Recv::Exact(class),
                InstReach::Subclasses(excluded) => Recv::Inst(class, excluded),
            };
            for &method in chain {
                let callee = self
                    .alias_call_targets(recv, method)
                    .unwrap_or_else(|| match reach {
                        InstReach::Exact => self.project.class_targets(class, method, self.kb),
                        InstReach::Subclasses(excluded) => (self.project).method_targets(
                            class,
                            method,
                            false,
                            excluded,
                            self.kb,
                            self.asker(),
                        ),
                    });
                match callee {
                    Callee::Project(keys, binds) if !keys.is_empty() => {
                        let same_binding =
                            |c: &&mut Callee| matches!(c, Callee::Project(_, b) if *b == binds);
                        match out.iter_mut().find(same_binding) {
                            Some(Callee::Project(known, _)) => {
                                let new: Vec<FuncKey> =
                                    keys.into_iter().filter(|k| !known.contains(k)).collect();
                                known.extend(new);
                            }
                            _ => out.push(Callee::Project(keys, binds)),
                        }
                        break;
                    }
                    _ if self.project.lacks_member(class, method, self.kb) => {}
                    _ => return Vec::new(),
                }
            }
        }
        out
    }

    pub(crate) fn method_call_targets(&self, recv: Option<Recv<'_>>, method: &str) -> Callee {
        let recv = recv.filter(|r| !r.says_nothing());
        let declared = match recv {
            Some(Recv::Ref(fqn)) => self.followed_class(fqn, method),
            _ => None,
        };
        let recv = (declared.as_deref())
            .map(|class| Recv::Inst(class, Excluded::NONE))
            .or(recv);
        if let Some(callee) = recv.and_then(|r| self.alias_call_targets(r, method)) {
            return callee;
        }
        self.defined_method_targets(recv, method)
    }

    /// [`Self::method_call_targets`] by the methods the classes define, past the class bodies
    /// binding `method` to a name.
    fn defined_method_targets(&self, recv: Option<Recv<'_>>, method: &str) -> Callee {
        match recv {
            Some(Recv::Ref(fqn)) => {
                if self.project.is_project_class(fqn) {
                    return self.through_class(self.project.class_targets(fqn, method, self.kb));
                }
                // A module alias called through its module (`aliased.nap(1)`) is the object it
                // names, as the name imported from the module is.
                let name = format!("{fqn}.{method}");
                if let Some(Ty::OneOf(objects)) = self.project.named_on_paths(&name, self.asker()) {
                    return named_targets(&objects, |f| self.call_targets(Some(Recv::Ref(f))));
                }
                let target = self.outside_object(self.project.object_named(&name, self.asker()));
                self.call_targets(Some(Recv::Ref(&target)))
            }
            Some(Recv::Class(class)) => {
                let targets = (self.project).method_targets(
                    class,
                    method,
                    false,
                    Excluded::NONE,
                    self.kb,
                    self.asker(),
                );
                self.through_class(targets)
            }
            Some(recv @ (Recv::Inst(class, _) | Recv::Exact(class) | Recv::Super(class))) => {
                // `obj.prop(...)` runs the getter as a read of `obj.prop` does (where the summary
                // records it), then calls the value it gives; `obj.kind(...)` calls the value
                // the attribute holds.
                match (self.called_member(recv, method), recv) {
                    (Some(value), _) => self.resolve_call(value.as_ref()),
                    (None, Recv::Exact(_)) => self.project.class_targets(class, method, self.kb),
                    (None, Recv::Inst(_, excluded)) => self.project.method_targets(
                        class,
                        method,
                        false,
                        excluded,
                        self.kb,
                        self.asker(),
                    ),
                    // `super()`
                    (None, _) => self.project.method_targets(
                        class,
                        method,
                        true,
                        Excluded::NONE,
                        self.kb,
                        self.asker(),
                    ),
                }
            }
            None => Callee::Unresolved,
        }
    }

    /// The targets of `recv.method(...)` when the class body defining `method` binds it to a
    /// name ([`ProjectDecls::class_aliases`]), on every class the receiver may be: a class object
    /// is exactly its class, an instance or `cls` also a project subclass. Calling the named
    /// object calls it as it is, except a function read on an instance outside `staticmethod`,
    /// a bound method, which binds the instance first. A class finding a method of the name, or
    /// none, or binding the name to its own `def` on some paths, runs what the methods give
    /// ([`Self::defined_method_targets`]). `None` when no class binds the name to a name;
    /// unresolved when the targets bind differently; too many past [`DISPATCH_CLASS_LIMIT`]
    /// classes.
    fn alias_call_targets(&self, recv: Recv<'_>, method: &str) -> Option<Callee> {
        let (classes, on_instance) = self.alias_classes(recv, method)?;
        // As for the implementations of a method (`instance_targets_complete`). Past the limit,
        // the first class binding the name to a name decides, not what each one binds.
        if classes.len() > DISPATCH_CLASS_LIMIT {
            return (classes.iter())
                .any(|c| {
                    self.project
                        .class_aliases(c, method, self.asker())
                        .is_some()
                })
                .then_some(Callee::TooMany(None));
        }
        let found: Vec<Option<ClassAlias<'_>>> = classes
            .iter()
            .map(|c| self.project.class_aliases(c, method, self.asker()))
            .collect();
        if found.iter().all(Option::is_none) {
            return None;
        }
        let out: Option<Callee> = found
            .iter()
            .any(|alias| alias.as_ref().is_none_or(|a| a.defined.is_some()))
            .then(|| self.defined_method_targets(Some(recv), method));
        let partials: Vec<&PartialAttr> =
            found.iter().flatten().filter_map(|a| a.partial).collect();
        // A getter object is no descriptor: on an instance too, the call passes its arguments
        // to the object alone.
        let getters: Vec<Callee> = (found.iter().flatten())
            .filter_map(|a| a.getter)
            .map(|getter| Callee::External(getter_call(getter)))
            .collect();
        let names = found.into_iter().flatten().flat_map(|alias| alias.names);
        let named = names.map(|(named, is_static)| {
            let named = self.project.object_named(named, self.asker());
            match self.called_symbol(&named) {
                Symbol::Function(key, _) if on_instance && !is_static => {
                    Callee::Project(vec![key], true)
                }
                // A library function read on an instance may bind it (a Python function) or
                // not (a builtin).
                Symbol::External if on_instance && !is_static => Callee::Unresolved,
                _ => self.call_targets(Some(Recv::Ref(&named))),
            }
        });
        let partial = partials.into_iter().map(|partial| {
            match self.partial_attr_callable(partial, on_instance) {
                Some(callable) => self.partial_targets(
                    std::slice::from_ref(&callable),
                    partial.held(),
                    &partial.keywords,
                    |c| self.call_targets(Some(Recv::Ref(c))),
                ),
                None => Callee::Unresolved,
            }
        });
        join_all(out, named.chain(partial).chain(getters))
    }

    /// The classes whose bodies may bind `method` for a call on `recv`, and whether the call is
    /// on an instance: a class object is exactly its class, an instance or `cls` also a project
    /// subclass. `None` when no class body binds the name to a name, or `recv` is no class or
    /// instance of one.
    fn alias_classes(&self, recv: Recv<'_>, method: &str) -> Option<(Vec<String>, bool)> {
        let (class, on_instance, family, excluded) = match recv {
            Recv::Ref(class) if self.project.is_project_class(class) => {
                (class, false, false, Excluded::NONE)
            }
            Recv::Class(class) => (class, false, true, Excluded::NONE),
            Recv::Inst(class, excluded) => (class, true, true, excluded),
            Recv::Exact(class) => (class, true, false, Excluded::NONE),
            Recv::Ref(_) | Recv::Super(_) => return None,
        };
        // Every method call asks, and the receiver's class may have thousands of subclasses:
        // they are listed only for a name some class body binds.
        if !self.project.binds_alias(method) {
            return None;
        }
        let mut classes = vec![self.project.canonical(class)];
        if family {
            let subclasses = self.project.subclasses_of(class, self.asker());
            classes
                .extend((subclasses.into_iter()).filter(|c| !self.project.rules_out(excluded, c)));
        }
        Some((classes, on_instance))
    }

    /// The callable a call through the `functools.partial` object `partial` of a class
    /// attribute calls, read on the class object or on an instance (`on_instance`), by its fqn:
    /// the object calls it with the call's arguments and then the keywords it holds. `None` for
    /// a plain partial read on an instance, which Python 3.14 binds to the instance as its first
    /// argument and older versions do not.
    fn partial_attr_callable(&self, partial: &PartialAttr, on_instance: bool) -> Option<String> {
        (partial.is_static || !on_instance)
            .then(|| self.project.object_named(&partial.callable, self.asker()))
    }

    /// The keywords `recv.method(...)` passes besides those it writes: those of the
    /// `functools.partial` object a class attribute holds ([`PartialAttr::keywords`]) on each
    /// class `recv` may be, none where a class finds another object, joined
    /// ([`HeldKeywords::join`]); or those of a global of the module `recv`
    /// ([`Self::called_keywords`]).
    pub(crate) fn method_keywords(&self, recv: Option<&Val>, method: &str) -> HeldKeywords {
        let recv = recv.map(Val::closed);
        let of_classes = |recv: Recv<'_>| {
            // Past the limit the call has too many targets to bind (`alias_call_targets`).
            let Some((classes, _)) = self
                .alias_classes(recv, method)
                .filter(|(classes, _)| classes.len() <= DISPATCH_CLASS_LIMIT)
            else {
                return HeldKeywords::default();
            };
            let of_class = |c: &String| {
                let Some(p) = self
                    .project
                    .class_aliases(c, method, self.asker())
                    .and_then(|a| a.partial)
                else {
                    return HeldKeywords::default();
                };
                let callable = Val::Ref(self.project.object_named(&p.callable, self.asker()));
                p.keywords.over(&self.called_keywords(Some(&callable)))
            };
            (classes.iter().map(of_class))
                .reduce(|a, b| a.join(&b))
                .unwrap_or_default()
        };
        match self.dispatch_classes(recv) {
            Some(classes) => (classes.iter())
                .map(|c| of_classes(Recv::Inst(c, Excluded::NONE)))
                .reduce(|a, b| a.join(&b))
                .unwrap_or_default(),
            None => match recv {
                // A module global holding one (`helpers.MARK(f)`).
                Some(Val::Ref(owner)) if !self.project.is_project_class(owner) => {
                    let member = self
                        .project
                        .object_named(&format!("{owner}.{method}"), self.asker());
                    self.called_keywords(Some(&Val::Ref(member)))
                }
                _ => recv
                    .and_then(Val::recv)
                    .map_or_else(HeldKeywords::default, of_classes),
            },
        }
    }

    /// What reading `attr` on an instance of `class` gives when the class body defining it binds
    /// it to a name ([`ProjectDecls::class_alias`]), on every class the instance may be: the
    /// class and its project subclasses, as for a call ([`Self::alias_call_targets`]). The join
    /// of what each gives ([`Self::exact_instance_alias`]); unknown (`Some(None)`) when one gives
    /// a bound method, when a subclass finds another object (its own `def`, an attribute stored),
    /// and past [`DISPATCH_CLASS_LIMIT`] classes. `None` when `class` binds no such name.
    pub(crate) fn instance_alias(&self, class: &str, attr: &str) -> Option<Option<Ty>> {
        let mut value = self.exact_instance_alias(class, attr)?;
        let subclasses = self.project.subclasses_of(class, self.asker());
        if subclasses.len() >= DISPATCH_CLASS_LIMIT {
            return Some(None);
        }
        for sub in &subclasses {
            let read = self.exact_instance_alias(sub, attr).flatten();
            value = value.zip(read).and_then(|(a, b)| a.join(&b));
            if value.is_none() {
                break;
            }
        }
        Some(value)
    }

    /// What reading `attr` on the class object `class` gives when the class body defining it binds
    /// it to a getter object ([`ClassAlias::getter`]): the object itself, as on an instance. On a
    /// class object that may be a subclass (`cls`, `subclasses`), what every class it may be
    /// reads there ([`Self::instance_alias`]). `None` when `class` binds no getter.
    pub(crate) fn class_object_getter(
        &self,
        class: &str,
        attr: &str,
        subclasses: bool,
    ) -> Option<Option<Ty>> {
        let getter = (self.project.class_aliases(class, attr, self.asker()))?.getter?;
        match subclasses {
            true => self.instance_alias(class, attr),
            false => Some(Some(Ty::Getter(getter.clone()))),
        }
    }

    /// What reading `attr` on an instance of exactly `class` gives when the class body defining
    /// it binds it to a name ([`ProjectDecls::class_alias`]): the named object, unless it is a
    /// function outside `staticmethod`, which the read binds to the instance (`Some(None)`, a
    /// bound method); `None` for no such attribute. A getter object it binds the name to
    /// ([`ClassAlias::getter`]) is read as it is.
    fn exact_instance_alias(&self, class: &str, attr: &str) -> Option<Option<Ty>> {
        let alias = self.project.class_aliases(class, attr, self.asker());
        if let Some(getter) = alias.as_ref().and_then(|a| a.getter) {
            return Some(Some(Ty::Getter(getter.clone())));
        }
        if let Some(partial) = alias.and_then(|a| a.partial) {
            let callable = self.partial_attr_callable(partial, true);
            return Some(callable.map(|c| {
                Ty::Partial(
                    Box::new(self.named(&c)),
                    partial.held(),
                    partial.keywords.clone(),
                )
            }));
        }
        let (named, is_static) = self.project.class_alias(class, attr, self.asker())?;
        let named = self.project.object_named(named, self.asker());
        let binds = !is_static
            && matches!(
                self.called_symbol(&named),
                Symbol::Function(..) | Symbol::External | Symbol::Unknown | Symbol::Unread
            );
        Some((!binds).then(|| self.named(&named)))
    }

    /// Whether `recv.attr(...)` calls the value of a property ([`Self::property_value`]) on some
    /// class `recv` dispatches on.
    pub(crate) fn calls_property(&self, recv: Option<&Val>, attr: &str) -> bool {
        let recv = recv.map(Val::closed);
        match self.dispatch_classes(recv) {
            Some(classes) => classes.iter().any(|c| {
                self.property_value(Recv::Inst(c, Excluded::NONE), attr)
                    .is_some()
            }),
            None => recv
                .and_then(Val::recv)
                .is_some_and(|r| self.property_value(r, attr).is_some()),
        }
    }

    /// The value reading `attr` on the instance `recv` (or on `super()`) gives when it reads a
    /// property ([`ProjectDecls::declared_property`]): its declared type, `typing.Self` bound to the
    /// instance; `Some(None)` when it is not declared.
    pub(crate) fn property_value(&self, recv: Recv<'_>, attr: &str) -> Option<Option<Val>> {
        let (class, skip_self) = match recv {
            Recv::Inst(class, _) | Recv::Exact(class) => (class, false),
            Recv::Super(class) => (class, true),
            Recv::Ref(_) | Recv::Class(_) => return None,
        };
        let declared = self.project.declared_property(class, attr, skip_self)?;
        Some(
            declared
                .and_then(|t| self.project.declared_ty(t))
                .and_then(|t| t.bind_self(Some(&Ty::inst(class))))
                .and_then(|t| t.val()),
        )
    }

    /// The value reading `attr` on the instance `recv` (or on `super()`) of a project class gives
    /// when no class of its MRO defines a method or a property of the name: the attribute's
    /// declared type ([`ProjectDecls::member_type`]: its annotation along the MRO, or what the
    /// project stores there), `typing.Self` bound to the instance. Calling it calls that value,
    /// as a call of a parameter declared alike does: `self.kind(...)` of `self.kind:
    /// type[Model]` constructs a `Model` (R2: or a subclass).
    fn attribute_value(&self, recv: Recv<'_>, attr: &str) -> Option<Val> {
        let (class, skip_self) = match recv {
            Recv::Inst(class, _) | Recv::Exact(class) => (class, false),
            Recv::Super(class) => (class, true),
            Recv::Ref(_) | Recv::Class(_) => return None,
        };
        if !self.project.is_project_class(class)
            || self
                .project
                .mro_definition(class, attr, skip_self)
                .is_some()
        {
            return None;
        }
        self.project
            .member_type(class, attr, skip_self)
            .and_then(|t| self.project.declared_ty(&t))
            .and_then(|t| t.bind_self(Some(&Ty::inst(class))))
            .and_then(|t| t.val())
    }

    /// What `recv.attr(...)` calls when `attr` names no method: the value of a property
    /// ([`Self::property_value`]) or of an attribute ([`Self::attribute_value`]); `None` when
    /// neither gives one.
    pub(crate) fn called_member(&self, recv: Recv<'_>, attr: &str) -> Option<Option<Val>> {
        self.property_value(recv, attr)
            .or_else(|| self.attribute_value(recv, attr).map(Some))
    }

    /// The targets of calling `method` through a class object, from its definitions `callee`:
    /// a class method binds the class to `cls`; a plain function takes the instance as its
    /// first argument, and a static method takes none.
    fn through_class(&self, callee: Callee) -> Callee {
        match callee {
            Callee::Project(keys, _) => {
                let binds = keys.iter().all(|k| {
                    self.project
                        .function_decl(k)
                        .is_some_and(|d| d.is_classmethod)
                });
                Callee::Project(keys, binds)
            }
            other => other,
        }
    }

    /// `(dst, holder, part)` of a call or property read `kind` that gives back `part` of an
    /// object it is handed (`same(node)` returning `node`, `node.view` returning `self.items`):
    /// every project function it may run returns that part of the same parameter
    /// ([`FunctionDecl::hands_back`]), bound here to `holder`, and every class the value it
    /// dispatches on may be runs one of them ([`Self::runs_on_every_class`]). A call of a
    /// `functools.partial` object is a call of the callable it holds, its arguments first.
    /// `val` gives the operands' values, `method_callee` the targets of a method call, and
    /// `partial` the partial object a value holds.
    pub(crate) fn handed_back_by<'v>(
        &self,
        kind: &InstKind,
        val: &dyn Fn(VarId) -> Option<&'v Val>,
        method_callee: &dyn Fn(VarId, &str) -> Callee,
        partial: &dyn Fn(VarId) -> Option<crate::partial::Partial>,
    ) -> Option<(VarId, VarId, HandedPart<'a>)> {
        let project = self.project;
        let held;
        let (dst, callee, recv, (args, kwargs), star_from, dispatch) = match kind {
            InstKind::AttrLoad { dst, obj, attr } if project.may_return_param(attr) => {
                let getters = self.resolve_attr_load(val(*obj), attr)?;
                (
                    *dst,
                    getters,
                    Some(*obj),
                    (&[][..], &[][..]),
                    None,
                    (*obj, attr.as_str()),
                )
            }
            InstKind::MethodCall {
                dst,
                recv,
                method,
                args,
                kwargs,
                star_from,
                ..
            } if project.may_return_param(method) => {
                let callee = method_callee(*recv, method);
                let dispatch = (*recv, method.as_str());
                (
                    *dst,
                    callee,
                    Some(*recv),
                    (args.as_slice(), kwargs.as_slice()),
                    *star_from,
                    dispatch,
                )
            }
            InstKind::Call {
                dst,
                callee_var: Some(c),
                args,
                kwargs,
                star_from,
                ..
            } => {
                held = partial(*c).and_then(|p| p.called_with(args, kwargs, *star_from));
                let (c, args, kwargs, star_from) = match &held {
                    Some(call) => (call.callable, &call.args, &call.kwargs, call.star_from),
                    None => (*c, args, kwargs, *star_from),
                };
                // Calling a class makes a new object. A named function is the one declared.
                let hands_back = match val(c)?.closed() {
                    Val::Ref(fqn) => matches!(
                        project.symbol(fqn),
                        Symbol::Function(_, decl) if decl.hands_back().is_some()
                    ),
                    Val::Inst(_, _) | Val::Union(_) => project.may_return_param("__call__"),
                    Val::Class(_) | Val::Super(_) | Val::OneOf(_) | Val::Open(_) => false,
                };
                if !hands_back {
                    return None;
                }
                let callee = self.resolve_call(val(c));
                (
                    *dst,
                    callee,
                    None,
                    (args.as_slice(), kwargs.as_slice()),
                    star_from,
                    (c, "__call__"),
                )
            }
            _ => return None,
        };
        let Callee::Project(keys, binds_recv) = &callee else {
            return None;
        };
        // The argument each callee returns a part of: `None` for the receiver, else the
        // position among the call's arguments (a static method binds no receiver).
        let mut returned: Option<(Option<usize>, HandedPart<'a>)> = None;
        let mut decls = Vec::with_capacity(keys.len());
        for key in keys {
            let decl = project.function_decl(key)?;
            let (param, part) = decl.hands_back()?;
            let binds = *binds_recv && !decl.is_staticmethod;
            let this = (usize::from(param).checked_sub(usize::from(binds)), part);
            if *returned.get_or_insert(this) != this {
                return None;
            }
            decls.push((decl, param));
        }
        let (position, part) = returned?;
        let (value, name) = dispatch;
        if !self.runs_on_every_class(val(value), name, &callee) {
            return None;
        }
        // A keyword binds the parameter if it names it in every callee.
        let holder = match position {
            None => recv?,
            Some(i) => {
                crate::infer::Passed::new(args, kwargs, star_from).bound_argument(i, |name| {
                    (decls.iter())
                        .all(|(decl, param)| decl.keyword_param(name) == Some(usize::from(*param)))
                })?
            }
        };
        Some((dst, holder, part))
    }

    /// Whether a read or call of `name` on `recv` runs one of the project functions `callee`
    /// resolves it to whatever class `recv` is: every class a call on it dispatches on
    /// ([`Self::dispatch_classes`]: a member of a union, an implementation of a protocol the
    /// value does not rule out), else its own class, takes `name` from one of them
    /// ([`ProjectDecls::function_taken`]). A named object (a function called by name, which
    /// dispatches on `__call__`, or one read on a module or a class object) runs what it names
    /// unless the project may bind it again ([`Self::call_targets_complete`],
    /// [`Self::method_targets_complete`]). `cls` and `super()` dispatch on no instance: they run
    /// what they name.
    pub(crate) fn runs_on_every_class(
        &self,
        recv: Option<&Val>,
        name: &str,
        callee: &Callee,
    ) -> bool {
        let runs = |key: &FuncKey| matches!(callee, Callee::Project(keys, _) if keys.contains(key));
        let classes = match (self.dispatch_classes(recv), recv) {
            (Some(classes), _) => classes,
            (None, Some(Val::Inst(class, _))) => Cow::Borrowed(std::slice::from_ref(class)),
            (None, Some(Val::Ref(_))) if name == "__call__" => {
                return self.call_targets_complete(recv, callee);
            }
            (None, Some(Val::Ref(_))) => return self.method_targets_complete(recv, name, callee),
            (None, _) => return true,
        };
        classes.iter().all(|class| {
            let key = (class.clone(), name.to_owned());
            let known = self.taken.borrow().get(&key).cloned();
            let taken = known.unwrap_or_else(|| {
                let taken = self.project.function_taken(class, name, self.asker());
                self.taken.borrow_mut().insert(key, taken.clone());
                taken
            });
            taken.is_some_and(|k| runs(&k))
        })
    }

    /// Resolve reading `recv.attr` (`AttrLoad`): the property getters it runs, which bind the
    /// receiver (`super().attr` runs the next getter along the MRO); `None` when it runs no
    /// project getter (see [`ProjectDecls::property_targets`]). Reading an attribute of a class
    /// or module object (`Val::Ref`) runs none: it yields the property object itself.
    pub fn resolve_attr_load(&self, recv: Option<&Val>, attr: &str) -> Option<Callee> {
        let recv = recv.map(Val::closed);
        if let Some(classes) = self.dispatch_classes(recv) {
            // A class whose read of `attr` runs no getter adds none.
            let getters = |c: &str| {
                self.project
                    .property_targets(c, attr, false, false, self.asker())
                    .unwrap_or(Callee::Unresolved)
            };
            return match union_targets(&classes, getters, |_| true) {
                Callee::Unresolved => None,
                callee => Some(callee),
            };
        }
        match recv? {
            Val::Inst(class, reach) => {
                (self.project).property_targets(class, attr, false, reach.is_exact(), self.asker())
            }
            Val::Super(class) => {
                (self.project).property_targets(class, attr, true, false, self.asker())
            }
            Val::Union(_) | Val::Ref(_) | Val::Class(_) | Val::OneOf(_) | Val::Open(_) => None,
        }
    }

    /// The class a `[[tool.heki.ecosystem]]` entry naming the project function `fqn` gives its
    /// result (the declaration wins over its annotation).
    fn declared_result(
        &self,
        fqn: &str,
        arg: impl FnMut(Option<u8>, Option<&str>) -> Option<ArgFact>,
    ) -> Option<Ty> {
        self.kb.declared(fqn)?.result_class(arg).map(Ty::inst)
    }

    /// Value returned by a resolved call target (`arg` as for [`Self::call_result`]).
    pub(crate) fn callee_result(
        &self,
        callee: &Callee,
        arg: impl FnMut(Option<u8>, Option<&str>) -> Option<ArgFact>,
    ) -> Option<Ty> {
        match callee {
            Callee::Project(keys, binds_recv) if keys.len() == 1 => {
                let decl = self.project.function_decl(&keys[0])?;
                let mut arg = arg;
                let first = u8::from(*binds_recv && !decl.is_staticmethod);
                self.declared_result(&keys[0].fqn(), &mut arg)
                    .or_else(|| {
                        let asker = self.asker();
                        decl.declared_return_for(self.project, self.kb, asker, first, arg)
                    })
                    .map(|t| decl.call_type(t))
            }
            Callee::External(fqn) => self.call_result(fqn, CalledThrough::Name, arg),
            _ => None,
        }
    }

    /// Forward inference of `var -> Val` over `f` (the receiver typing of `crate::infer`).
    pub fn infer(&self, f: &IrFunction) -> FxHashMap<VarId, Val> {
        self.infer_types(f).vals()
    }

    /// [`Self::infer`], with the values the checks give variables in the blocks they guard.
    pub fn infer_narrowed(&self, f: &IrFunction) -> (FxHashMap<VarId, Val>, crate::NarrowedVals) {
        let inferred = self.infer_types(f);
        (inferred.vals(), inferred.narrowed_vals())
    }

    /// [`Self::infer`], with the values `isinstance` checks give variables in the blocks they
    /// guard, the classes each check names (by its second argument), and the types with their
    /// arguments.
    #[allow(clippy::type_complexity)]
    pub(crate) fn infer_flow(
        &self,
        f: &IrFunction,
    ) -> (
        FxHashMap<VarId, Val>,
        crate::infer::NarrowedVals,
        FxHashMap<VarId, Vec<String>>,
        std::rc::Rc<crate::infer::Inferred>,
    ) {
        let inferred = self.infer_types(f);
        (
            inferred.vals(),
            inferred.narrowed_vals(),
            inferred.isinstance_args(f, self.project),
            inferred,
        )
    }

    /// The module global the instruction `inst` reads, where its value is decided: a
    /// module-level name read in this module, or a name of another module by its fqn, which an
    /// import binds (a module body's copy of its `Import`, a function's own import) or which is
    /// an attribute of a module object (`settings.PAUSE`; `module_of` names the object's module,
    /// `None` for any other object).
    pub(crate) fn global_read<'i>(
        &self,
        inst: &'i Inst,
        module_of: &dyn Fn(VarId) -> Option<String>,
    ) -> Option<GlobalRead<'i>> {
        match &inst.kind {
            InstKind::LoadGlobal { name, .. } | InstKind::LoadName { name, .. } => {
                Some(GlobalRead::Own(name))
            }
            InstKind::Import { .. } => {
                Some(GlobalRead::Other(self.import_target(inst.span)?.to_owned()))
            }
            InstKind::AttrLoad { obj, attr, .. } => {
                let module = module_of(*obj).filter(|m| self.project.module(m).is_some())?;
                Some(GlobalRead::Other(format!("{module}.{attr}")))
            }
            _ => None,
        }
    }

    /// The string constant the global read `read` gives ([`Self::global_str`],
    /// [`ProjectDecls::str_constant`]).
    fn global_read_str(&self, read: GlobalRead<'_>) -> Option<&'a str> {
        match read {
            GlobalRead::Own(name) => self.global_str(name),
            GlobalRead::Other(fqn) => self.project.str_constant(&fqn, self.asker()),
        }
    }

    /// The texts of the tuple constant the global read `read` gives
    /// ([`Self::global_str_tuple`], [`ProjectDecls::str_tuple`]).
    pub(crate) fn global_read_str_tuple(&self, read: GlobalRead<'_>) -> Option<Vec<&'a str>> {
        match read {
            GlobalRead::Own(name) => self.global_str_tuple(name),
            GlobalRead::Other(fqn) => self.project.str_tuple(&fqn, self.asker()),
        }
    }

    /// The module constant `inst` reads ([`Self::global_read`]): a string, a number, or a
    /// boolean bound once, under the rules on rebinding and imports of [`Self::global_literal`]
    /// and [`ProjectDecls::literal_constant`].
    /// Whether the read `inst` of a module constant (as for [`Self::module_constant`]) names a
    /// file ([`ProjectDecls::file_constant`]).
    pub(crate) fn names_file_constant(
        &self,
        inst: &Inst,
        module_of: &dyn Fn(VarId) -> Option<String>,
    ) -> bool {
        let fqn = match self.global_read(inst, module_of) {
            Some(GlobalRead::Own(name)) => match self.module.imports.get(name) {
                Some(_) => self.module.fixed_import(name).cloned(),
                None => Some(format!("{}.{name}", self.module.module_name)),
            },
            Some(GlobalRead::Other(fqn)) => Some(fqn),
            None => None,
        };
        fqn.is_some_and(|fqn| self.project.file_constant(&fqn, self.asker()))
    }

    pub(crate) fn module_constant(
        &self,
        inst: &Inst,
        module_of: &dyn Fn(VarId) -> Option<String>,
    ) -> Option<LiteralValue> {
        match self.global_read(inst, module_of)? {
            GlobalRead::Own(name) => self.global_literal(name),
            GlobalRead::Other(fqn) => self
                .project
                .str_constant(&fqn, self.asker())
                .map(|text| LiteralValue::Str(text.to_owned()))
                .or_else(|| self.project.literal_constant(&fqn, self.asker())),
        }
    }

    /// The string constant `var` holds (through copies; `def` gives each variable's defining
    /// instruction, `types` the inferred values): a string literal, a module-level string
    /// constant of this module or of another project module (`KEY`, `keys.KEY`,
    /// `from pkg.keys import KEY`), or a class-level one (`self.KEY`, `cls.KEY`, `Model.KEY`).
    /// The one resolution of the attribute names and keys every rule follows
    /// (`self.__dict__.pop(TOTAL)`, `setattr(obj, KEY, v)`, `obj.__dict__[KEY]`).
    pub(crate) fn str_constant_with<'i>(
        &self,
        var: VarId,
        def: &dyn Fn(VarId) -> Option<&'i Inst>,
        types: &FxHashMap<VarId, Val>,
    ) -> Option<String> {
        let mut cur = var;
        for _ in 0..16 {
            let inst = def(cur)?;
            match &inst.kind {
                InstKind::Const {
                    literal: ConstLiteral::Str(s),
                    ..
                } => return Some(s.clone()),
                InstKind::Copy { src, .. } => cur = *src,
                InstKind::LoadGlobal { .. }
                | InstKind::LoadName { .. }
                | InstKind::Import { .. } => {
                    let read = self.global_read(inst, &|_| None)?;
                    return self.global_read_str(read).map(str::to_owned);
                }
                InstKind::AttrLoad { obj, attr, .. } => {
                    let project = self.project;
                    let (class, read) = match types.get(obj)? {
                        Val::Ref(class) if project.is_project_class(class) => {
                            (class, ConstantRead::Class)
                        }
                        Val::Ref(module) => {
                            let read = self.global_read(inst, &|_| Some(module.clone()))?;
                            return self.global_read_str(read).map(str::to_owned);
                        }
                        Val::Inst(class, _) if project.is_project_class(class) => {
                            (class, ConstantRead::Instance)
                        }
                        Val::Class(class) if project.is_project_class(class) => {
                            (class, ConstantRead::ClassOrSubclass)
                        }
                        _ => return None,
                    };
                    return project.class_str_constant(class, attr, read, self.asker());
                }
                _ => return None,
            }
        }
        None
    }

    /// [`Self::str_constant_with`] in the function of `shape`, whose variables have the inferred
    /// values `types`.
    pub fn str_constant_in(
        &self,
        shape: &FnShape<'_>,
        var: VarId,
        types: &FxHashMap<VarId, Val>,
    ) -> Option<String> {
        self.str_constant_with(var, &|v| shape.inst(v), types)
    }

    /// The integer `var` holds in the function of `shape` (through copies): a literal, or a
    /// module constant ([`Self::module_constant`]) bound to an integer once.
    pub fn int_constant_in(
        &self,
        shape: &FnShape<'_>,
        var: VarId,
        types: &FxHashMap<VarId, Val>,
    ) -> Option<i64> {
        match self.literal_in(shape, var, types)? {
            LiteralValue::Int(n) => Some(n),
            _ => None,
        }
    }

    /// The constant `var` holds in the function of `shape` (through copies): a literal, or a
    /// module constant ([`Self::module_constant`]) bound once.
    pub fn literal_in(
        &self,
        shape: &FnShape<'_>,
        var: VarId,
        types: &FxHashMap<VarId, Val>,
    ) -> Option<LiteralValue> {
        let module_of = |v: VarId| match types.get(&v)? {
            Val::Ref(fqn) => Some(fqn.clone()),
            _ => None,
        };
        let globals = |inst: &Inst| self.module_constant(inst, &module_of);
        // The shape's table of copy roots, not a walk down the chain for each read.
        literal(|v| shape.inst(v), &globals, shape.copy_root(var))
    }

    /// The value the item `key` of the table `read` reads gives ([`ProjectDecls::table`]):
    /// `Some(None)` for an entry of unknown value, `None` when `read` reads no table or the
    /// table has no such key (reading it raises `KeyError`).
    pub(crate) fn table_value(&self, read: GlobalRead<'_>, key: &str) -> Option<Option<Ty>> {
        let fqn = match read {
            GlobalRead::Own(name) => match self.module.imports.get(name) {
                Some(_) => self.module.fixed_import(name)?.clone(),
                None => format!("{}.{name}", self.module_name),
            },
            GlobalRead::Other(fqn) => fqn,
        };
        let entries = self.project.table(&fqn, self.asker())?;
        let (_, value) = entries.iter().find(|(k, _)| &**k == key)?;
        Some(value.as_ref().and_then(|t| self.project.declared_ty(t)))
    }

    /// [`ProjectDecls::catalog`] of this module's project.
    pub fn catalog(&self, symbol: &str) -> Option<&'a EcosystemEntry> {
        self.project.catalog(self.kb, symbol)
    }

    /// The fqn the import statement at `span` binds (what a module body's copy of its
    /// `Import` refers to).
    pub fn import_target(&self, span: Span) -> Option<&str> {
        self.import_by_span.get(&span).map(String::as_str)
    }

    /// Value bound by an `Import` instruction (needs the span-keyed semantic import).
    pub(crate) fn import_type(&self, span: Span) -> Option<Ty> {
        self.import_by_span.get(&span).map(|t| self.named(t))
    }

    /// The package `value`, defined by `def`, names when it reads the module's own `__name__`
    /// or `__package__`, where the module binds no such global. Run as the main module, its
    /// `__name__` is `"__main__"`, and run from a path, its `__package__` is empty or `None`: a
    /// relative name raises against either, so an import goes on only with the module's own
    /// names.
    pub(crate) fn own_name(&self, def: Option<&Inst>) -> Option<&str> {
        let global = match def.map(|i| &i.kind) {
            Some(InstKind::LoadGlobal { name, .. })
                if !self.module.unknown_globals.contains(name) =>
            {
                name.as_str()
            }
            _ => return None,
        };
        let own = self.module_name();
        match global {
            "__name__" => Some(own),
            "__package__" if self.module.is_package => Some(own),
            "__package__" => Some(own.rsplit_once('.').map_or("", |(parent, _)| parent)),
            _ => None,
        }
    }

    /// The module a call of `fqn` in the function of `shape` gives, when the catalog says the
    /// function imports a module by name (`heki_kb::EcosystemEntry::loads_module`): the module
    /// its constant name names ([`Self::str_constant_in`]), a relative one anchored at a
    /// constant `package` or at the module's own name ([`Self::own_name`]), or, for
    /// `__import__` passed no names to take (`heki_kb::LoadsModule::fromlist`), its top-level
    /// package. `None` when a part is not constant, the call passes a `level` other than `0`,
    /// or the name is no module heki can name ([`ProjectDecls::names_module`]).
    pub(crate) fn module_loaded(
        &self,
        fqn: &str,
        shape: &FnShape<'_>,
        args: &[VarId],
        kwargs: &[(Option<String>, VarId)],
        star_from: Option<u8>,
    ) -> Option<String> {
        let loads = self.catalog(fqn)?.loads_module.as_deref()?;
        let bound = |slot: &heki_kb::ArgSlot| {
            bound_arg(args, kwargs, star_from, (slot.arg, slot.param.as_deref()))
        };
        let text = |v: VarId| self.str_constant_in(shape, v, &FxHashMap::default());
        match loads.level.as_ref().map(bound) {
            None | Some(BoundArg::Unbound) => {}
            Some(BoundArg::Var(level)) if shape.int_const(level) == Some(0) => {}
            Some(_) => return None,
        }
        let BoundArg::Var(name) = bound(&loads.name) else {
            return None;
        };
        let name = text(name)?;
        let package = match loads.package.as_ref().map(bound) {
            _ if !name.starts_with('.') => None,
            Some(BoundArg::Var(p)) => Some(match self.own_name(shape.inst(shape.copy_root(p))) {
                Some(own) => own.to_owned(),
                None => text(p)?,
            }),
            _ => return None,
        };
        let module = crate::environment::absolute_module_name(&name, package.as_deref(), false)?;
        let top_level = |module: String| match module.split_once('.') {
            Some((top, _)) => top.to_owned(),
            None => module,
        };
        let module = match loads.fromlist.as_ref().map(bound) {
            None => module,
            Some(BoundArg::Unbound) => top_level(module),
            Some(BoundArg::Var(names)) => match takes_no_names(shape, names)? {
                true => top_level(module),
                false => module,
            },
            Some(BoundArg::Unpacked) => return None,
        };
        self.project.names_module(&module).then_some(module)
    }

    /// The symbol the head of the decorator `text` of `f` (a function or a class body) is bound
    /// to ([`ModuleDecls::decorator_symbol`]), or, for `object.method` where `object` is a
    /// module global holding an instance of a library class, the method of that class
    /// (`app.command` after `app = typer.Typer()` is `typer.Typer.command`). A class the project
    /// defines and a name a function around `f` binds are not taken: the global is not the
    /// receiver there.
    pub(crate) fn decorator_symbol(&self, f: &IrFunction, text: &str) -> Option<String> {
        (self.library_instance_method(f, text))
            .map(|(_, symbol)| symbol)
            .or_else(|| self.module.decorator_symbol(text))
    }

    /// The module global whose library instance the decorator `text` of `f` is a method of
    /// ([`Self::decorator_symbol`]): `app` of `@app.command()`.
    pub(crate) fn decorator_receiver<'t>(&self, f: &IrFunction, text: &'t str) -> Option<&'t str> {
        (self.library_instance_method(f, text)).map(|(object, _)| object)
    }

    fn library_instance_method<'t>(
        &self,
        f: &IrFunction,
        text: &'t str,
    ) -> Option<(&'t str, String)> {
        let (head, _) = decorator_parts(text);
        let (object, method) = head.split_once('.')?;
        if method.contains('.')
            || self.module.imports.contains_key(object)
            || self.module.aliases.contains_key(object)
        {
            return None;
        }
        let Some(Ty::Inst(obj)) = self
            .project
            .global_type(self.module, object, Asker::Production)
        else {
            return None;
        };
        if self.project.is_project_class(&obj.class) {
            return None;
        }
        let mut scope = f.enclosing;
        while let Some(id) = scope {
            let g = self.ir().function(id);
            if !g.is_class_body && !g.is_module_body && self.local_names(g).shadows(object) {
                return None;
            }
            scope = g.enclosing;
        }
        Some((object, format!("{}.{method}", obj.class)))
    }

    /// A decorator read as a local or a cell must resolve in a function. A factory's
    /// import or parameter can shadow the module even across an intervening class.
    pub(crate) fn nested_decorator_symbol(
        &self,
        text: &str,
        parent: &IrFunction,
        scopes: &mut FxHashMap<FunctionId, LocalNames>,
        budget: &Budget,
    ) -> Option<String> {
        let (head, _) = decorator_parts(text);
        reach(
            budget,
            [parent.id],
            |id, out| out.extend(self.ir().function(id).enclosing),
            |id| {
                let f = self.ir().function(id);
                if !f.is_class_body && !f.is_module_body {
                    let locals = scopes.entry(id).or_insert_with(|| self.local_names(f));
                    if locals.shadows(head) {
                        return Visit::Stop(self.module.lookup(head, false, locals).object());
                    }
                }
                Visit::Expand
            },
        )
        .open_means(None)
        .flatten()
    }

    /// The names the function `f` binds itself ([`LocalNames`]), which shadow the module's names
    /// in the annotations of its locals. The parameters' annotations are read in the scope
    /// around the function, and a module or class body's bindings are the module's own.
    pub(crate) fn local_names(&self, f: &IrFunction) -> LocalNames {
        let mut names = self.module.signature_names(f);
        if f.is_module_body || f.is_class_body {
            return names;
        }
        // The statements binding each name, by span (`None`: a parameter). A statement lowered
        // more than once (a `finally` body, once per way out of the `try`) binds it once.
        let mut binders: FxHashMap<&str, Vec<Option<Span>>> = FxHashMap::default();
        for p in &f.params {
            binders.entry(&p.name).or_default().push(None);
        }
        for inst in f.blocks.iter().flat_map(|b| &b.insts) {
            let Some(name) = bound_name(f, &inst.kind) else {
                continue;
            };
            let spans = binders.entry(name).or_default();
            if !spans.contains(&Some(inst.span)) {
                spans.push(Some(inst.span));
            }
        }
        for (name, spans) in binders {
            let import = match spans[..] {
                [Some(span)] => self.import_by_span.get(&span).cloned(),
                _ => None,
            };
            names.1.remove(name);
            names.0.insert(name.to_owned(), import);
        }
        names
    }
}

/// The name the instruction `kind` of `f` binds in the scope of `f`.
pub(crate) fn bound_name<'f>(f: &'f IrFunction, kind: &'f InstKind) -> Option<&'f str> {
    match kind {
        // A load names its variable after what it reads: no binding.
        InstKind::LoadGlobal { .. }
        | InstKind::LoadDeref { .. }
        | InstKind::LoadCell { .. }
        | InstKind::LoadName { .. } => None,
        InstKind::StoreDeref { name, .. } => Some(name),
        kind => kind.dst().and_then(|dst| f.var_name(dst)),
    }
}

/// What [`TypeCtx::field_held`] finds in an attribute.
pub(crate) enum FieldHeld<'t> {
    /// What the call constructing the instance bound, as its type carries it.
    Built(&'t Elem),
    /// The named objects every construction of the class binds.
    Joined(Ty),
    /// More objects than a call through the attribute is resolved to.
    TooMany,
}

/// The constructor field of `fields` an argument in `slot` binds: the positional fields in
/// order, a keyword by the field's keyword.
fn bound_field<'f>(
    fields: &'f [std::borrow::Cow<'_, fields::InitField>],
    slot: ArgSlot<'_>,
) -> Option<&'f fields::InitField> {
    let field = match slot {
        ArgSlot::Position(i) => fields.iter().filter(|f| !f.kw_only).nth(i)?,
        ArgSlot::Keyword(k) => fields.iter().find(|f| f.keyword() == k)?,
    };
    Some(&**field)
}

/// The [`TypePredicate`] of `decl` where a call runs the signature that declares it: no
/// decorator replaces the function, no other definition or `typing.overload` signature of the
/// name may be the one called, and it is a plain function, not a property or `async def`.
fn decl_predicate(decl: &FunctionDecl) -> Option<&TypePredicate> {
    let plain = decl.called_as_defined
        && !decl.is_async
        && !decl.overloaded
        && !decl.definitions_differ
        && !decl.reads_as_property();
    decl.type_predicate.as_ref().filter(|_| plain)
}
