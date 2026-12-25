//! The entries that name modules: whether a module pattern of `import-boundaries` names a module
//! of the analyzed files, the modules named like one that names none, and the entries that name a
//! package alone: one without code of its own, or one whose modules they leave out.

use super::{Key, MAX_NAMED, Missing, ProjectNames, Shape, TableOf, UnmatchedEntry, Values};
use crate::imp_rules::layers::Layers;
use crate::patterns::PartIndex;
use crate::{CheckContext, NamePart, RuleConfigError, has_glob_syntax, names_module_literally};
use heki_effect::FileSummary;
use heki_env::{LayerTable, segments};
use rustc_hash::{FxHashMap, FxHashSet};

/// The keys in which an entry naming a package alone, without the modules below it, leaves
/// reports out: what a contract judges, and what it forbids. In a key that allows code or
/// imports it leaves more to report.
const RESTRICTING_KEYS: [&str; 9] = [
    "write-owners.forbidden-writers",
    "read-owners.forbidden-readers",
    "call-owners.forbidden-callers",
    "effect-boundaries.scopes",
    "import-boundaries.importers",
    "import-boundaries.layers",
    "import-boundaries.independent",
    "import-boundaries.forbid-imports",
    "import-boundaries.relative-imports",
];

/// The keys of module patterns that only modules of the project can match: a module outside it
/// imports nothing heki judges, and a relative import stays in its package. An entry is judged
/// whatever its first name, unless that is a glob, which may match a module to come.
pub(super) const PROJECT_MODULES_ONLY: [&str; 4] = [
    "import-boundaries.importers",
    "import-boundaries.layers",
    "import-boundaries.independent",
    "import-boundaries.relative-imports",
];

/// The keys whose modules a contract judges: a package without a file imports nothing.
pub(super) const OF_FILES: [&str; 3] = [
    "import-boundaries.importers",
    "import-boundaries.layers",
    "import-boundaries.independent",
];

/// Whether the pattern `entry` of imported modules names one that the run leaves out, the import of
/// which a contract judges, or all modules below one.
pub(super) fn names_left_out(cx: &CheckContext<'_>, entry: &str) -> bool {
    (cx.decls).leaves_out(entry.strip_suffix(".*").unwrap_or(entry))
}

impl ProjectNames<'_> {
    /// What an entry naming nothing names none of when it names a package that has no code of its
    /// own: its `__init__.py` holds none ([`Self::empty_packages`]), or it has none, as a
    /// namespace package. The entry names only that package, which leaves out the modules below
    /// it, so it guards or allows nothing.
    pub(super) fn names_no_code_of_package(
        &self,
        cx: &CheckContext<'_>,
        entry: &str,
    ) -> Option<Missing> {
        let why = if self.empty_packages.contains(entry) {
            "whose `__init__.py` holds no code"
        } else if self.modules.contains(entry) && cx.decls.module(entry).is_none() {
            "which has no `__init__.py` in the analyzed files"
        } else {
            return None;
        };
        let below = format!("{entry}.");
        let hint = if self.modules.iter().any(|m| m.starts_with(&below)) {
            format!(": `{entry}.*` names the package and the modules below it")
        } else {
            String::new()
        };
        let why = format!("names only the package `{entry}`, {why}{hint}");
        Some(Missing::because("module", why))
    }
}

/// The modules of the analyzed files by the package above them (`""` for the top-level ones) and
/// by their last name, each list in the order of the names: by their last name those alone that
/// an entry can name, as a directory may be named `old[1]`.
pub(super) struct ModuleNames<'a> {
    below: FxHashMap<&'a str, Vec<&'a str>>,
    by_last: FxHashMap<&'a str, Vec<&'a str>>,
}

impl<'a> ProjectNames<'a> {
    /// The modules `part`, the module part of a name, names.
    pub(super) fn modules_like(&self, part: &NamePart) -> Vec<&'a str> {
        let modules = &self.modules;
        match part.glob() {
            None => modules.get(part.text()).copied().into_iter().collect(),
            Some(glob) => (modules.iter().copied())
                .filter(|m| glob.is_match(m))
                .collect(),
        }
    }
}

