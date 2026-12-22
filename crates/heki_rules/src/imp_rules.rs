//! `IMP201` import boundaries (`[[tool.heki.import-boundaries]]`): which modules a module may import,
//! and `IMP202`, its strict sibling for the imports whose module heki cannot name; `IMP101`,
//! import cycles ([`cycles`]); `IMP102`, circular imports that fail ([`circular`]); `IMP104`,
//! development code imported by package code ([`development`]); `IMP302`, distributions
//! declared only in extras, loaded while the package loads ([`dependencies`]). Which module an import loads is decided by `heki_effect::imports` alone.

mod allowances;
mod circular;
mod cycles;
mod dependencies;
mod development;
mod lazy_listing;
mod policy;
mod shared_walk;

pub(crate) use policy::{ImportPolicy, MAX_POLICY_PAIR_CHECKS};
use policy::{OpenImport, outside, outside_owner, private_owner, quoted, without_allowances};

pub use circular::circular_failure_files;
pub(crate) use circular::imp102;
pub use cycles::import_cycle_files;
pub(crate) use cycles::{ClosedCycles, imp101};
pub use dependencies::dependency_report_files;
pub(crate) use dependencies::imp302;
pub use development::development_import_files;
pub(crate) use development::imp104;
pub(crate) use lazy_listing::imp105_imp106;

use crate::allowance_uses::{AllowanceUses, EntryMarks, Judging};
use crate::mut_rules::{contract_places, reports_unresolved};
use crate::patterns::PartIndex;
use crate::{
    CheckContext, GLOB_CHARACTERS, NamePart, RuleConfigError, RuleSelection, SummarySnapshot,
    has_glob_syntax,
};
use allowances::{NamedSteps, mark_walked_allowances};
use heki_diagnostics::{
    Certainty, ContractEntry, Diagnostic, OpenRecord, Reached, RelatedLocation,
};
use heki_effect::code_kind::CodeKind;
use heki_effect::imports::{
    ChainStep, ImportForm, ImportGraph, ImportSite, ImportTargets, ModuleRef, Named, ReadTime,
    Target, Timing, path_cuts,
};
use heki_effect::{AccessKind, DeclKeys, ProjectDecls};
use heki_env::modes::{self, MODULE_READS, REACH, TYPE_CHECKING};
use heki_env::{HekiConfig, ImportBoundaryRule};
use heki_ir::walk::{Answer, Budget, ReadLog, Visit, reach_breadth_first};
use rustc_hash::{FxHashMap, FxHashSet};
use shared_walk::SharedWalk;
pub use shared_walk::UnjudgedImporters;
pub(crate) use shared_walk::unjudged_importers;
use std::collections::BTreeSet;
use std::sync::Arc;

const SECTION: &str = "import-boundaries";

/// The key of an import boundary listing what it leaves out, and how its rules name it.
const EXCLUDE: &str = "exclude";
const EXCLUDED: &str = "import-boundaries.exclude";

/// The groups a module pattern can name instead of modules. `<private>` names an import, not a
/// module alone: it needs the module's importer ([`Imported::importer`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Group {
    Stdlib,
    Project,
    ThirdParty,
    /// A private module of the project imported from outside its owner ([`private_owner`]).
    Private,
}

impl Group {
    const NAMES: [(&'static str, Self); 4] = [
        ("<stdlib>", Self::Stdlib),
        ("<project>", Self::Project),
        ("<third-party>", Self::ThirdParty),
        ("<private>", Self::Private),
    ];

    fn matches(self, module: Imported<'_>) -> bool {
        match self {
            Self::Project => module.project,
            Self::Stdlib => !module.project && heki_env::is_stdlib_module(module.name),
            Self::ThirdParty => !module.project && !heki_env::is_stdlib_module(module.name),
            Self::Private => {
                module.project && outside_owner(module.importer, private_owner(module.name))
            }
        }
    }

    /// Whether the group only names imports to forbid: an allowed list of them would allow the
    /// imports a convention leaves out.
    fn forbids_only(self) -> bool {
        self == Self::Private
    }
}

/// The importer of a module, as a group naming an import by the module's owner sees it.
#[derive(Debug, Clone, Copy)]
struct Importer<'n> {
    name: &'n str,
    /// A test module ([`heki_effect::code_kind::is_test_module`]): it reaches into the packages
    /// it tests by design.
    test: bool,
}

/// The `entry-packages` entry `part` as it judges the import of `module`: the outermost package
/// strictly above the module that the entry names and the importer is outside of. A module below
/// a package makes it one, so a name with no module below it matches nothing.
fn entered_package<'n>(part: &NamePart, module: Imported<'n>) -> Option<&'n str> {
    let importer = module.importer.filter(|_| module.project)?;
    let name = module.name;
    let enters = |package: &str| outside(importer, package);
    if part.glob().is_none() {
        let package = part.text();
        let below = name.len() > package.len()
            && name.starts_with(package)
            && name.as_bytes()[package.len()] == b'.';
        return (below && enters(package)).then(|| &name[..package.len()]);
    }
    (name.match_indices('.'))
        .map(|(end, _)| &name[..end])
        .find(|&package| part.is_match(package) && enters(package))
}

/// The `entry-packages` entry `text`, a package or a glob of packages: a group or a name of a
/// module names no package.
pub(crate) fn entry_package_part(
    text: &str,
    context: &'static str,
) -> Result<NamePart, RuleConfigError> {
    if text.starts_with('<') || text.contains(':') {
        return Err(RuleConfigError::EntryPackage {
            pattern: text.to_owned(),
            context,
        });
    }
    NamePart::new(text, text, context)
}

/// A module an import loads, as a contract judges it.
#[derive(Debug, Clone, Copy)]
struct Imported<'n> {
    name: &'n str,
    /// One of the project's modules (`<project>`).
    project: bool,
    /// The name a `from` import of this module takes (`n` of `from name import n`), when the
    /// import takes a name of the module and not a submodule.
    taken: Option<&'n str>,
    /// The module whose own import or read this is. `None` on a step of a walk past the judged
    /// importer: the step is another module's import, which no group naming an import judges
    /// for it.
    importer: Option<Importer<'n>>,
}

impl<'n> Imported<'n> {
    fn of(graph: &'n ImportGraph<'_>, m: ModuleRef) -> Self {
        Self {
            name: graph.name(m),
            project: matches!(m, ModuleRef::Project(_)),
            taken: None,
            importer: None,
        }
    }

    /// The module as the import `site` takes it: with the name of a `from` import of it.
    fn at(self, site: &'n ImportSite) -> Self {
        Self {
            taken: taken_name(site, self.name),
            ..self
        }
    }

    /// The module as the judged `importer` imports it.
    fn by(self, importer: Option<Importer<'n>>) -> Self {
        Self { importer, ..self }
    }
}

/// The name that `from module import name` takes from `module`, when `site` is that import. Its
/// target is then `module.name`: a name of the module, or a submodule that heki cannot tell from
/// one.
fn taken_name<'s>(site: &'s ImportSite, module: &str) -> Option<&'s str> {
    match (&site.form, &site.modules) {
        (ImportForm::From(name), Answer::Known(named)) => {
            matches!(&named[..], [Named::Module(m)] if m == module).then_some(name.as_str())
        }
        _ => None,
    }
}

/// A module pattern: a whole module name or a glob (`*` spans dots), or a group, or a name of
/// a module, which only `from module import name` imports, or an `entry-packages` entry, which
/// names the modules strictly below the packages it names imported from outside them. A dotted
/// name is read as Python reads `from a.b import c`, which takes a name or a submodule: the
/// name `Invoice` of the project module `app.billing` for `app.billing.Invoice`, when the module
/// may bind it (a star import included) and that is no module of the project. A glob, and a name of a module outside the project, whose names
/// heki does not know, are both: the module and the name a `from` import takes
/// (`yaml.safe_load`, `pkg.*._[!_]*`).
#[derive(Debug, Clone)]
enum ImportPattern {
    Module(NamePart),
    Group(Group),
    Name { module: NamePart, name: NamePart },
    Entry(NamePart),
}

impl ImportPattern {
    /// `names`: the list may name a name of a module (every list but `relative-imports`).
    /// `decls`: the modules of the project and the names they bind, when the contracts read them.
    fn new(
        text: &str,
        context: &'static str,
        (names, decls): (bool, Option<&ProjectDecls>),
    ) -> Result<Self, RuleConfigError> {
        // A colon entry heki reads no more and gives no dotted spelling (`a:b:c`).
        if text.contains(':') {
            return Err(RuleConfigError::ImportName {
                pattern: text.to_owned(),
                context,
            });
        }
        if let Some((module, name)) = text.rsplit_once('.')
            && names
            && !has_glob_syntax(text)
            && let Some(decls) = decls
            && decls.module(module).is_some_and(|m| m.may_bind(name))
            && decls.module(text).is_none()
        {
            return Ok(Self::Name {
                module: NamePart::new(module, text, context)?,
                name: NamePart::new(name, text, context)?,
            });
        }
        if text.starts_with('<') {
            return (Group::NAMES.iter())
                .find(|(name, _)| *name == text)
                .map(|&(_, group)| Self::Group(group))
                .ok_or_else(|| RuleConfigError::ImportGroup {
                    pattern: text.to_owned(),
                    context,
                });
        }
        Ok(Self::Module(NamePart::new(text, text, context)?))
    }

    fn matches(&self, module: Imported<'_>) -> bool {
        match self {
            Self::Module(part) => part.is_match(module.name),
            Self::Group(group) => group.matches(module),
            Self::Name { .. } => self.names(module),
            Self::Entry(part) => entered_package(part, module).is_some(),
        }
    }

    /// Whether the pattern is a name of a module that the import of `module` takes: a name
    /// of a module, or a module pattern naming the dotted name the import takes, a glob or of a
    /// module outside the project ([`Self::Module`] reads both ways).
    fn names(&self, module: Imported<'_>) -> bool {
        match self {
            Self::Name { module: part, name } => {
                module.taken.is_some_and(|taken| name.is_match(taken)) && part.is_match(module.name)
            }
            Self::Module(part) => module.taken.is_some_and(|taken| {
                (part.glob().is_some() || !module.project)
                    && part.is_match(&format!("{}.{taken}", module.name))
            }),
            Self::Group(_) | Self::Entry(_) => false,
        }
    }

    /// Whether some module whose name starts with `head` may match.
    fn may_match_under(&self, head: &str) -> bool {
        match self {
            Self::Module(part) => match part.glob() {
                None => part.text().len() > head.len() && part.text().starts_with(head),
                Some(_) => {
                    let literal = literal_prefix(part.text());
                    literal.starts_with(head) || head.starts_with(literal)
                }
            },
            Self::Group(_) => true,
            // A by-name import takes no name of a module.
            Self::Name { .. } => false,
            Self::Entry(part) => {
                let below = match part.glob() {
                    None => format!("{}.", part.text()),
                    Some(_) => literal_prefix(part.text()).to_owned(),
                };
                below.starts_with(head) || head.starts_with(&below)
            }
        }
    }

    /// Whether the pattern cannot break the contract for the importer `by` whatever module a
    /// site imports: `<private>` and `entry-packages` name an import by an importer outside a
    /// package, never a test module's, and no one on a step of a walk past the judged importer
    /// (`None`). An `entry-packages` entry naming one package is never entered by an importer
    /// inside it either. A glob may name a package the importer is outside of.
    fn exempts(&self, by: Option<Importer<'_>>) -> bool {
        match self {
            Self::Group(Group::Private) => by.is_none_or(|i| i.test),
            Self::Entry(part) => {
                by.is_none_or(|i| i.test || (part.glob().is_none() && !outside(i, part.text())))
            }
            Self::Module(_) | Self::Group(_) | Self::Name { .. } => false,
        }
    }

