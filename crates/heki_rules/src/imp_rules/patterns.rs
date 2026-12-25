//! The module patterns of `import-boundaries`: a module or a glob of modules, a group
//! (`<stdlib>`), a name of a module, and an `entry-packages` entry, matched with the import a
//! contract judges.

use crate::{GLOB_CHARACTERS, NamePart, RuleConfigError, has_glob_syntax};
use heki_effect::ProjectDecls;
use heki_effect::imports::{ImportForm, ImportGraph, ImportSite, ModuleRef, Named};
use heki_ir::walk::Answer;

/// The groups a module pattern can name instead of modules. `<private>` names an import, not a
/// module alone: it needs the module's importer ([`Imported::importer`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Group {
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

    pub(super) fn matches(self, module: Imported<'_>) -> bool {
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
    pub(super) fn forbids_only(self) -> bool {
        self == Self::Private
    }
}

/// The importer of a module, as a group naming an import by the module's owner sees it.
#[derive(Debug, Clone, Copy)]
pub(super) struct Importer<'n> {
    pub(super) name: &'n str,
    /// A test module ([`heki_effect::code_kind::is_test_module`]): it reaches into the packages
    /// it tests by design.
    pub(super) test: bool,
}

/// The package owning a module by its first private segment: the package above it
/// (`pkg.model` for `pkg.model._impl` and `pkg.model._impl.base._x`). A segment is private when
/// it starts with an underscore and is no dunder name (`__main__`). `None` for a module with no
/// private segment, and for a top-level private module, which belongs to no package.
pub(crate) fn private_owner(module: &str) -> Option<&str> {
    let mut end = 0;
    for segment in module.split('.') {
        let dunder = segment.len() > 4 && segment.starts_with("__") && segment.ends_with("__");
        if segment.starts_with('_') && !dunder {
            return (end > 0).then(|| &module[..end - 1]);
        }
        end += segment.len() + 1;
    }
    None
}

/// Whether `importer` takes a module of the package `owner` from outside it: from another
/// package of the same top-level package, and not from test code. The test of `<private>`,
/// which names an import by the imported module's owner and gives only the owner.
fn outside_owner(importer: Option<Importer<'_>>, owner: Option<&str>) -> bool {
    let (Some(importer), Some(owner)) = (importer, owner) else {
        return false;
    };
    let top = |name: &'_ str| name.split_once('.').map_or(name, |(top, _)| top).len();
    outside(importer, owner) && importer.name[..top(importer.name)] == owner[..top(owner)]
}

/// Whether `importer` is outside the package `package` and no test module: test code reaches
/// into the packages it tests by design.
fn outside(importer: Importer<'_>, package: &str) -> bool {
    let inside = (importer.name.strip_prefix(package))
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'));
    !importer.test && !inside
}

/// The `entry-packages` entry `part` as it judges the import of `module`: the outermost package
/// strictly above the module that the entry names and the importer is outside of. A module below
/// a package makes it one, so a name with no module below it matches nothing.
pub(super) fn entered_package<'n>(part: &NamePart, module: Imported<'n>) -> Option<&'n str> {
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

/// The package that `text`, a module pattern, names alone by the name Python gives its file:
/// `app.db` of `app.db.__init__`, which leaves the modules below it out as `app.db` does and says
/// that this is meant. `None` for any other pattern, a glob of packages included.
pub(crate) fn own_module(text: &str) -> Option<&str> {
    (text.strip_suffix(".__init__")).filter(|package| !package.contains(['*', '?', '[']))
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
    NamePart::new(own_module(text).unwrap_or(text), text, context)
}

/// A module an import loads, as a contract judges it.
#[derive(Debug, Clone, Copy)]
pub(super) struct Imported<'n> {
    pub(super) name: &'n str,
    /// One of the project's modules (`<project>`).
    pub(super) project: bool,
    /// Whether an analyzed file defines it, so that heki knows its names.
    pub(super) analyzed: bool,
    /// Whether the run leaves it out below a package that an analyzed file defines.
    pub(super) unread: bool,
    /// The name a `from` import of this module takes (`n` of `from name import n`), when the
    /// import takes a name of the module and not a submodule.
    pub(super) taken: Option<&'n str>,
    /// The module whose own import or read this is. `None` on a step of a walk past the judged
    /// importer: the step is another module's import, which no group naming an import judges
    /// for it.
    pub(super) importer: Option<Importer<'n>>,
}

impl<'n> Imported<'n> {
    pub(super) fn of(graph: &'n ImportGraph<'_>, m: ModuleRef) -> Self {
        let mut module = Self::named(graph.name(m), m.project().is_some());
        module.analyzed = graph.analyzes(m);
        module.unread = module.project && !module.analyzed && graph.is_below_package(module.name);
        module
    }

    /// The module `name`, of which no more is known.
    pub(super) fn named(name: &'n str, project: bool) -> Self {
        Self {
            name,
            project,
            analyzed: false,
            unread: false,
            taken: None,
            importer: None,
        }
    }

    /// The module as the import `site` takes it: with the name of a `from` import of it.
    pub(super) fn at(self, site: &'n ImportSite) -> Self {
        Self {
            taken: taken_name(site, self.name),
            ..self
        }
    }

    /// The module as the judged `importer` imports it.
    pub(super) fn by(self, importer: Option<Importer<'n>>) -> Self {
        Self { importer, ..self }
    }
}