impl<'a> ModuleNames<'a> {
    pub(super) fn new(modules: &FxHashSet<&'a str>) -> Self {
        let mut sorted: Vec<&'a str> = modules.iter().copied().collect();
        sorted.sort_unstable();
        let mut out = Self {
            below: FxHashMap::default(),
            by_last: FxHashMap::default(),
        };
        for module in sorted {
            let (package, last) = module.rsplit_once('.').unwrap_or(("", module));
            out.below.entry(package).or_default().push(last);
            if names_module_literally(module) {
                out.by_last.entry(last).or_default().push(module);
            }
        }
        out
    }

    /// The last names of the modules directly below `package`.
    pub(super) fn directly_below(&self, package: &str) -> &[&'a str] {
        self.below.get(package).map_or(&[], Vec::as_slice)
    }
}

/// The patterns like `entry`, a pattern of modules that names nothing, that `names_some` says
/// name something, at most three: `entry` below the packages above the project's modules of that
/// name (`backend.shop.api.*` of `shop.api.*`, where the source root of `shop` is missing), then
/// `entry` with its first name that no module has replaced by the closest ones there.
pub(super) fn nearest_modules<'a>(
    names: &mut ProjectNames<'a>,
    entry: &str,
    names_some: impl Fn(&mut ProjectNames<'a>, &str) -> Result<bool, RuleConfigError>,
) -> Vec<String> {
    let literal = entry.split('.').take_while(|part| !has_glob_syntax(part));
    let literal: Vec<&str> = literal.collect();
    let Some(&last) = literal.last() else {
        return Vec::new();
    };
    let modules = &names.modules;
    let known = (names.module_names).get_or_insert_with(|| ModuleNames::new(modules));
    let named = literal.join(".");
    let rest = &entry[named.len()..];
    let alike = known.by_last.get(last).map_or(&[][..], Vec::as_slice);
    let below = format!(".{named}");
    let mut like = (names.nearest_left).offer(alike.len(), || {
        let above = alike.iter().filter(|module| module.ends_with(&below));
        above.map(|module| format!("{module}{rest}")).collect()
    });
    let mut start = 0;
    for part in literal {
        let end = start + part.len();
        if !modules.contains(&entry[..end]) {
            let package = entry[..start].trim_end_matches('.');
            let siblings = known.below.get(package).map_or(&[][..], Vec::as_slice);
            like.extend((names.nearest_left).offer(siblings.len(), || {
                let named = (siblings.iter().copied()).filter(|name| names_module_literally(name));
                let near = heki_env::problem::nearest(part, named);
                (near.into_iter())
                    .map(|name| format!("{}{name}{}", &entry[..start], &entry[end..]))
                    .collect()
            }));
            break;
        }
        start = end + 1;
    }
    let mut out = Vec::new();
    for pattern in like {
        // The name of a directory (`<old>`) may be none the key takes.
        if out.len() < MAX_NAMED && names_some(names, &pattern).unwrap_or(false) {
            out.push(pattern);
        }
    }
    out
}