    /// Whether every module whose name starts with `head` matches: a glob ending in its only
    /// `*` after a prefix of `head` (`pkg.plugins.*`, `pkg.*`, `*`).
    fn matches_all_under(&self, head: &str) -> bool {
        match self {
            Self::Module(part) => {
                let literal = literal_prefix(part.text());
                part.text().len() == literal.len() + 1
                    && part.text().ends_with('*')
                    && head.starts_with(literal)
            }
            Self::Group(_) | Self::Name { .. } | Self::Entry(_) => false,
        }
    }
}

/// The text of a pattern before its first character with a glob meaning.
fn literal_prefix(text: &str) -> &str {
    text.find(GLOB_CHARACTERS).map_or(text, |at| &text[..at])
}

/// Whether a pattern is one of the allowed, the forbidden, or the relative imports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Side {
    Allowed,
    Forbidden,
    Relative,
}

/// The allowed, the forbidden, or the relative imports of a contract.
#[derive(Debug, Default)]
struct Imports {
    patterns: Vec<ImportPattern>,
    /// Whether some pattern is a name of a module: a name of a project module, a glob, or a
    /// dotted name whose first name is no project module ([`ImportPattern::names`]).
    names: bool,
}

impl Imports {
    fn is_set(&self) -> bool {
        !self.patterns.is_empty()
    }

    /// Whether some pattern is a name of a module.
    fn names(&self) -> bool {
        self.names
    }

    /// Whether every pattern is a name of a module, and there is one.
    fn only_names(&self) -> bool {
        self.is_set() && (self.patterns.iter()).all(|p| matches!(p, ImportPattern::Name { .. }))
    }

    /// The place of the first pattern matching the import of `module`, of which `indexed` is
    /// the first module pattern the index of module patterns finds: a group or a name of a
    /// module before it, else `indexed`.
    fn first_matching(&self, module: Imported<'_>, indexed: Option<usize>) -> Option<usize> {
        let before = &self.patterns[..indexed.unwrap_or(self.patterns.len())];
        let other = before.iter().position(|p| match p {
            ImportPattern::Group(_) | ImportPattern::Entry(_) => p.matches(module),
            ImportPattern::Name { .. } | ImportPattern::Module(_) => p.names(module),
        });
        other.or(indexed)
    }
}

/// What a contract walks from an importer (`reach`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reach {
    /// Each import site of the importer.
    Statement,
    /// What loading the importer loads while it loads.
    ImportTime,
    /// What any chain of imports that run leads to.
    All,
}

/// Why an import breaks a contract, with the entry of the contract that says so: the first
/// `forbid-imports` pattern the module matches (`Forbidden`), or the `relative-imports` one
/// (`Absolute`), by its list and place there.
#[derive(Debug, Clone, Copy)]
struct Breach {
    why: Why,
    entry: Option<(&'static str, usize)>,
}

impl From<Why> for Breach {
    fn from(why: Why) -> Self {
        Self { why, entry: None }
    }
}

/// A module pattern of `allow-imports`, `forbid-imports`, or `relative-imports` that a
/// name matches: its contract, its list, and its place there.
#[derive(Debug, Clone, Copy)]
struct Matched {
    contract: usize,
    side: Side,
    position: usize,
}

/// The place of the first pattern of contract `c` on `side` among `matched`.
fn first_matched(matched: &[Matched], c: usize, side: Side) -> Option<usize> {
    (matched.iter())
        .filter(|m| m.contract == c && m.side == side)
        .map(|m| m.position)
        .min()
}

/// Why an import breaks a contract.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Why {
    Forbidden,
    /// A forbidden import by `<private>`: a private module of another package.
    Private,
    /// A forbidden import by `entry-packages`: a module below a package entered only through
    /// itself.
    Entry,
    NotAllowed,
    /// The contract allows no import: it sets none of `allow-imports`, `forbid-imports`,
    /// and `relative-imports`.
    AllowsNone,
    /// The importer names by its full name a module the contract allows only through a relative
    /// import (`relative-imports`).
    Absolute,
}

struct ImportContract<'c> {
    /// How a report names the contract ([`heki_env::contract_label`]).
    label: String,
    note: Option<&'c str>,
    allowed: Imports,
    /// The `forbid-imports` patterns, then the `entry-packages` ones from `entries_from` on.
    forbidden: Imports,
    entries_from: usize,
    /// The `entry-packages` entries, as `forbidden` holds them.
    entries: Vec<NamePart>,
    /// The modules allowed only through a relative import.
    relative: Imports,
    type_checking: bool,
    reach: Reach,
    report_unresolved: bool,
    /// The modules an importer reaches by value count as imports of them (`module-reads =
    /// "report"`).
    module_reads: bool,
    marks: ImportMarks,
}

/// Where the entries of a contract's allowing keys that allowed an import are marked
/// (`unused-allowances`): the importers and the import pairs of `exclude` share its marks, by
/// their places in it.
#[derive(Debug, Default)]
struct ImportMarks {
    allowed: EntryMarks,
    excluded: EntryMarks,
}

impl ImportMarks {
    fn of(uses: Option<&AllowanceUses>, c: usize) -> Self {
        let marks = |key| AllowanceUses::marks(uses, SECTION, c, key);
        Self {
            allowed: marks("allow-imports"),
            excluded: marks(EXCLUDE),
        }
    }
}

impl ImportContract<'_> {
    /// Whether the contract lists the modules it allows: every other import breaks it, unless
    /// `forbid-imports` is set.
    fn lists_allowed(&self) -> bool {
        self.allowed.is_set() || self.relative.is_set()
    }

    /// Whether an import site of `timing` counts: every class that runs (and `type-checking`
    /// with the key); with `reach = "import-time"`, only what runs while the module loads.
    fn counts(&self, timing: Answer<Timing>) -> bool {
        match (self.reach, timing) {
            (Reach::ImportTime, timing) => timing == Answer::Known(Timing::Body),
            (_, Answer::Known(Timing::TypeChecking)) => self.type_checking,
            _ => true,
        }
    }

    /// Why an import a site may make, of a module some of whose names heki cannot tell, may
    /// break the contract.
    /// `None` when the importer `by` is exempt from every forbidden pattern.
    fn open_why(&self, by: Option<Importer<'_>>) -> Option<Why> {
        if self.forbidden.is_set() {
            (!self.forbidden.patterns.iter().all(|p| p.exempts(by))).then_some(Why::Forbidden)
        } else if self.lists_allowed() {
            Some(Why::NotAllowed)
        } else {
            Some(Why::AllowsNone)
        }
    }

    /// The text of a report naming the `broken` modules that `importer` imports, each with why it
    /// breaks the contract: the modules of one reason together, `after` following the first of
    /// them. A private module's report names its owner, and a module below an entry package the
    /// package: the modules of one owner or package go together.
    fn breaks_text(&self, broken: &[(String, Breach)], importer: &str, after: &str) -> String {
        let mut reasons: Vec<(Vec<String>, Why, Option<String>)> = Vec::new();
        for (name, breach) in broken {
            let why = breach.why;
            let owner = match why {
                Why::Private => private_owner(name).map(|o| format!(", private to `{o}`")),
                Why::Entry => (self.entered(name, breach, importer))
                    .map(|p| format!(", inside `{p}`, which is entered through `{p}` only")),
                _ => None,
            };
            match reasons
                .iter_mut()
                .find(|(_, w, o)| *w == why && *o == owner)
            {
                Some((names, ..)) => names.push(name.clone()),
                None => reasons.push((vec![name.clone()], why, owner)),
            }
        }
        let texts: Vec<String> = (reasons.iter().enumerate())
            .map(|(i, (names, why, owner))| {
                let after = if i == 0 { after } else { "" };
                let owner = owner.as_deref().unwrap_or_default();
                format!(
                    "{}{after}{owner}, {}",
                    quoted(names, "or"),
                    self.why_text(*why, false)
                )
            })
            .collect();
        texts.join(", or ")
    }

    /// The entry package that `breach`, a break by an `entry-packages` entry, names for the
    /// module `name` that `importer` imports.
    fn entered<'n>(&self, name: &'n str, breach: &Breach, importer: &'n str) -> Option<&'n str> {
        let (_, position) = breach.entry?;
        let part = &self.entries[position];
        let module = Imported {
            name,
            project: true,
            taken: None,
            importer: Some(Importer {
                name: importer,
                test: false,
            }),
        };
        entered_package(part, module)
    }

    /// The help of a report of the `broken` modules that `importer` imports: the contract's
    /// `message`, or for a module below an entry package, where to import it from.
    fn help(&self, broken: &[(String, Breach)], importer: &str) -> Option<String> {
        self.note.map(str::to_owned).or_else(|| {
            let package = (broken.iter())
                .filter(|(_, breach)| breach.why == Why::Entry)
                .find_map(|(name, breach)| self.entered(name, breach, importer))?;
            Some(format!("import it from `{package}`, or add it there"))
        })
    }

    /// The text of a report saying why the import may break it, for one of `whys`.
    fn may_break_text(&self, whys: &[Why]) -> String {
        let texts: Vec<String> = whys.iter().map(|why| self.why_text(*why, true)).collect();
        texts.join(", or ")
    }

    /// The text of a report saying why the import breaks it.
    fn why_text(&self, why: Why, may: bool) -> String {
        let label = &self.label;
        match (why, may) {
            (Why::Forbidden | Why::Private | Why::Entry, false) => {
                format!("a forbidden import of {label}")
            }
            (Why::Forbidden, true) => format!("which may be a forbidden import of {label}"),
            (Why::Private, true) => format!(
                "which may be a private module of another package, a forbidden import of {label}"
            ),
            (Why::Entry, true) => format!(
                "which may be a module inside a package entered only through itself, a forbidden \
                 import of {label}"
            ),
            (Why::NotAllowed, false) => format!("not among the allowed imports of {label}"),
            (Why::NotAllowed, true) => {
                format!("which may be outside the allowed imports of {label}")
            }
            (Why::AllowsNone, _) => format!("and {label} allows no imports"),
            (Why::Absolute, false) => {
                format!("which {label} allows only through a relative import")
            }
            (Why::Absolute, true) => {
                format!("which may be a module {label} allows only through a relative import")
            }
        }
    }
}

/// An import pair of `exclude`: an importer pattern (indexed) and the imported one, with its
/// contract and its place in the list.
struct IgnoredPair {
    contract: usize,
    position: usize,
    imported: ImportPattern,
}

/// The `import-boundaries` contracts, their patterns indexed together.
struct ImportContracts<'c> {
    contracts: Vec<ImportContract<'c>>,
    /// The `importers` patterns, with their contracts; the contracts without the key judge
    /// every module.
    importers: (PartIndex, Vec<usize>),
    every_module: Vec<usize>,
    /// The importer patterns of `exclude`, with their contracts and places in the list.
    exempt: (PartIndex, Vec<(usize, usize)>),
    /// The module patterns of `allow-imports`, `forbid-imports`, and `relative-imports`.
    imports: (PartIndex, Vec<Matched>),
    /// The importer sides of the import pairs of `exclude`, each with its pair.
    ignored: (PartIndex, Vec<IgnoredPair>),
}