/// The name that `from module import name` takes from `module`, when `site` is that import. Its
/// target is then `module.name`: a name of the module, or a submodule that heki cannot tell from
/// one.
pub(super) fn taken_name<'s>(site: &'s ImportSite, module: &str) -> Option<&'s str> {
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
/// may bind it (a star import included) and that is no module of the project. A glob, and a name
/// of a module no analyzed file defines, whose names heki does not know, are both: the module and
/// the name a `from` import takes (`yaml.safe_load`, `pkg.*._[!_]*`).
#[derive(Debug, Clone)]
pub(super) enum ImportPattern {
    Module(NamePart),
    Group(Group),
    Name { module: NamePart, name: NamePart },
    Entry(NamePart),
}

impl ImportPattern {
    /// `names`: the list may name a name of a module (every list but `relative-imports`).
    /// `decls`: the modules of the project and the names they bind, when the contracts read them.
    pub(super) fn new(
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
        if let Some(package) = own_module(text) {
            return Ok(Self::Module(NamePart::new(package, text, context)?));
        }
        if let Some((module, name)) = text.rsplit_once('.')
            && names
            && !has_glob_syntax(text)
            && let Some(decls) = decls
            && decls.module(module).is_some_and(|m| m.may_bind(name))
            && decls.module(text).is_none()
            && !decls.leaves_out(text)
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

    /// Whether the pattern names the import of `module`. A name of a package is its submodule too
    /// where no analyzed file defines that (`from . import sub`).
    pub(super) fn matches(&self, module: Imported<'_>) -> bool {
        match self {
            Self::Module(part) => part.is_match(module.name),
            Self::Group(group) => group.matches(module),
            Self::Name { module: part, name } => {
                let is = |(package, last)| name.is_match(last) && part.is_match(package);
                self.names(module)
                    || !module.analyzed && module.name.rsplit_once('.').is_some_and(is)
            }
            Self::Entry(part) => entered_package(part, module).is_some(),
        }
    }

    /// Whether the pattern is a name of a module that the import of `module` takes: a name
    /// of a module, or a module pattern naming the dotted name the import takes, a glob or of a
    /// module no analyzed file defines ([`Self::Module`] reads both ways).
    pub(super) fn names(&self, module: Imported<'_>) -> bool {
        match self {
            Self::Name { module: part, name } => {
                module.taken.is_some_and(|taken| name.is_match(taken)) && part.is_match(module.name)
            }
            Self::Module(part) => module.taken.is_some_and(|taken| {
                (part.glob().is_some() || !module.analyzed)
                    && part.is_match(&format!("{}.{taken}", module.name))
            }),
            Self::Group(_) | Self::Entry(_) => false,
        }
    }

    /// Whether some module whose name starts with `head` may match.
    pub(super) fn may_match_under(&self, head: &str) -> bool {
        match self {
            Self::Module(part) => may_match_under(part, head),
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
    pub(super) fn exempts(&self, by: Option<Importer<'_>>) -> bool {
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
    pub(super) fn matches_all_under(&self, head: &str) -> bool {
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

/// Whether some module whose name starts with `head` may match `part`, a module pattern.
fn may_match_under(part: &NamePart, head: &str) -> bool {
    match part.glob() {
        None => part.text().len() > head.len() && part.text().starts_with(head),
        Some(_) => {
            let literal = literal_prefix(part.text());
            literal.starts_with(head) || head.starts_with(literal)
        }
    }
}

/// The text of a pattern before its first character with a glob meaning.
fn literal_prefix(text: &str) -> &str {
    text.find(GLOB_CHARACTERS).map_or(text, |at| &text[..at])
}

/// A pattern of importing modules: a group names imported modules only, so one here would
/// match nothing.
pub(super) fn module_part(text: &str, context: &'static str) -> Result<NamePart, RuleConfigError> {
    if text.starts_with('<') {
        return Err(RuleConfigError::ImporterGroup {
            pattern: text.to_owned(),
            context,
        });
    }
    NamePart::new(own_module(text).unwrap_or(text), text, context)
}

/// The allowed, the forbidden, or the relative imports of a contract.
#[derive(Debug, Default)]
pub(super) struct Imports {
    pub(super) patterns: Vec<ImportPattern>,
    /// The place of each pattern in the list of the configuration.
    pub(super) places: Vec<usize>,
    /// Whether some pattern is a name of a module: a name of a project module, a glob, or a dotted
    /// name of a module left out or outside the project ([`ImportPattern::names`]).
    pub(super) names: bool,
}

impl Imports {
    pub(super) fn is_set(&self) -> bool {
        !self.patterns.is_empty()
    }

    /// The patterns with their places in the list.
    pub(super) fn placed(&self) -> impl Iterator<Item = (usize, &ImportPattern)> {
        self.places.iter().copied().zip(&self.patterns)
    }

    /// Whether some pattern is a name of a module.
    pub(super) fn names(&self) -> bool {
        self.names
    }

    /// Whether every pattern is a name of a module, and there is one.
    pub(super) fn only_names(&self) -> bool {
        self.is_set() && (self.patterns.iter()).all(|p| matches!(p, ImportPattern::Name { .. }))
    }

    /// The place of the first pattern matching the import of `module`, of which `indexed` is
    /// the first module pattern the index of module patterns finds: a group or a name of a
    /// module before it, else `indexed`.
    pub(super) fn first_matching(
        &self,
        module: Imported<'_>,
        indexed: Option<usize>,
    ) -> Option<usize> {
        let before = &self.patterns[..indexed.unwrap_or(self.patterns.len())];
        let other = before.iter().position(|p| match p {
            ImportPattern::Module(_) => p.names(module),
            _ => p.matches(module),
        });
        other.or(indexed)
    }
}