/// Add to `found` the entries of `keys` ([`super::entries::keys_of`]) that name a package alone in
/// a key where that leaves reports out ([`RESTRICTING_KEYS`]): the modules below the package that
/// no other entry of the list names, which a forgotten `.*` does without a report. An entry is
/// meant when its list spells a name below the package too, or when another key of its contract
/// names `package.*`: both spellings stand side by side. A selector table says it is meant.
pub(super) fn packages_alone(
    cx: &CheckContext<'_>,
    keys: &[(Key<'_>, Vec<Key<'_>>)],
    names: &ProjectNames<'_>,
    found: &mut Vec<UnmatchedEntry>,
) -> Result<(), RuleConfigError> {
    let (sources, written) = (&cx.config.sources, &cx.config.as_written().sources);
    let listed: Vec<(&Key<'_>, usize, Vec<Pattern>)> = (keys.iter())
        .flat_map(|(key, made)| made.iter().map(move |own| (key, own.index)))
        .map(|(key, own)| (key, own, patterns_of(key, sources.values(key.kind(), own))))
        .collect();
    let starred: FxHashSet<(&str, usize, &str)> = (listed.iter())
        .flat_map(|(key, own, listed)| listed.iter().map(move |p| (key, *own, &p.text)))
        .filter_map(|(key, own, pattern)| Some((key.kind(), own, pattern.strip_suffix(".*")?)))
        .collect();
    let mut told: FxHashMap<(&str, &str, (&str, usize)), usize> = FxHashMap::default();
    for (key, own, listed) in &listed {
        if !RESTRICTING_KEYS.contains(&key.context) {
            continue;
        }
        // The group is every module of the project.
        if key.context == "import-boundaries.forbid-imports"
            && listed.iter().any(|p| p.text == "<project>")
        {
            continue;
        }
        let list = Listed::of(listed, key.context)?;
        let entries = key.entries.iter();
        for pattern in listed {
            let package = &pattern.text;
            let Some(position) = pattern.position else {
                continue;
            };
            let inside = format!("{package}.");
            let below = &names.with_file.names()[names.with_file.under(&inside)];
            if below.is_empty()
                || list.spells_below(&inside)
                || starred.contains(&(key.kind(), *own, package.as_str()))
                || lacking_code(cx, names, key.context, package).is_some()
            {
                continue;
            }
            // The entry itself names none of them.
            let count = below.iter().filter(|module| !list.names(module)).count();
            if count == 0 {
                continue;
            }
            let (entry, _) = entries[position];
            // An entry with a name of its table is told once, of the first value it leaves
            // modules out for.
            let counted = usize::from(pattern.written == *package) * count;
            let named = (pattern.written.as_str(), counted);
            let at = *(told.entry((key.context, entry, named))).or_insert_with(|| {
                let left = (count, count == below.len());
                let missing = Missing {
                    names_something: true,
                    modules_below: u32::try_from(count).unwrap_or(u32::MAX),
                    ..Missing::because("module", alone_text(cx, key, pattern, left))
                };
                super::record(found, (key.kind(), key.key()), entry, vec![(None, missing)])[0]
            });
            found[at].held_by(written, key, position);
        }
    }
    Ok(())
}

/// A pattern an entry lists, written out of its braces.
struct Pattern {
    /// The position of the entry: none for the modules a function table names, which are no
    /// entries of their own.
    position: Option<usize>,
    /// The pattern as written, and with the values of the names it holds.
    written: String,
    text: String,
}

/// The patterns of one key ([`patterns_of`]), to ask what they name together.
struct Listed<'k> {
    sorted: Vec<&'k str>,
    index: PartIndex,
}

impl<'k> Listed<'k> {
    fn of(listed: &'k [Pattern], context: &'static str) -> Result<Self, RuleConfigError> {
        let mut sorted: Vec<&str> = listed.iter().map(|p| p.text.as_str()).collect();
        sorted.sort_unstable();
        // A group, or a pattern that is an error of its own, names no module.
        let parts: Vec<NamePart> = (sorted.iter())
            .filter_map(|text| NamePart::new(text, text, context).ok())
            .collect();
        let index = PartIndex::new(parts.iter().enumerate(), context)?;
        Ok(Self { sorted, index })
    }

    fn spells_below(&self, inside: &str) -> bool {
        let at = self.sorted.partition_point(|text| *text < inside);
        (self.sorted.get(at)).is_some_and(|text| text.starts_with(inside))
    }

    fn names(&self, module: &str) -> bool {
        let mut naming = Vec::new();
        self.index.find(module, &mut naming);
        !naming.is_empty()
    }
}

/// The patterns the entries of `key`, as its table writes it, list with `values` for the names.
fn patterns_of(key: &Key<'_>, values: Values<'_>) -> Vec<Pattern> {
    let mut out = Vec::new();
    let mut add = |position: Option<usize>, pattern: &str| {
        let forms = segments::alternatives(pattern, values).unwrap_or_default();
        out.extend(forms.into_iter().flatten().map(|written| Pattern {
            position,
            text: segments::with_values(&written, values),
            written,
        }));
    };
    for (position, (entry, table)) in key.entries.iter().into_iter().enumerate() {
        match table {
            None => add(Some(position), entry),
            Some(TableOf::Function(table)) => table.modules.iter().for_each(|m| add(None, m)),
            Some(TableOf::Layer(layer)) => {
                (layer.modules.iter()).for_each(|m| add(Some(position), m));
            }
            Some(_) => {}
        }
    }
    out
}