/// Module patterns of the contracts, parsed and indexed with what each belongs to.
fn indexed<T>(
    entries: Vec<(NamePart, T)>,
    context: &'static str,
) -> Result<(PartIndex, Vec<T>), RuleConfigError> {
    let (parts, owners): (Vec<NamePart>, Vec<T>) = entries.into_iter().unzip();
    Ok((PartIndex::new(parts.iter().enumerate(), context)?, owners))
}

/// A pattern of importing modules: a group names imported modules only, so one here would
/// match nothing.
fn module_part(text: &str, context: &'static str) -> Result<NamePart, RuleConfigError> {
    if text.starts_with('<') {
        return Err(RuleConfigError::ImporterGroup {
            pattern: text.to_owned(),
            context,
        });
    }
    NamePart::new(text, text, context)
}

impl<'c> ImportContracts<'c> {
    /// The contracts of `rules`, marking the allowances that allow an import in `uses`, with
    /// `decls` telling the modules of the project and the names they bind.
    fn new(
        rules: &'c [ImportBoundaryRule],
        uses: Option<&AllowanceUses>,
        decls: Option<&ProjectDecls>,
    ) -> Result<Self, RuleConfigError> {
        let mut contracts = Vec::new();
        let (mut importers, mut every_module, mut exempt) = (Vec::new(), Vec::new(), Vec::new());
        let (mut imports, mut ignored) = (Vec::new(), Vec::new());
        for (c, rule) in rules.iter().enumerate() {
            match &rule.importers {
                None => every_module.push(c),
                Some(patterns) => {
                    for text in patterns {
                        importers.push((module_part(text, "import-boundaries.importers")?, c));
                    }
                }
            }
            for (position, text) in rule.excluded_importers() {
                exempt.push((module_part(text, EXCLUDED)?, (c, position)));
            }
            let mut sides = [Imports::default(), Imports::default(), Imports::default()];
            for (side, texts, context) in [
                (
                    Side::Allowed,
                    &rule.allow_imports,
                    "import-boundaries.allow-imports",
                ),
                (
                    Side::Forbidden,
                    &rule.forbid_imports,
                    "import-boundaries.forbid-imports",
                ),
                (
                    Side::Relative,
                    &rule.relative_imports,
                    "import-boundaries.relative-imports",
                ),
            ] {
                for text in texts {
                    if side == Side::Relative && text.starts_with('<') {
                        return Err(RuleConfigError::RelativeGroup {
                            pattern: text.clone(),
                            context,
                        });
                    }
                    let names = side != Side::Relative;
                    let pattern = ImportPattern::new(text, context, (names, decls))?;
                    if side == Side::Allowed
                        && matches!(pattern, ImportPattern::Group(g) if g.forbids_only())
                    {
                        return Err(RuleConfigError::AllowedGroup {
                            pattern: text.clone(),
                            context,
                        });
                    }
                    if let ImportPattern::Module(part) = &pattern {
                        let position = sides[side as usize].patterns.len();
                        let matched = Matched {
                            contract: c,
                            side,
                            position,
                        };
                        imports.push((part.clone(), matched));
                    }
                    let first = |m: &str| {
                        (m.split('.').next())
                            .is_some_and(|f| decls.is_some_and(|d| d.module(f).is_some()))
                    };
                    sides[side as usize].names |= match &pattern {
                        ImportPattern::Name { .. } => true,
                        ImportPattern::Module(part) => {
                            part.glob().is_some()
                                || part.text().contains('.') && !first(part.text())
                        }
                        ImportPattern::Group(_) | ImportPattern::Entry(_) => false,
                    };
                    sides[side as usize].patterns.push(pattern);
                }
            }
            for (position, entry) in rule.excluded_imports() {
                let context = EXCLUDED;
                let (importer, imported) =
                    entry.sides().ok_or_else(|| RuleConfigError::ImportPair {
                        pattern: entry.text().to_owned(),
                        context,
                    })?;
                let imported = ImportPattern::new(imported, context, (true, decls))?;
                ignored.push((
                    module_part(importer, context)?,
                    IgnoredPair {
                        contract: c,
                        position,
                        imported,
                    },
                ));
            }
            let [allowed, mut forbidden, relative] = sides;
            let entries_from = forbidden.patterns.len();
            let entries = (rule.entry_packages.iter())
                .map(|text| entry_package_part(text, "import-boundaries.entry-packages"))
                .collect::<Result<Vec<_>, _>>()?;
            (forbidden.patterns).extend(entries.iter().cloned().map(ImportPattern::Entry));
            contracts.push(ImportContract {
                label: heki_env::contract_label(&rule.name),
                note: rule.message.as_deref(),
                allowed,
                forbidden,
                entries_from,
                entries,
                relative,
                type_checking: modes::value(rule.type_checking.as_deref(), TYPE_CHECKING)
                    == "report",
                reach: match modes::value(rule.reach.as_deref(), REACH) {
                    "statement" => Reach::Statement,
                    "import-time" => Reach::ImportTime,
                    _ => Reach::All,
                },
                report_unresolved: reports_unresolved(rule.unresolved.as_deref()),
                module_reads: modes::value(rule.module_reads.as_deref(), MODULE_READS) == "report",
                marks: ImportMarks::of(uses, c),
            });
        }
        Ok(Self {
            contracts,
            importers: indexed(importers, "import-boundaries.importers")?,
            every_module,
            exempt: indexed(exempt, EXCLUDED)?,
            imports: indexed(imports, "import-boundaries.allow-imports")?,
            ignored: indexed(ignored, EXCLUDED)?,
        })
    }

    /// The contracts judging the module `importer`, ascending.
    fn judging(&self, importer: &str) -> Vec<usize> {
        let exempt: Vec<usize> = self.exempting(importer).map(|(c, _)| c).collect();
        let mut out = self.importing(importer);
        out.retain(|c| !exempt.contains(c));
        out
    }

    /// The contracts whose importers `importer` is, exempt or not, ascending.
    fn importing(&self, importer: &str) -> Vec<usize> {
        let (index, owners) = &self.importers;
        let mut ids = Vec::new();
        index.find(importer, &mut ids);
        let mut out: Vec<usize> = (ids.into_iter().map(|i| owners[i]))
            .chain(self.every_module.iter().copied())
            .collect();
        out.sort_unstable();
        out.dedup();
        out
    }

    /// Mark every import pair of the `exclude` of contract `c`.
    fn mark_pairs(&self, c: usize) {
        let (_, pairs) = &self.ignored;
        let marks = &self.contracts[c].marks.excluded;
        (pairs.iter().filter(|p| p.contract == c)).for_each(|p| marks.set(p.position));
    }

    /// Whether contract `c` judges the import pairs of its `exclude` (`unused-allowances`): the
    /// walks mark the ones they stop at.
    fn judges_pairs(&self, c: usize) -> bool {
        let (_, pairs) = &self.ignored;
        self.contracts[c].marks.excluded.is_on() && pairs.iter().any(|p| p.contract == c)
    }

    /// Whether the `exclude` of contract `c` holds a pattern of importers.
    fn exempts_importers(&self, c: usize) -> bool {
        self.exempt.1.iter().any(|&(k, _)| k == c)
    }