/// What `package`, an entry of the key `context` naming it alone, names none of, when nothing in
/// that key can name it ([`ProjectNames::names_no_code_of_package`]). A key of imported modules
/// may name a package without code, and so may a layer or an independent entry, unless it has no
/// module at all.
pub(super) fn lacking_code(
    cx: &CheckContext<'_>,
    names: &ProjectNames<'_>,
    context: &str,
    package: &str,
) -> Option<Missing> {
    let nameable = match context {
        "import-boundaries.forbid-imports" | "import-boundaries.relative-imports" => true,
        "import-boundaries.layers" | "import-boundaries.independent" => {
            cx.decls.module(package).is_some()
        }
        _ => false,
    };
    if nameable {
        return None;
    }
    names.names_no_code_of_package(cx, package)
}

/// What an entry of `key` naming a package alone leaves out, `count` modules (`every` module below
/// it, or those no other entry names), and the ways to write what is meant.
fn alone_text(
    cx: &CheckContext<'_>,
    key: &Key<'_>,
    pattern: &Pattern,
    (count, every): (usize, bool),
) -> String {
    let package = &pattern.written;
    let modules = match count {
        1 => "module".to_owned(),
        _ => format!("{count} modules"),
    };
    let (rest, all) = match (every, count) {
        (true, 1) => ("", "both"),
        (true, _) => ("", "all of them"),
        (false, _) => (" that no other entry names", "all below it"),
    };
    let star = format!("the {modules} below it{rest}: write `{package}.*` for {all}");
    if cx.decls.module(&pattern.text).is_none() {
        return format!("names only the package `{package}`, not {star}");
    }
    let meant = match key.shape {
        Shape::Definition(_) => format!("{{ modules = [\"{package}\"] }}"),
        _ => format!("{package}.__init__"),
    };
    let file = package.replace('.', "/");
    format!(
        "names only `{file}/__init__.py`, not {star}, or `{meant}` if only the package is meant"
    )
}

/// Whether the module of `file` holds no code: it binds no name and imports none (under
/// `if TYPE_CHECKING:` either), calls nothing, and has no effect, as an empty `__init__.py`, or
/// one holding a docstring or comments, does. A module heki could not read may hold any.
pub(crate) fn holds_no_code(file: &FileSummary) -> bool {
    let d = &file.decls;
    !d.unread
        && d.imports.is_empty()
        && d.type_checking_imports.is_empty()
        && d.star_imports.is_none()
        && d.aliases.is_empty()
        && d.classes.is_empty()
        && d.functions.is_empty()
        && d.unknown_globals.is_empty()
        && file.call_sites.is_empty()
        && (file.functions.values()).all(|s| s.direct_exec_effects.is_empty())
}

/// [`judge`] of an `import-boundaries` module pattern: it must match a module of the analyzed
/// files or, where the key names imported modules, a package holding one, as `import` finds a
/// namespace package too. Where the list takes names (`takes_names`), it may name a name a project
/// module binds (`app.billing.Invoice`), as the import of it reads it, or a glob of the names of
/// one.
pub(super) fn judge_module<'a>(
    cx: &CheckContext<'a>,
    names: &mut ProjectNames<'a>,
    entry: &str,
    (context, takes_names): (&'static str, bool),
) -> Result<Option<Missing>, RuleConfigError> {
    let with_file = OF_FILES.contains(&context);
    let names_some = |names: &ProjectNames<'a>, entry: &str| {
        let part = NamePart::new(entry, entry, context)?;
        let binds = |module: &str, name: &str| {
            has_glob_syntax(name) || cx.decls.module(module).is_some_and(|m| m.may_bind(name))
        };
        let mut matching = names.modules.iter().filter(|m| part.is_match(m));
        Ok(matching.any(|m| !with_file || names.with_file.contains(m))
            || takes_names
                && (entry.rsplit_once('.')).is_some_and(|(module, name)| {
                    let module = NamePart::new(module, entry, context);
                    module.is_ok_and(|p| {
                        names
                            .modules
                            .iter()
                            .any(|m| p.is_match(m) && binds(m, name))
                    })
                }))
    };
    // `exclude` holds importers, and pairs whose imported side is judged apart.
    let imported = context.starts_with("import-boundaries.") && context.ends_with("-imports");
    if names_some(names, entry)? || imported && names_left_out(cx, entry) {
        return Ok(None);
    }
    let nearest = nearest_modules(names, entry, |names, like| names_some(names, like));
    Ok(Some(Missing::new("module".to_owned(), nearest)))
}

/// The patterns of `layer`, the table of one layer, that name nothing, each with what it names
/// none of.
pub(super) fn unmatched_layer<'a>(
    cx: &CheckContext<'a>,
    names: &mut ProjectNames<'a>,
    context: (&'static str, &'static str),
    (layer, values): (&LayerTable, Values<'_>),
) -> Result<Vec<(Option<String>, Missing)>, RuleConfigError> {
    let mut out = Vec::new();
    let mut gone = 0;
    for pattern in &layer.modules {
        let pattern_of = (pattern.as_str(), values);
        let unmatched = super::unmatched_names(cx, names, Shape::Module, context, pattern_of)?;
        gone += usize::from(!unmatched.is_empty());
        out.extend((unmatched.into_iter()).map(|(form, missing)| {
            let form = form.unwrap_or_else(|| pattern.clone());
            (Some(form), missing)
        }));
    }
    if gone < layer.modules.len() {
        (out.iter_mut()).for_each(|(_, missing)| missing.names_something = true);
    }
    Ok(out)
}

/// Add to `found` the layers and independent entries that name a module an entry before them
/// holds, one for each such pair of a table, with the first module: a module has one place.
pub(super) fn modules_in_two_layers(
    cx: &CheckContext<'_>,
    keys: &[(Key<'_>, Vec<Key<'_>>)],
    names: &ProjectNames<'_>,
    found: &mut Vec<UnmatchedEntry>,
) -> Result<(), RuleConfigError> {
    // By table and pair of its entries.
    let mut told: FxHashSet<(usize, usize, usize)> = FxHashSet::default();
    let each = (keys.iter()).flat_map(|(key, made)| made.iter().map(move |own| (key, own.index)));
    for (key, own) in each {
        let (named_by, one) = match key.context {
            "import-boundaries.layers" => ("the layer", "one layer"),
            "import-boundaries.independent" => ("the entry", "one entry of `independent`"),
            _ => continue,
        };
        let Some(layers) = Layers::of(cx.config, own)? else {
            continue;
        };
        let entries = key.entries.iter();
        for module in names.with_file.names() {
            let holding = layers.holding(module);
            let Some((&(first, named), others)) = holding.split_first() else {
                continue;
            };
            for &(layer, _) in others {
                if !told.insert((key.index, first, layer)) {
                    continue;
                }
                let why = format!(
                    "names `{module}`, which {named_by} `{named}` holds already: a module has {one}"
                );
                let missing = Missing {
                    names_something: true,
                    ..Missing::because("module", why)
                };
                let unmatched = vec![(None, missing)];
                let of_key = (key.kind(), key.key());
                for at in super::record(found, of_key, entries[layer].0, unmatched) {
                    found[at].held_by(&cx.config.as_written().sources, key, layer);
                }
            }
        }
    }
    Ok(())
}

/// An `entry-packages` entry naming no package of the analyzed files with a module below it.
pub(super) fn judge_package(
    names: &mut ProjectNames<'_>,
    entry: &str,
    context: &'static str,
) -> Result<Option<Missing>, RuleConfigError> {
    let names_some = |names: &ProjectNames<'_>, entry: &str| {
        let part = crate::imp_rules::entry_package_part(entry, context)?;
        Ok((names.modules.iter())
            .any(|m| (m.match_indices('.')).any(|(end, _)| part.is_match(&m[..end]))))
    };
    if names_some(names, entry)? {
        return Ok(None);
    }
    let nearest = nearest_modules(names, entry, |names, like| names_some(names, like));
    let names_no = "package with modules below it".to_owned();
    Ok(Some(Missing::new(names_no, nearest)))
}