    /// The importer patterns of `exclude` naming `importer`: their contracts and places.
    fn exempting(&self, importer: &str) -> impl Iterator<Item = (usize, usize)> + '_ {
        let (index, owners) = &self.exempt;
        let mut ids = Vec::new();
        index.find(importer, &mut ids);
        ids.into_iter().map(|i| owners[i])
    }

    /// The contracts' module patterns that `name` matches.
    fn matched(&self, name: &str) -> Vec<Matched> {
        let (index, owners) = &self.imports;
        let mut ids = Vec::new();
        index.find(name, &mut ids);
        ids.into_iter().map(|i| owners[i]).collect()
    }

    /// Whether contract `c` allows `module` by what it lists as allowed (`allow-imports`,
    /// `relative-imports`), by the module patterns it `matched`. It is asked where the module
    /// would break the contract otherwise, so the `allow-imports` entries allowing a module
    /// that no `relative-imports` entry names are marked.
    fn allows(&self, c: usize, module: Imported<'_>, matched: &[Matched]) -> bool {
        let contract = &self.contracts[c];
        let listed = (contract.allowed.patterns.iter().enumerate()).filter(|(_, p)| match p {
            ImportPattern::Group(g) => g.matches(module),
            ImportPattern::Name { .. } | ImportPattern::Module(_) | ImportPattern::Entry(_) => {
                p.names(module)
            }
        });
        let indexed = (matched.iter()).filter(|m| m.contract == c && m.side == Side::Allowed);
        let mut allowing =
            (listed.map(|(position, _)| position)).chain(indexed.map(|m| m.position));
        if first_matched(matched, c, Side::Relative).is_some() {
            return true;
        }
        if !contract.marks.allowed.is_on() {
            return allowing.next().is_some();
        }
        let mut allowed = false;
        for position in allowing {
            contract.marks.allowed.set(position);
            allowed = true;
        }
        allowed
    }

    /// Why importing `module` breaks contract `c`, by the module patterns it `matched`; `None`
    /// when the contract allows it. A module of `relative-imports` is allowed here: how an import
    /// names it is judged apart ([`Self::judge`]).
    fn violates(&self, c: usize, module: Imported<'_>, matched: &[Matched]) -> Option<Breach> {
        let contract = &self.contracts[c];
        let forbidden = &contract.forbidden;
        match (contract.lists_allowed(), forbidden.is_set()) {
            (false, false) => Some(Why::AllowsNone.into()),
            (_, true) => {
                let indexed = first_matched(matched, c, Side::Forbidden);
                let position = forbidden.first_matching(module, indexed)?;
                let (why, entry) = match forbidden.patterns[position] {
                    ImportPattern::Group(Group::Private) => {
                        (Why::Private, ("forbid-imports", position))
                    }
                    ImportPattern::Entry(_) => (
                        Why::Entry,
                        ("entry-packages", position - contract.entries_from),
                    ),
                    _ => (Why::Forbidden, ("forbid-imports", position)),
                };
                (!self.allows(c, module, matched)).then_some(Breach {
                    why,
                    entry: Some(entry),
                })
            }
            (true, false) => (!self.allows(c, module, matched)).then_some(Why::NotAllowed.into()),
        }
    }

    /// Why the name that the import of `module` takes breaks contract `c` by a forbidden name
    /// alone (`forbid-imports = ["pkg.db:_*"]`), unless the contract allows it.
    fn forbids_taken(&self, c: usize, module: Imported<'_>, matched: &[Matched]) -> Option<Breach> {
        let forbidden = &self.contracts[c].forbidden;
        let position = forbidden.patterns.iter().position(|p| p.names(module))?;
        (!self.allows(c, module, matched)).then_some(Breach {
            why: Why::Forbidden,
            entry: Some(("forbid-imports", position)),
        })
    }

    /// The places of the import pairs of the `exclude` of contract `c` for `importer` whose
    /// imported side `accepts`.
    fn ignoring(
        &self,
        c: usize,
        importer: &str,
        accepts: impl Fn(&ImportPattern) -> bool,
    ) -> Vec<usize> {
        let (index, pairs) = &self.ignored;
        let mut ids = Vec::new();
        index.find(importer, &mut ids);
        (ids.into_iter().map(|i| &pairs[i]))
            .filter(|p| p.contract == c && accepts(&p.imported))
            .map(|p| p.position)
            .collect()
    }

    /// Whether contract `c` stops a walk at its step importing `module` by `importer`: it accepts
    /// the import (an import pair of `exclude`), or names the name the import takes, as an allowed import
    /// or as an accepted one of `importer`. The pairs are marked without following the chain past
    /// them, whatever lies there. `Some` holds the `allow-imports` entries naming the name: one
    /// is used only where the walk past the step reaches an import that breaks the contract with
    /// its allowing keys empty ([`Run::mark_named`]), as at a statement.
    fn cuts<'r>(
        &self,
        c: usize,
        importer: &str,
        t: ModuleRef,
        module: Imported<'r>,
        named: Option<&mut NamedSteps<'r>>,
    ) -> Option<Option<&'r str>> {
        let pairs = self.ignoring(c, importer, |p| p.matches(module) || p.names(module));
        let marks = &self.contracts[c].marks;
        pairs.iter().for_each(|&p| marks.excluded.set(p));
        // The taken name is recorded only for a caller that judges named cuts; matching
        // `allow-imports` entry positions are deferred until a cut actually leads to a breach.
        if let Some(named) = named {
            let taken =
                named.matches_name(t, module.taken, || self.naming(c, module).next().is_some());
            (!pairs.is_empty() || taken.is_some()).then_some(taken)
        } else {
            (!pairs.is_empty() || self.naming(c, module).next().is_some()).then_some(None)
        }
    }

    /// The places of the `allow-imports` entries of contract `c` naming the name that the
    /// import of `module` takes.
    fn naming(&self, c: usize, module: Imported<'_>) -> impl Iterator<Item = usize> {
        (self.contracts[c].allowed.patterns.iter().enumerate())
            .filter(move |(_, p)| p.names(module))
            .map(|(position, _)| position)
    }

    /// Whether contract `c` names the name that the import of `module` takes, as an allowed
    /// import or as an accepted one of `importer`: the import is the contract's own, whatever
    /// it takes the module to be (a submodule or a name of it). The entries naming it are
    /// marked.
    fn names_taken(&self, c: usize, importer: &str, module: Imported<'_>) -> bool {
        let contract = &self.contracts[c];
        let pairs = self.ignoring(c, importer, |p| p.names(module));
        let mut named = !pairs.is_empty();
        for position in self.naming(c, module) {
            contract.marks.allowed.set(position);
            named = true;
        }
        pairs.iter().for_each(|&p| contract.marks.excluded.set(p));
        named
    }

    /// Whether an import of `module` would break contract `c` if it allowed and accepted none
    /// ([`Self::judge`] with its allowing keys empty, where the contract judges whether it allows
    /// the module).
    fn breaks_without_allowances(
        &self,
        c: usize,
        module: Imported<'_>,
        matched: &[Matched],
        absolute: bool,
    ) -> bool {
        if first_matched(matched, c, Side::Relative).is_some() {
            return absolute;
        }
        let forbidden = &self.contracts[c].forbidden;
        let indexed = first_matched(matched, c, Side::Forbidden);
        !forbidden.is_set() || forbidden.first_matching(module, indexed).is_some()
    }

    /// Why an import of `module` written in `importer` breaks contract `c`, unless it accepts
    /// it. `absolute`: the judged importer names the module by its full name, which a module of
    /// `relative-imports` must not be. `loading`: whether the contract allows the module is
    /// judged here (a walk judges it where it reaches the module, and here only the forbidden
    /// names the site takes of it).
    fn judge(
        &self,
        c: usize,
        importer: &str,
        module: Imported<'_>,
        absolute: bool,
        loading: bool,
    ) -> Option<Breach> {
        // A pair accepts the import by the module, or by the name it takes, as a pattern reads
        // both ways ([`ImportPattern::names`]).
        let pairs = self.ignoring(c, importer, |p| p.matches(module) || p.names(module));
        let matched = self.matched(module.name);
        if !pairs.is_empty() {
            let marks = &self.contracts[c].marks;
            // Each entry clearing an import the contract breaks with its allowing keys empty is
            // used: the pairs accepting it and the `allow-imports` entries allowing it, a name
            // entry too. A walk marks the pair of each step it cuts ([`Self::cuts`]), so a site
            // judged for the names it takes (`!loading`) has its pair marked already, and its
            // entries allowing a forbidden name it takes are marked here, as at a statement.
            if loading {
                if (marks.excluded.is_on() || marks.allowed.is_on())
                    && self.breaks_without_allowances(c, module, &matched, absolute)
                {
                    pairs.iter().for_each(|&p| marks.excluded.set(p));
                    self.allows(c, module, &matched);
                }
            } else if marks.allowed.is_on()
                && (self.contracts[c].forbidden.patterns.iter()).any(|p| p.names(module))
            {
                self.allows(c, module, &matched);
            }
            return None;
        }
        if let Some(position) = first_matched(&matched, c, Side::Relative) {
            return absolute.then_some(Breach {
                why: Why::Absolute,
                entry: Some(("relative-imports", position)),
            });
        }
        if loading {
            self.violates(c, module, &matched)
        } else {
            self.forbids_taken(c, module, &matched)
        }
    }

    /// Every reason for which importing some module whose name starts with `head` may break
    /// contract `c`, the importer naming it by its full name when `absolute` ([`Self::judge`]):
    /// a name of `relative-imports` written in full, and a module the contract does not allow.
    /// Empty when no such import can.
    fn may_break_under(
        &self,
        c: usize,
        head: &str,
        absolute: bool,
        by: Option<Importer<'_>>,
    ) -> Vec<Why> {
        let contract = &self.contracts[c];
        let (allowed, forbidden, relative) =
            (&contract.allowed, &contract.forbidden, &contract.relative);
        let spelled = absolute && (relative.patterns.iter()).any(|p| p.may_match_under(head));
        let covering: Vec<usize> = (allowed.patterns.iter().enumerate())
            .filter(|(_, p)| p.matches_all_under(head))
            .map(|(position, _)| position)
            .collect();
        let loaded = if !contract.lists_allowed() && !forbidden.is_set() {
            Some(Why::AllowsNone)
        } else if relative.patterns.iter().any(|p| p.matches_all_under(head)) {
            None
        } else if !covering.is_empty() {
            // An open import is reported only with `unresolved = "report"`.
            let may_break = !forbidden.is_set()
                || (forbidden.patterns.iter()).any(|p| !p.exempts(by) && p.may_match_under(head));
            if contract.report_unresolved && may_break {
                covering.iter().for_each(|&p| contract.marks.allowed.set(p));
            }
            None
        } else if !forbidden.is_set() {
            Some(Why::NotAllowed)
        } else {
            (forbidden.patterns.iter())
                .any(|p| !p.exempts(by) && p.may_match_under(head))
                .then_some(Why::Forbidden)
        };
        spelled
            .then_some(Why::Absolute)
            .into_iter()
            .chain(loaded)
            .collect()
    }
}

/// What a contract says about one import site.
enum Verdict {
    Fine,
    /// The site imports these modules (several for a by-name import of one of them), each
    /// breaking the contract for its reason; `Some(cause)` keeps the report heuristic with that
    /// open-premise cause (ambiguous package-only breach or ambiguous dynamic spelling).
    Breaks(
        Vec<(String, Breach)>,
        Option<&'static crate::premises::OpenCause>,
    ),
    /// The site may import a module that breaks the contract, for one of these reasons.
    Open(OpenImport, Vec<Why>),
}

/// One answer of a part of a by-name import: whether the module it names breaks the contract.
enum Part {
    Breaks(String, Breach),
    Fine,
    /// It may break the contract, for one of these reasons.
    Open(Vec<Why>),
}

/// The step of a walk into a module: from the module and site importing it, which loads the
/// module itself or, first, its parent package.
#[derive(Debug, Clone, Copy)]
struct Hop {
    from: u32,
    site: usize,
    parent: bool,
}

/// The hops of the chain a walk found from its importer to a module, each with the module it
/// enters.
type HopsTo<'h> = dyn Fn(ModuleRef) -> Vec<(Hop, ModuleRef)> + 'h;

/// What a walk from an importer does with the imports it reached ([`Run::walk`]).
#[derive(Clone, Copy)]
enum Findings<'b> {
    /// Nothing: the importer is not checked.
    Skipped,
    /// They are reported, and the searches for the import their chains go through spend the
    /// budget.
    Reported(&'b Budget),
}

/// The project modules holding a module that a contract judges as an importer
/// ([`ImportGraph::holds`]), each with the number of importers it holds, and that number of
/// importers.
struct Holders(FxHashMap<u32, usize>, usize);

impl Holders {
    fn of_any(&self, k: ModuleRef) -> bool {
        k.project().is_some_and(|k| self.0.contains_key(&k))
    }

    fn of_every(&self, k: ModuleRef) -> bool {
        k.project().is_some_and(|k| self.0.get(&k) == Some(&self.1))
    }
}

/// A related location of a report: a step of its chain, into the module it names, or the site
/// at the end of the chain whose module heki cannot name.
#[derive(Debug, Clone)]
enum Related<'s> {
    Hop(Hop, ModuleRef),
    /// A site of a module, and what it may import.
    Site(u32, &'s ImportSite, String),
}

/// The reports of one check: the contracts, the graph, and the diagnostics they make.
struct Run<'r, 'c, 'g> {
    cx: &'r CheckContext<'c>,
    contracts: &'r ImportContracts<'r>,
    graph: &'r ImportGraph<'g>,
    out: &'r mut Vec<Diagnostic>,
}

/// The rules without a contract that always read the import graph of the whole project.
pub(crate) const GRAPH_RULES: [&str; 4] = ["IMP101", "IMP102", "IMP104", "IMP302"];

/// The targets of the whole project's imports, with what resolving them read of the
/// declarations in a kept state ([`crate::ProjectShared`]).
pub(crate) type KeptTargets = (ImportTargets, Arc<DeclKeys>);

/// The import graph of the whole project, its targets resolved once per state of the index and
/// the declarations ([`crate::ProjectShared`]): a check reads no declarations for it, and the
/// language server compares the targets instead.
pub(crate) fn project_graph<'a>(cx: &CheckContext<'a>) -> ImportGraph<'a> {
    ImportGraph::with_targets(cx.index.files.values(), &import_targets(cx).0)
}

/// By module id of `graph`, whether the module is package code.
pub(crate) fn package_modules(cx: &CheckContext<'_>, graph: &ImportGraph<'_>) -> Vec<bool> {
    (0..graph.module_count())
        .map(|m| {
            let name = graph.name(ModuleRef::Project(m));
            cx.code_kind(graph.path(m), name) == CodeKind::Package
        })
        .collect()
}

/// Whether code of the package (`packaged`, [`package_modules`], or for `IMP102` in an
/// application the modules whose names the project's imports fix), or of a project module it
/// may import, may load modules in ways `graph` does not follow, or switch its imports to lazy
/// ones: premise "No dynamic loading" open. Past the budget of the walk, it may.
pub(crate) fn package_loads_dynamically(graph: &ImportGraph<'_>, packaged: &[bool]) -> bool {
    let package = (0..graph.module_count()).filter(|&m| packaged[m as usize]);
    let budget = graph.budget("import_dynamic_loading");
    (graph.may_load_dynamically(package, &budget)).open_means(true)
}

/// Every name under which some module of the project may put a module the project has no file of
/// ([`heki_effect::imports::ModuleImports::modules_placed`]), whatever loads it: where none of
/// them may be a gone module, [`modules_placed`] need not walk the import graph.
pub(crate) fn placed_anywhere<'a>(cx: &CheckContext<'a>) -> &'a BTreeSet<Named> {
    (cx.shared_tables().placed_anywhere).get_or_init(|| {
        let facts = cx.index.files.values().filter_map(|f| f.imports());
        facts.flat_map(|i| &i.modules_placed).cloned().collect()
    })
}

/// The names under which code that importing a module below the package `package` runs before
/// Python looks for the module, that of `package` and of the packages above it, may put a module
/// the project has no file of ([`ImportGraph::modules_placed`]). Open past the budget of the
/// walk over `graph` ([`project_graph`]).
pub(crate) fn modules_placed(
    cx: &CheckContext<'_>,
    graph: &ImportGraph<'_>,
    package: &str,
) -> Answer<BTreeSet<Named>> {
    let above = package.match_indices('.').map(|(dot, _)| &package[..dot]);
    let packages: Vec<u32> = (above.chain([package]))
        .filter_map(|p| graph.module(p))
        .collect();
    let packaged = |m: u32| {
        let name = graph.name(ModuleRef::Project(m));
        cx.code_kind(graph.path(m), name) == CodeKind::Package
    };
    let budget = graph.budget("import_modules_placed");
    (graph.modules_placed(packages, packaged, &budget))
        .map(|names| names.into_iter().cloned().collect())
}

fn import_targets<'a>(cx: &CheckContext<'a>) -> &'a KeptTargets {
    (cx.shared_tables().import_targets)
        .get()
        .expect("the targets are resolved before a rule over the import graph runs")
}

/// Resolve the targets of the whole project's imports before the rules run when a rule over
/// its graph will take them ([`crate::ProjectShared`]): no check then reads what resolving them
/// reads. `kept`: the checks of the state record what they read, and an `import-boundaries`
/// contract walking imports takes what resolving them read as the check's own.
pub(crate) fn prepare_import_targets(
    cx: &CheckContext<'_>,
    snapshot: Option<&SummarySnapshot>,
    kept: bool,
) {
    if GRAPH_RULES.iter().any(|code| cx.selection.is_enabled(code))
        || crate::snapshot::compares_interface(cx.selection, snapshot)
        || walks_imports(cx.config, cx.selection)
    {
        (cx.shared_tables().import_targets).get_or_init(|| {
            crate::recorded(cx.decls, kept, || {
                ImportGraph::build(cx.index.files.values(), cx.decls).targets()
            })
        });
    }
}

/// `IMP201` and `IMP202`: the imports of the modules each `import-boundaries` contract judges that
/// it does not allow, and, with `unresolved = "report"`, the imports whose module heki cannot
/// name that it may not allow.
pub(crate) fn imp201_imp202(
    cx: &CheckContext<'_>,
    out: &mut Vec<Diagnostic>,
) -> Result<(), RuleConfigError> {
    if !judges_imports(cx.config, cx.selection) {
        return Ok(());
    }
    let contracts = ImportContracts::new(
        &cx.config.import_boundaries,
        cx.allowance_uses,
        Some(cx.decls),
    )?;
    let walks = (contracts.contracts.iter()).any(|c| c.reach != Reach::Statement);
    let checked: FxHashSet<&str> = (cx.units.iter())
        .map(|u| u.input.module_name.as_str())
        .collect();
    // A walk reads the imports of every module it reaches, resolved once per state: what
    // resolving them read is the check's own. The statements of a check read only those of the
    // checked modules.
    let graph = if walks {
        let (targets, reads) = import_targets(cx);
        ReadLog::replay(cx.decls, Arc::clone(reads));
        ImportGraph::with_targets(cx.index.files.values(), targets)
    } else {
        ImportGraph::resolving(cx.index.files.values(), cx.decls, |m| checked.contains(m))
    };
    // The checked modules, ascending: a module several files define is checked in its owner.
    let mut ids: Vec<u32> = (cx.units.iter())
        .filter_map(|u| {
            let m = graph.module(&u.input.module_name)?;
            (graph.path(m) == u.input.path.as_path()).then_some(m)
        })
        .collect();
    ids.sort_unstable();
    let Some(&last) = ids.last() else {
        return Ok(());
    };
    // The contracts with their allowing keys empty, for the entries judged by a probe of their
    // own: the importer patterns of `exclude`, and the `allow-imports` entries naming the steps
    // a walk stops.
    let probes = (contracts.contracts.iter().enumerate()).any(|(k, c)| {
        (c.marks.excluded.is_on() && contracts.exempts_importers(k))
            || (c.reach != Reach::Statement && c.marks.allowed.is_on())
    });
    let bare_rules = without_allowances(&cx.config.import_boundaries);
    let bare = (probes)
        .then(|| ImportContracts::new(&bare_rules, None, Some(cx.decls)))
        .transpose()?;
    let mut run = Run {
        cx,
        contracts: &contracts,
        graph: &graph,
        out,
    };
    for &m in &ids {
        let _judging = Judging::file(graph.path(m));
        for c in contracts.judging(graph.name(ModuleRef::Project(m))) {
            if contracts.contracts[c].reach == Reach::Statement {
                run.statements(c, m);
            }
            if contracts.contracts[c].module_reads {
                run.module_reads(c, m);
            }
        }
    }
    let Run { out, .. } = run;
    // The walks that report judge alike whether or not a contract marks the allowances it uses:
    // the marks come from walks of their own, each importer's from its own walk.
    let marking = (contracts.contracts.iter().enumerate()).any(|(k, c)| {
        c.reach != Reach::Statement && (c.marks.allowed.is_on() || contracts.judges_pairs(k))
    });
    let unmarked = (marking)
        .then(|| ImportContracts::new(&cx.config.import_boundaries, None, Some(cx.decls)))
        .transpose()?;
    let mut reporting = Run {
        cx,
        contracts: unmarked.as_ref().unwrap_or(&contracts),
        graph: &graph,
        out,
    };
    for (c, contract) in contracts.contracts.iter().enumerate() {
        if contract.reach == Reach::Statement
            || !ids.iter().any(|&m| {
                contracts
                    .judging(graph.name(ModuleRef::Project(m)))
                    .contains(&c)
            })
        {
            continue;
        }
        if contract.marks.allowed.is_on() || contracts.judges_pairs(c) {
            let probe = bare
                .as_ref()
                .or(unmarked.as_ref())
                .expect("marking builds unmarked contracts");
            mark_walked_allowances(cx, (&contracts, probe, bare.as_ref()), &graph, c, &ids);
        }
        reporting.judge_walks(c, last + 1, &|m| ids.binary_search(&m).is_ok(), true);
    }
    if let Some(bare) = &bare {
        mark_exempt_importers(cx, &contracts, bare, &graph, &ids);
    }
    Ok(())
}

/// Mark the importer patterns of the `exclude` of each contract that judges its allowances whose
/// checked importers the contract would report something of with its allowing keys empty
/// (`bare`): each is judged by that contract once, with the same statements, walk, and module
/// reads, its reports dropped.
fn mark_exempt_importers(
    cx: &CheckContext<'_>,
    contracts: &ImportContracts<'_>,
    bare: &ImportContracts<'_>,
    graph: &ImportGraph<'_>,
    ids: &[u32],
) {
    let probed = (contracts.contracts.iter().enumerate())
        .filter(|&(c, contract)| contract.marks.excluded.is_on() && contracts.exempts_importers(c))
        .map(|(c, _)| c);
    let mut dropped = Vec::new();
    for c in probed {
        let marks = &contracts.contracts[c].marks.excluded;
        let budget = graph.budget("import_boundaries");
        for &m in ids {
            let _judging = Judging::file(graph.path(m));
            let importer = graph.name(ModuleRef::Project(m));
            let exempting: Vec<usize> = (contracts.exempting(importer))
                .filter(|&(k, _)| k == c)
                .map(|(_, position)| position)
                .collect();
            if exempting.is_empty() || !contracts.importing(importer).contains(&c) {
                continue;
            }
            dropped.clear();
            let mut run = Run {
                cx,
                contracts: bare,
                graph,
                out: &mut dropped,
            };
            let judged = match bare.contracts[c].reach {
                Reach::Statement => {
                    run.statements(c, m);
                    true
                }
                _ => {
                    let cut_budget = graph.budget("import_cuts");
                    run.walk(c, m, &budget, Findings::Reported(&cut_budget))
                }
            };
            if bare.contracts[c].module_reads {
                run.module_reads(c, m);
            }
            if !judged || !dropped.is_empty() {
                exempting.iter().for_each(|&p| marks.set(p));
            }
        }
    }
}

impl<'r, 'g> Run<'r, '_, 'g> {
    /// The sites of module `m` that contract `c` counts, with unproved package `__getattr__`
    /// hooks kept open ([`ImportGraph::strict_target`]).
    fn counted(
        &self,
        c: usize,
        m: u32,
    ) -> Vec<(usize, &'g ImportSite, std::borrow::Cow<'r, Target>)> {
        let contract = &self.contracts.contracts[c];
        let graph: &'r ImportGraph<'g> = self.graph;
        (graph.sites(m).into_iter().flatten().enumerate())
            .filter(|(_, (site, _))| contract.counts(site.timing))
            .map(|(j, (site, target))| (j, *site, graph.strict_target(m, j, target)))
            .collect()
    }

    /// The indexed module `m` as the importer of its own imports, using its indexed test-module
    /// status so single-file and cached rechecks classify unchecked modules identically.
    fn importer(&self, m: u32) -> Importer<'r> {
        let graph: &'r ImportGraph<'g> = self.graph;
        Importer {
            name: graph.name(ModuleRef::Project(m)),
            test: self
                .cx
                .index
                .files
                .get(graph.path(m))
                .is_some_and(|f| f.decls.test_module),
        }
    }

    /// Contract `c` on the statements of module `m`: each import site it counts.
    fn statements(&mut self, c: usize, m: u32) {
        for (j, site, target) in self.counted(c, m) {
            let mut verdict = self.verdict(c, m, site, &target, true, false);
            if self.graph.hook_before(m, j)
                && let Verdict::Breaks(_, open @ None) = &mut verdict
            {
                *open = Some(&crate::premises::AMBIGUOUS_PACKAGE_OR_SUBMODULE);
            }
            self.emit(c, m, (site, &target), &[], verdict, None);
        }
    }

    /// Contract `c` on the modules that module `m` reaches by value (`module-reads`,
    /// `heki_effect::AccessKind::ModuleRead`): each read is judged as an import of its module
    /// that names no module by its spelling, so a module of `relative-imports` is allowed. A
    /// read loads nothing, so a `reach` contract judges it in its importer alone, counted by the
    /// timing an import there would have (`type-checking`, `reach = "import-time"`). Its report's
    /// target is the module, as an import's is: an import and a read of one module in one
    /// function share one baseline entry.
    fn module_reads(&mut self, c: usize, m: u32) {
        let (contracts, graph) = (self.contracts, self.graph);
        let contract = &contracts.contracts[c];
        let importer = graph.name(ModuleRef::Project(m));
        let path = graph.path(m);
        let file = self.cx.index.files.get(path);
        let mut reads: Vec<(&str, &heki_effect::ExternalAccess, Timing)> =
            (file.into_iter().flat_map(|f| &f.external_accesses))
                .filter(|(key, _)| key.module == importer)
                .flat_map(|(key, accesses)| {
                    accesses.iter().filter_map(|a| match a.kind {
                        AccessKind::ModuleRead(timing) => Some((key.qualname.as_str(), a, timing)),
                        _ => None,
                    })
                })
                .collect();
        reads.sort_by(|a, b| {
            (a.1.span.start, a.0, &a.1.name).cmp(&(b.1.span.start, b.0, &b.1.name))
        });
        let unit = (self.cx.unit(path)).expect("reports are of checked modules");
        for (qualname, read, timing) in reads {
            if !contract.counts(Answer::Known(timing)) {
                continue;
            }
            let module = Imported {
                name: &read.name,
                project: graph.module(&read.name).is_some(),
                taken: None,
                importer: Some(self.importer(m)),
            };
            let Some(breach) = contracts.judge(c, importer, module, false, true) else {
                continue;
            };
            let broken = [(read.name.clone(), breach)];
            let how = read.kind.describe();
            let how = match timing {
                Timing::TypeChecking => format!(" {how} under `TYPE_CHECKING`"),
                _ => format!(" {how}"),
            };
            let message = format!(
                "`{qualname}` reads {}",
                contract.breaks_text(&broken, importer, &how)
            );
            let entries: Vec<ContractEntry> = (breach.entry.into_iter())
                .map(|(list, position)| ContractEntry::new(c, list, position))
                .collect();
            let help = contract.help(&broken, importer);
            if let Some(d) = self.cx.emit(
                self.out,
                "IMP201",
                unit,
                read.span,
                qualname,
                read.name.clone(),
                message,
                help,
                &[],
            ) {
                d.contracts = contract_places([c]);
                d.contract_entries = entries;
                d.reached = reached_modules([read.name.clone()]);
                if read.open {
                    d.certainty = Certainty::Heuristic;
                    if self.cx.open_premises {
                        d.open_records.push(OpenRecord::from(
                            crate::premises::AMBIGUOUS_MODULE_READ.open_at(None, None),
                        ));
                    }
                }
            }
        }
    }

    /// What contract `c` says about the import `site` of module `m` makes of `target`. `own`: `m`
    /// is the judged importer, so how the site names each module is judged too. `walked`: the
    /// walk of a `reach` contract judges whether the contract allows the module a site certainly
    /// loads where it reaches it, so only the rest of the target is judged for that here.
    fn verdict(
        &self,
        c: usize,
        m: u32,
        site: &ImportSite,
        target: &Target,
        own: bool,
        walked: bool,
    ) -> Verdict {
        let (contracts, graph) = (self.contracts, self.graph);
        let contract = &contracts.contracts[c];
        let importer = graph.name(ModuleRef::Project(m));
        // Whether the judged importer names module `i` of the site by its full name.
        let absolute = |i: usize| own && !site.spelling.relative(i);
        let judge = |module: Imported<'_>, i: usize, loading: bool| {
            contracts.judge(c, importer, module, absolute(i), loading)
        };
        let by = own.then(|| self.importer(m));
        let one = |module: ModuleRef, i: usize, loading: bool| {
            judge(Imported::of(graph, module).at(site).by(by), i, loading)
        };
        match target {
            Target::Module(module) => match one(*module, 0, !walked) {
                Some(why) => {
                    let open =
                        (why.why == Why::Absolute && own && site.spelling.may_be_relative(0))
                            .then_some(&crate::premises::AMBIGUOUS_SPELLING);
                    Verdict::Breaks(vec![(graph.name(*module).to_owned(), why)], open)
                }
                None => Verdict::Fine,
            },
            Target::PackageOrSubmodule { package, submodule } => {
                // The name the import takes may be the submodule, which a forbidden name does not
                // name: that break alone is open, not exact.
                let mut whys = Vec::new();
                let mut pkg_breach = None;
                if let Some(breach) = one(*package, 0, !walked) {
                    if judge(Imported::of(graph, *package).by(by), 0, !walked).is_some() {
                        pkg_breach = Some(breach);
                    } else {
                        whys.push(breach.why);
                    }
                }
                let imported = Imported {
                    name: submodule,
                    project: matches!(package, ModuleRef::Project(_)),
                    taken: None,
                    importer: by,
                };
                let submodule_breach = judge(imported, 0, true);
                if let Some(breach) = pkg_breach {
                    // Only exact when both alternatives break for the same reason, or on a
                    // `reach` walk for a load breach (not a spelling breach) since `package`
                    // loads either way.
                    let open = if (walked && breach.why != Why::Absolute)
                        || submodule_breach.is_some_and(|sb| sb.why == breach.why)
                    {
                        None
                    } else {
                        Some(&crate::premises::AMBIGUOUS_PACKAGE_OR_SUBMODULE)
                    };
                    return Verdict::Breaks(vec![(graph.name(*package).to_owned(), breach)], open);
                }
                // Judging a package the contract accepts or allows marks every entry clearing it,
                // a name entry too. The submodule is asked again with the allowing keys empty, as
                // an allowed module pattern may have accepted it.
                let unallowed = !whys.is_empty()
                    || contracts.breaks_without_allowances(
                        c,
                        imported,
                        &contracts.matched(submodule),
                        absolute(0),
                    );
                if !unallowed {
                    return Verdict::Fine;
                }
                // A name the contract names is allowed whether it is a submodule or not. It is
                // asked only here, where the import breaks the contract with its allowing keys
                // empty, so an entry naming an import that breaks nothing is not marked as used.
                if contracts.names_taken(c, importer, Imported::of(graph, *package).at(site)) {
                    return Verdict::Fine;
                }
                if let Some(Breach { why, .. }) = submodule_breach
                    && !whys.contains(&why)
                {
                    whys.push(why);
                }
                if whys.is_empty() {
                    return Verdict::Fine;
                }
                Verdict::Open(
                    OpenImport::Submodule {
                        package: graph.name(*package).to_owned(),
                        submodule: submodule.clone(),
                    },
                    whys,
                )
            }
            Target::AnyOf(targets) => {
                let parts: Vec<Part> = (targets.iter().enumerate())
                    .map(|(i, t)| match t {
                        Target::Module(module) => match one(*module, i, true) {
                            Some(why) => Part::Breaks(graph.name(*module).to_owned(), why),
                            None => Part::Fine,
                        },
                        Target::Missing(_) => Part::Fine,
                        Target::Under(head) => {
                            let whys = contracts.may_break_under(c, head, absolute(i), by);
                            if whys.is_empty() {
                                Part::Fine
                            } else {
                                Part::Open(whys)
                            }
                        }
                        _ => contract
                            .open_why(by)
                            .map_or(Part::Fine, |why| Part::Open(vec![why])),
                    })
                    .collect();
                let broken: Vec<(String, Breach)> = (parts.iter())
                    .filter_map(|p| match p {
                        Part::Breaks(name, breach) => Some((name.clone(), *breach)),
                        _ => None,
                    })
                    .collect();
                if !broken.is_empty() && broken.len() == parts.len() {
                    let ambiguous_spelling = parts.iter().enumerate().any(|(i, p)| {
                        matches!(p, Part::Breaks(_, b) if b.why == Why::Absolute)
                            && own
                            && site.spelling.may_be_relative(i)
                    });
                    let open = ambiguous_spelling.then_some(&crate::premises::AMBIGUOUS_SPELLING);
                    return Verdict::Breaks(broken, open);
                }
                // Each reason once, in the order of the parts giving it.
                let mut whys: Vec<Why> = Vec::new();
                for part in &parts {
                    let given = match part {
                        Part::Breaks(_, breach) => std::slice::from_ref(&breach.why),
                        Part::Open(whys) => whys.as_slice(),
                        Part::Fine => &[],
                    };
                    for why in given {
                        if !whys.contains(why) {
                            whys.push(*why);
                        }
                    }
                }
                if whys.is_empty() {
                    return Verdict::Fine;
                }
                let names = (targets.iter())
                    .map(|t| match t {
                        Target::Under(head) => format!("{head}*"),
                        Target::Missing(name) => name.clone(),
                        t => t
                            .certain()
                            .map_or_else(|| "*".to_owned(), |m| graph.name(m).to_owned()),
                    })
                    .collect();
                Verdict::Open(OpenImport::AnyOf(names), whys)
            }
            Target::Under(head) => {
                let whys = contracts.may_break_under(c, head, absolute(0), by);
                if whys.is_empty() {
                    return Verdict::Fine;
                }
                Verdict::Open(OpenImport::Under(head.clone()), whys)
            }
            // A by-name import takes no name, so a forbidden name never breaks; the rest of the
            // contract (a module of `relative-imports` written in full) may.
            Target::Open if site.form.is_by_name() && contract.forbidden.only_names() => {
                let whys = contracts.may_break_under(c, "", absolute(0), by);
                if whys.is_empty() {
                    return Verdict::Fine;
                }
                Verdict::Open(OpenImport::Unknown, whys)
            }
            Target::Open if site.form == ImportForm::MaybeByName => {
                contract.open_why(by).map_or(Verdict::Fine, |why| {
                    Verdict::Open(OpenImport::MaybeByName, vec![why])
                })
            }
            Target::Open => contract.open_why(by).map_or(Verdict::Fine, |why| {
                Verdict::Open(OpenImport::Unknown, vec![why])
            }),
            // A relative import climbing past its top-level package names no module and raises.
            Target::Missing(name) if name.is_empty() => {
                contract.open_why(by).map_or(Verdict::Fine, |why| {
                    Verdict::Open(OpenImport::BeyondTop, vec![why])
                })
            }
            Target::Missing(_) => Verdict::Fine,
        }
    }

    /// The walks of the `reach` contract `c` from its importers before the module `end`, in the
    /// order of the modules, each reported when `checked` holds its importer. They share one
    /// budget, as `heki check` and the language server both ask them: a walk after the last
    /// checked module changes no answer before it. Past the budget, the importers left are not
    /// judged: they are given back, after the importers judged.
    fn judge_walks(
        &mut self,
        c: usize,
        end: u32,
        checked: &dyn Fn(u32) -> bool,
        need_cuts: bool,
    ) -> (Vec<u32>, Vec<u32>) {
        let graph = self.graph;
        let cut_tables = (need_cuts && self.contracts.contracts[c].reach == Reach::ImportTime)
            .then(|| graph.budget("import_cut_tables"));
        let shared = SharedWalk::of(
            self,
            c,
            &graph.budget("import_reach_tables"),
            cut_tables.as_ref(),
        );
        let budget = graph.budget("import_boundaries");
        let (mut judged, mut left) = (Vec::new(), Vec::new());
        for m in 0..end {
            if !(self.contracts.judging(graph.name(ModuleRef::Project(m)))).contains(&c) {
                continue;
            }
            // One budget for the searches of an importer's reports: past it, a report has the
            // contract's help alone. It is the importer's own, as only its check spends it.
            let cut_budget = checked(m).then(|| graph.budget("import_cuts"));
            let findings = cut_budget
                .as_ref()
                .map_or(Findings::Skipped, Findings::Reported);
            let done = shared.judge(self, c, m, &budget, findings);
            if done {
                judged.push(m);
            } else {
                left.push(m);
            }
        }
        (judged, left)
    }

    /// The walk of contract `c` from the importer `m`: every module a counted import of `m`
    /// leads to through the project's modules, each by a shortest chain, its findings judged as
    /// `findings` says. `false` when the walk ran out of `budget`.
    fn walk(&mut self, c: usize, m: u32, budget: &Budget, findings: Findings<'_>) -> bool {
        let graph = self.graph;
        // The step into each module from the first module listing it: the nearest one.
        let mut into: FxHashMap<ModuleRef, Hop> = FxHashMap::default();
        let mut reached: Vec<ModuleRef> = Vec::new();
        let mut steps = Vec::new();
        let walked = reach_breadth_first::<_, ()>(
            budget,
            [ModuleRef::Project(m)],
            |k, next| {
                steps.clear();
                self.steps(c, k, |w| !graph.holds(w, m), &mut steps, None);
                for &(hop, w) in &steps {
                    into.entry(w).or_insert(hop);
                    next.push(w);
                }
            },
            |k| {
                reached.push(k);
                Visit::Expand
            },
        );
        if walked.is_open() {
            return false;
        }
        if let Findings::Reported(cut_budget) = findings {
            let hops_to = |module: ModuleRef| {
                let mut hops = Vec::new();
                let mut at = module;
                while at != ModuleRef::Project(m) {
                    let hop = into[&at];
                    hops.push((hop, at));
                    at = ModuleRef::Project(hop.from);
                }
                hops.reverse();
                hops
            };
            let listed_by_m = |module: ModuleRef| into[&module].from == m;
            self.report_reached(c, m, &reached, (&listed_by_m, &hops_to), cut_budget, None);
        }
        true
    }

    /// Report what the walk of contract `c` from the importer `m` reached: `reached` in the order
    /// of their distance from `m`, `m` first, with whether `m` itself lists a module (a step
    /// whose import is the importer's own) and the hops from `m` to a module, each with the
    /// module it enters. Each module the contract does not allow is reported at the site of `m`
    /// that starts the chain to it, and each site the walk judges where it ends.
    fn report_reached(
        &mut self,
        c: usize,
        m: u32,
        reached: &[ModuleRef],
        (listed_by_m, hops_to): (&dyn Fn(ModuleRef) -> bool, &HopsTo<'_>),
        cut_budget: &Budget,
        shared: Option<&SharedWalk>,
    ) {
        let (contracts, graph) = (self.contracts, self.graph);
        let contract = &contracts.contracts[c];
        let chain_of = |hops: &[(Hop, ModuleRef)]| -> Vec<Related<'_>> {
            (hops.iter())
                .map(|&(hop, at)| Related::Hop(hop, at))
                .collect()
        };
        let chain_to = |module: ModuleRef| chain_of(&hops_to(module));
        // A chain starts at a site of the importer.
        let first_site = |chain: &[Related<'_>]| match chain.first() {
            Some(Related::Hop(hop, _)) => graph.sites(m).map(|s| {
                (
                    s[hop.site].0,
                    graph.strict_target(m, hop.site, &s[hop.site].1),
                )
            }),
            _ => None,
        };
        let chain_hook_before = |hops: &[(Hop, ModuleRef)]| {
            let cut_pkg = |h: Hop, to| {
                let from = graph.name(ModuleRef::Project(h.from));
                contracts
                    .cuts(c, from, to, Imported::of(graph, to), None)
                    .is_some()
            };
            hops.iter()
                .any(|&(h, to)| graph.hook_before(h.from, h.site) && (!h.parent || cut_pkg(h, to)))
                .then_some(&crate::premises::AMBIGUOUS_PACKAGE_OR_SUBMODULE)
        };
        let importer = self.importer(m);
        for &module in &reached[1..] {
            // A group naming an import judges only the importer's own: the first step.
            let own = listed_by_m(module).then_some(importer);
            let imported = Imported::of(graph, module).by(own);
            // Only whether the contract allows the module: how the importer's own imports name
            // it is judged at its sites below, and the other steps are not the importer's.
            let Some(breach) = contracts.violates(c, imported, &contracts.matched(imported.name))
            else {
                continue;
            };
            let hops = hops_to(module);
            let chain = chain_of(&hops);
            let (first_s, first_t) =
                first_site(&chain).expect("a module reached has a chain to it");
            let cut = match shared.and_then(|s| s.cut_for(self, c, m, module, &hops)) {
                Some(found) => found,
                None => self.cut(c, m, imported.name, &hops, cut_budget),
            };
            let verdict = Verdict::Breaks(
                vec![(imported.name.to_owned(), breach)],
                chain_hook_before(&hops),
            );
            self.emit(c, m, (first_s, &first_t), &chain[1..], verdict, cut);
        }
        // The sites whose module a walk cannot take: judged where the chain to them ends. The
        // importer's own sites are judged also for how they name the modules they import.
        for &module in reached {
            let ModuleRef::Project(r) = module else {
                continue;
            };
            let own = r == m;
            let reached_before_hook = !own && chain_hook_before(&hops_to(module)).is_some();
            for (j, site, target) in self.counted(c, r) {
                // A module a step imports is judged where the walk reaches it, unless the
                // contract forbids names: only the site says which name it takes.
                if matches!(target.as_ref(), Target::Module(_))
                    && !own
                    && !contract.forbidden.names()
                {
                    continue;
                }
                let mut verdict = self.verdict(c, r, site, &target, own, true);
                if (reached_before_hook || self.graph.hook_before(r, j))
                    && let Verdict::Breaks(_, open @ None) = &mut verdict
                {
                    *open = Some(&crate::premises::AMBIGUOUS_PACKAGE_OR_SUBMODULE);
                }
                // A step names the name it takes of a module, as the importer's own sites do.
                if let Verdict::Breaks(broken, _) = &mut verdict
                    && !own
                    && let [(module, _)] = &mut broken[..]
                    && let Some(taken) = taken_name(site, module)
                {
                    *module = format!("{module}.{taken}");
                }
                let what = match &verdict {
                    Verdict::Breaks(broken, _) => {
                        let names: Vec<String> = broken.iter().map(|(n, _)| n.clone()).collect();
                        quoted(&names, "or")
                    }
                    Verdict::Open(import, _) => import.text(),
                    Verdict::Fine => continue,
                };
                let mut chain = chain_to(module);
                match first_site(&chain) {
                    Some((first_s, first_t)) => {
                        chain.push(Related::Site(r, site, what));
                        self.emit(c, m, (first_s, &first_t), &chain[1..], verdict, None);
                    }
                    None => self.emit(c, m, (site, &target), &[], verdict, None),
                }
            }
        }
    }

    /// The holders of the modules that contract `c` judges as importers.
    fn holders(&self, c: usize) -> Holders {
        let graph = self.graph;
        let mut held = FxHashMap::default();
        let mut importers = 0;
        for m in (0..graph.module_count()).map(ModuleRef::Project) {
            if self.contracts.judging(graph.name(m)).contains(&c) {
                importers += 1;
                for h in graph.parents(m).into_iter().chain([m]) {
                    *held
                        .entry(h.project().expect("a project module's packages"))
                        .or_default() += 1;
                }
            }
        }
        Holders(held, importers)
    }

    /// Whether contract `c` does not allow the module `k` that a walk reaches, as `by` imports it
    /// (`None` on a step past the judged importer).
    fn disallows(&self, c: usize, k: ModuleRef, by: Option<Importer<'_>>) -> bool {
        let imported = Imported::of(self.graph, k).by(by);
        let matched = self.contracts.matched(imported.name);
        self.contracts.violates(c, imported, &matched).is_some()
    }

    /// Whether a walk of contract `c` reaching the module `k` past the judged importer reports an
    /// import there: of `k` itself, or at a site of `k` that the walk judges ([`Self::walk`]).
    fn breaks_past(&self, c: usize, k: ModuleRef) -> bool {
        let ModuleRef::Project(r) = k else {
            return self.disallows(c, k, None);
        };
        let contract = &self.contracts.contracts[c];
        self.disallows(c, k, None)
            || (self.counted(c, r).into_iter()).any(|(_, site, target)| {
                (contract.forbidden.names() || !matches!(target.as_ref(), Target::Module(_)))
                    && match self.verdict(c, r, site, &target, false, true) {
                        Verdict::Fine => false,
                        Verdict::Breaks(..) => true,
                        Verdict::Open(..) => contract.report_unresolved,
                    }
            })
    }

    /// The steps of a walk of contract `c` out of the module `k`: each module a counted import of
    /// `k` loads anew, after its parent packages, that `enters` takes (the walk from an importer
    /// takes none holding it), with the hop into it. A module outside the project has no steps.
    /// `named` gets the steps that `allow-imports` entries stop by the name their import takes.
    fn steps(
        &self,
        c: usize,
        k: ModuleRef,
        enters: impl Fn(ModuleRef) -> bool,
        out: &mut Vec<(Hop, ModuleRef)>,
        mut named: Option<&mut NamedSteps<'r>>,
    ) {
        let (contracts, graph) = (self.contracts, self.graph);
        let contract = &contracts.contracts[c];
        let ModuleRef::Project(from) = k else {
            return;
        };
        let from_name = graph.name(k);
        for (j, (site, target)) in graph.sites(from).into_iter().flatten().enumerate() {
            let target = graph.strict_target(from, j, target);
            let Some(t) = target.certain().filter(|_| contract.counts(site.timing)) else {
                continue;
            };
            let imported = Imported::of(graph, t).at(site);
            if let Some(taken) = contracts.cuts(c, from_name, t, imported, named.as_deref_mut()) {
                if let Some(named) = named.as_deref_mut()
                    && let Some(taken) = taken
                {
                    named.push(from, t, taken);
                }
                continue;
            }
            if let Target::PackageOrSubmodule { package, submodule } = target.as_ref()
                && contracts.cuts_submodule(c, from_name, *package, submodule)
            {
                continue;
            }
            for w in graph.parents(t).into_iter().chain([t]) {
                if enters(w) {
                    let hop = Hop {
                        from,
                        site: j,
                        parent: w != t,
                    };
                    out.push((hop, w));
                }
            }
        }
    }

    /// The help naming the import on every chain of the walk of contract `c` from the importer
    /// `m` to the module `reached`, `hops` its chain from `m`, when one search within `budget`
    /// finds it ([`path_cuts`]): the last such import, nearest the module. Only a contract with
    /// `reach = "import-time"` has one: every other counts the imports in functions and the
    /// lazy ones.
    fn cut(
        &self,
        c: usize,
        m: u32,
        reached: &str,
        hops: &[(Hop, ModuleRef)],
        budget: &Budget,
    ) -> Option<String> {
        if self.contracts.contracts[c].reach != Reach::ImportTime {
            return None;
        }
        let graph = self.graph;
        let steps: Vec<ChainStep<ModuleRef>> = (hops.iter())
            .map(|&(hop, to)| (ModuleRef::Project(hop.from), hop.site, to))
            .collect();
        let cuts = path_cuts(budget, [ModuleRef::Project(m)], &steps, |k, out| {
            let mut listed = Vec::new();
            self.steps(c, k, |w| !graph.holds(w, m), &mut listed, None);
            out.extend(listed.into_iter().map(|(hop, w)| (hop.site, w)));
        })
        .open_means(Vec::new());
        let project = |k: ModuleRef| k.project().expect("a chain steps from project modules");
        let sites: Vec<(u32, usize)> = (cuts.iter().rev())
            .map(|&i| (project(steps[i].0), steps[i].1))
            .collect();
        let reported = (m, steps.first()?.1);
        let chosen = chosen_cut(self.cx, graph, &sites, None, |t| t == Timing::Body)?;
        let importer = graph.name(ModuleRef::Project(m));
        let what = format!("chain of imports from `{importer}` to `{reached}`");
        Some(cut_help(graph, chosen, reported, &what))
    }

    /// Report `verdict` of contract `c` at `site` of the importer `m`, with the rest of the
    /// chain from it as related locations: `IMP201` when the import breaks the contract,
    /// `IMP202` when it may. `cut`: the help naming the import every chain to the module goes
    /// through ([`Self::cut`]), after the contract's note.
    fn emit(
        &mut self,
        c: usize,
        m: u32,
        (site, target): (&ImportSite, &Target),
        chain: &[Related<'_>],
        verdict: Verdict,
        cut: Option<String>,
    ) {
        let contract = &self.contracts.contracts[c];
        let graph = self.graph;
        let importer = graph.name(ModuleRef::Project(m));
        let unit = (self.cx.unit(graph.path(m))).expect("reports are of checked modules");
        let when = when_text(site, Some(importer));
        // A report at the start of a chain names the module the site loads, then what it
        // reaches through it.
        let first = match chain {
            [] => None,
            _ => target.certain().map(|t| graph.name(t)),
        };
        let mut module_key = None;
        // The entry of the first module the report names that an entry breaks the contract by.
        let mut entry = None;
        let mut help = contract.note.map(str::to_owned);
        let mut open_cause = None;
        let (code, (target, reached), message) = match verdict {
            Verdict::Fine => return,
            Verdict::Breaks(mut broken, cause) => {
                open_cause = cause;
                entry = broken.iter().find_map(|(_, breach)| breach.entry);
                // `from m import n` imports the name `n` of `m`: the report names it.
                if let ([(module, _)], None) = (&mut broken[..], first)
                    && let Some(taken) = taken_name(site, module)
                {
                    module_key = Some(module.clone());
                    *module = format!("{module}.{taken}");
                }
                let names: Vec<String> = broken.iter().map(|(n, _)| n.clone()).collect();
                let message = match first {
                    Some(first) if first != names[0] => format!(
                        "`{}` imports `{first}`{when}, and {}",
                        site.qualname,
                        contract.breaks_text(&broken, importer, " through it")
                    ),
                    _ => format!(
                        "`{}` imports {}",
                        site.qualname,
                        contract.breaks_text(&broken, importer, &when)
                    ),
                };
                help = contract.help(&broken, importer);
                ("IMP201", (names.join("|"), reached_modules(names)), message)
            }
            Verdict::Open(import, whys) => {
                if !contract.report_unresolved {
                    return;
                }
                let why = contract.may_break_text(&whys);
                let message = match first {
                    Some(first) => format!(
                        "`{}` imports `{first}`{when}, and through it {}, {why}",
                        site.qualname,
                        import.text()
                    ),
                    None => format!("`{}` imports {}{when}, {why}", site.qualname, import.text()),
                };
                let target = import.target();
                (
                    "IMP202",
                    (target.clone(), reached_modules([target])),
                    message,
                )
            }
        };
        let related: Vec<RelatedLocation> = chain.iter().map(|step| self.related(step)).collect();
        let entries: Vec<ContractEntry> = (entry.into_iter())
            .map(|(list, position)| ContractEntry::new(c, list, position))
            .collect();
        let help = crate::message_then_help(help.as_deref(), cut);
        let (span, qualname) = (site.span, site.qualname.as_str());
        let cx = self.cx;
        if let Some(d) = cx.emit(
            self.out,
            code,
            unit,
            span,
            qualname,
            target,
            message,
            help,
            &[],
        ) {
            d.related = related;
            d.contracts = contract_places([c]);
            d.contract_entries = entries;
            if let Some(cause) = open_cause {
                d.certainty = Certainty::Heuristic;
                if cx.open_premises {
                    d.open_records
                        .push(OpenRecord::from(cause.open_at(None, None)));
                }
            }
            d.key_module = module_key;
            d.reached = reached;
        }
    }

    /// Where a step of a chain is, and what it does.
    fn related(&self, step: &Related<'_>) -> RelatedLocation {
        let graph = self.graph;
        let (from, site, message) = match *step {
            Related::Hop(hop, to) => {
                let (site, message) = hop_text(graph, hop.from, hop.site, to, hop.parent);
                (hop.from, site, message)
            }
            Related::Site(r, site, ref what) => {
                let from = graph.name(ModuleRef::Project(r));
                let message = format!("`{from}` imports {what}{}", when_text(site, None));
                (r, site, message)
            }
        };
        self.cx.related_at(graph.path(from), site.span, message)
    }
}

/// The site `j` of the project module `from` and what its step of an import chain into `to`
/// does, as a related location says it: it imports `to`, or a module whose package `to` is,
/// which it loads first (`parent`).
fn hop_text<'g>(
    graph: &ImportGraph<'g>,
    from: u32,
    j: usize,
    to: ModuleRef,
    parent: bool,
) -> (&'g ImportSite, String) {
    let (site, raw) = &graph.sites(from).expect("a chain steps from sites")[j];
    let target = graph.strict_target(from, j, raw);
    let from = graph.name(ModuleRef::Project(from));
    let when = when_text(site, None);
    let to_name = graph.name(to);
    let message = match target.certain().filter(|_| parent) {
        Some(t) => format!(
            "`{from}` imports `{}`{when}, which loads its package `{to_name}` first",
            graph.name(t)
        ),
        None => format!("`{from}` imports `{to_name}`{when}"),
    };
    (site, message)
}

/// How the import at `site` is made, and when it runs: in the module body of `module` when it
/// is named (`None`: of the module the related location is in). A site of the module body that
/// may not run on every load (on a branch, in a class body) says so.
fn when_text(site: &ImportSite, module: Option<&str>) -> String {
    let by_name = if site.form == ImportForm::ByName {
        " by name"
    } else {
        ""
    };
    let may = if site.unconditional {
        ""
    } else {
        " in code that may run"
    };
    let when = match (site.timing, module) {
        (Answer::Known(Timing::Body), Some(module)) => format!("{may} while `{module}` loads"),
        (Answer::Known(Timing::Body), None) => format!("{may} while it loads"),
        (Answer::Known(Timing::Lazy), _) => " at its first use".to_owned(),
        (Answer::Known(Timing::Function), Some(_)) => " when it runs".to_owned(),
        (Answer::Known(Timing::Function), None) => format!(" in `{}`", site.qualname),
        (Answer::Known(Timing::TypeChecking), _) => " under `TYPE_CHECKING`".to_owned(),
        (Answer::Open, _) => String::new(),
    };
    format!("{by_name}{when}")
}

/// How the import a help names can change so that it no longer runs while its module loads:
/// moved into the functions that use it, or made `lazy` (PEP 810).
#[derive(Debug, Clone, Copy)]
struct CutChanges {
    function: bool,
    lazy: bool,
}

/// The changes of the import `site` that take it out of what a rule counts, `counts` telling
/// whether the rule counts an import of a timing class: moving it into the functions that use
/// it, and, from Python 3.15 where PEP 810 allows the keyword there, making it `lazy`. None for
/// an import that does not run where it is written while its module loads (in a function, under
/// `TYPE_CHECKING`, a lazy import the module body reads), a star import, a call, and an import
/// whose binding code running while the module loads may read
/// ([`ImportSite::read_while_loading`]): moved, the read fails, and made lazy, it loads there.
/// No move for an import whose binding an annotation outside the module's functions names
/// ([`ImportSite::read_by_annotations`]): moved, the annotation leaves it unbound wherever it
/// is evaluated, while made lazy, it loads there.
/// `elsewhere` is the earliest time another module reads the binding
/// ([`ImportGraph::read_elsewhere`]): moved into the functions, the module no longer has the
/// name, so no other module may read it; made lazy, it loads at the first read, so none may
/// while it loads.
fn cut_changes(
    cx: &CheckContext<'_>,
    site: &ImportSite,
    elsewhere: Option<ReadTime>,
    counts: impl Fn(Timing) -> bool,
) -> Option<CutChanges> {
    let moves = site.timing == Answer::Known(Timing::Body)
        && !site.lazy
        && !site.read_while_loading
        && matches!(site.form, ImportForm::Import | ImportForm::From(_));
    let changes = CutChanges {
        function: !counts(Timing::Function) && elsewhere.is_none() && !site.read_by_annotations,
        lazy: !counts(Timing::Lazy)
            && site.lazy_allowed
            && cx.runtime.pep810_lazy_imports
            && elsewhere != Some(ReadTime::Loading),
    };
    (moves && (changes.function || changes.lazy)).then_some(changes)
}

/// Of `cuts`, the sites (module, index) a search verified, the one a help names and how it can
/// change ([`cut_changes`]): `preferred` when it is one that can, else the first that can.
fn chosen_cut(
    cx: &CheckContext<'_>,
    graph: &ImportGraph<'_>,
    cuts: &[(u32, usize)],
    preferred: Option<(u32, usize)>,
    counts: impl Fn(Timing) -> bool,
) -> Option<((u32, usize), CutChanges)> {
    let changes = |&(m, j): &(u32, usize)| {
        let (site, _) = &graph.sites(m).expect("a cut is at a site")[j];
        let elsewhere = (site.binds.as_deref()).and_then(|name| graph.read_elsewhere(m, name));
        cut_changes(cx, site, elsewhere, &counts).map(|c| ((m, j), c))
    };
    (cuts.iter().find(|&&cut| Some(cut) == preferred))
        .and_then(changes)
        .or_else(|| cuts.iter().find_map(changes))
}

/// The help naming the import `cut` of a report: every `what` goes through it, and how to change
/// it. `reported` is the site of the report.
fn cut_help(
    graph: &ImportGraph<'_>,
    ((m, j), changes): ((u32, usize), CutChanges),
    reported: (u32, usize),
    what: &str,
) -> String {
    let (_, raw) = &graph.sites(m).expect("a cut is at a site")[j];
    let target = graph.strict_target(m, j, raw);
    let imported = graph.name(target.certain().expect("a cut's import loads a module"));
    let module = graph.name(ModuleRef::Project(m));
    let (subject, functions) = if (m, j) == reported {
        ("this import".to_owned(), "the functions".to_owned())
    } else {
        (
            format!("the import of `{imported}` in `{module}`"),
            format!("the functions of `{module}`"),
        )
    };
    let change = match (changes.function, changes.lazy) {
        (true, true) => format!("move it into {functions} that use it, or make it `lazy`"),
        (true, false) => format!("move it into {functions} that use it"),
        _ => "make it `lazy`".to_owned(),
    };
    format!("every {what} goes through {subject}: {change}")
}

/// The modules an import report names ([`Diagnostic::reached`]), each one site: the import.
fn reached_modules(names: impl IntoIterator<Item = String>) -> Vec<Reached> {
    let reached = names.into_iter().map(|name| Reached { name, sites: 1 });
    reached.collect()
}

/// Whether `IMP201` or `IMP202` judges the `import-boundaries` contracts of `config`: one is
/// declared, and `selection` runs one of the rules.
pub fn judges_imports(config: &HekiConfig, selection: &RuleSelection) -> bool {
    !config.import_boundaries.is_empty()
        && ["IMP201", "IMP202"]
            .iter()
            .any(|code| selection.is_enabled(code))
}

/// Whether the rules `selection` runs judge an `import-boundaries` contract of `config` walking what
/// its importers import (`reach` other than `"statement"`): its reports change with the imports
/// of every module its walks reach. A contract no selected rule judges is not read, so its
/// patterns are not validated either.
pub fn walks_imports(config: &HekiConfig, selection: &RuleSelection) -> bool {
    judges_imports(config, selection)
        && (config.import_boundaries.iter())
            .any(|r| r.reach.as_deref().is_some_and(|r| r != "statement"))
}

/// The modules among `modules`, each with what it stands for (its file), that an
/// `import-boundaries` contract walking imports judges.
pub fn walking_importers<'m, T>(
    config: &HekiConfig,
    modules: impl IntoIterator<Item = (&'m str, T)>,
) -> Result<Vec<T>, RuleConfigError> {
    // Which modules a contract judges reads no imported name.
    let contracts = ImportContracts::new(&config.import_boundaries, None, None)?;
    let walking = |c: &usize| contracts.contracts[*c].reach != Reach::Statement;
    Ok((modules.into_iter())
        .filter(|(module, _)| contracts.judging(module).iter().any(walking))
        .map(|(_, of)| of)
        .collect())
}
