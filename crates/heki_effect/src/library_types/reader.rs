//! The declaration reader: the `.pyi` stubs under a directory, each module's AST read through
//! `heki_ast`, as rows of the grammar `scripts/build_typeshed_kb.py` defines in its
//! docstring (`C`, `M`, `A`, `F`, `R`, `P`, `V`). The reader gives the script's rows for the same
//! files; `tests/library_types/differential.py` holds it to the script on typeshed.
//!
//! Every `sys.version_info` and `sys.platform` branch is read and joined, as the script does.
//! Nothing is run: a declaration the rules cannot read (a computed base, a decorator outside the
//! few the rules name, a module that does not parse) gives no row, never a guess.

use crate::resolver::PROTOCOL_BASES;
use heki_ast::raw_ast::{
    Expr, Number, Operator, ParameterWithDefault, Stmt, StmtClassDef, StmtFunctionDef,
};
use heki_ir::walk::{Answer, Budget, Visit, reach};
use heki_kb::{EnvironmentReads, Seen};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};

/// The oldest Python a row must hold on: a module typeshed removed before it is not read.
const OLDEST_PYTHON: (u32, u32) = (3, 11);

const ANY_NAMES: &[&str] = &["typing.Any", "typing_extensions.Any", "builtins.object"];
const NEVER_NAMES: &[&str] = &[
    "typing.NoReturn",
    "typing.Never",
    "typing_extensions.NoReturn",
    "typing_extensions.Never",
];
/// `X | MaybeNone`: typeshed's `Any` for a value that may be `None` where checking it would
/// burden every caller. A call or a read on `None` raises before any code of the member runs,
/// so the member found on `X` is the one that runs.
const MAYBE_NONE_NAMES: &[&str] = &["_typeshed.MaybeNone"];
const SELF_NAMES: &[&str] = &["typing.Self", "typing_extensions.Self"];
const STR_NAMES: &[&str] = &["typing.LiteralString", "typing_extensions.LiteralString"];
const BOOL_FORMS: &[&str] = &[
    "typing.TypeGuard",
    "typing.TypeIs",
    "typing_extensions.TypeGuard",
    "typing_extensions.TypeIs",
];
const WRAPPER_NAMES: &[&str] = &[
    "Annotated",
    "ClassVar",
    "Final",
    "Required",
    "NotRequired",
    "ReadOnly",
];
/// The typing modules' variables are the special forms of annotations, which the conversion
/// reads by name; no program calls a method of one.
const TYPING_MODULES: &[&str] = &["typing", "typing_extensions"];
const TYPE_FORMS: &[&str] = &["builtins.type", "typing.Type", "typing_extensions.Type"];
const CALLABLE_FORMS: &[&str] = &[
    "typing.Callable",
    "typing_extensions.Callable",
    "collections.abc.Callable",
    "_collections_abc.Callable",
];
const TYPING_ALIASES: &[(&str, &str)] = &[
    ("List", "builtins.list"),
    ("Dict", "builtins.dict"),
    ("Set", "builtins.set"),
    ("FrozenSet", "builtins.frozenset"),
    ("Tuple", "builtins.tuple"),
    ("Type", "builtins.type"),
    ("DefaultDict", "collections.defaultdict"),
    ("OrderedDict", "collections.OrderedDict"),
    ("Counter", "collections.Counter"),
    ("Deque", "collections.deque"),
    ("ChainMap", "collections.ChainMap"),
    ("Text", "builtins.str"),
];
const TYPEVAR_FACTORIES: &[&str] = &["TypeVar", "ParamSpec", "TypeVarTuple"];
/// The metaclass of a protocol (PEP 544), which derives from `abc.ABCMeta`.
const PROTOCOL_METACLASS: &str = "typing._ProtocolMeta";
const PARAMETRIZERS: &[&str] = &[
    "typing.Generic",
    "typing.Protocol",
    "typing_extensions.Generic",
    "typing_extensions.Protocol",
];
/// Methods whose result says nothing about the value a call gives: constructors and hooks. Their
/// rows are left out here and in the embedded tables (`scripts/build_typeshed_kb.py`).
pub(crate) const SKIPPED_METHODS: &[&str] = &[
    "__init__",
    "__new__",
    "__init_subclass__",
    "__class_getitem__",
];
/// How many type aliases a type is followed through.
const MAX_ALIAS_DEPTH: usize = 8;
/// How many re-exports a name is followed through: past it the name names no definition, so no
/// row is read for it.
pub const MAX_REEXPORT_DEPTH: usize = 32;
/// How many entries a class's method resolution order past itself has at most: a class with
/// more has no `C` row.
pub const MAX_MRO_ENTRIES: usize = 64;
/// How many type nodes the arguments of one MRO entry have at most: a base that repeats a
/// parameter in its arguments doubles them per class, so a class with an entry past it has no
/// `C` row.
pub const MAX_MRO_ARGUMENT_NODES: usize = 256;
/// How many steps converting one annotation takes at most: a type alias is expanded where it is
/// used, so aliases that each repeat the one before multiply the size of a type. An annotation
/// past it has no type, and a class with a base whose arguments are past it no `C` row.
pub const MAX_TYPE_STEPS: usize = 16_384;

/// The rows read, sorted, and a note per module that gave none (it did not parse or read).
#[derive(Debug, Default)]
pub struct Read {
    pub rows: Vec<String>,
    pub notes: Vec<String>,
}

/// The rows of the standard library's stubs under `stdlib` (typeshed's `stdlib/`, its
/// `VERSIONS` file beside the modules), as `kb/ecosystem/typeshed_stdlib.tsv` holds them.
pub fn stdlib_rows(stdlib: &Path) -> Result<Read, String> {
    let mut notes = Vec::new();
    let parsed = read_stdlib(stdlib, &mut notes)?;
    let modules = collect_all(&parsed);
    let stubs = Stubs::new(modules.iter().collect());
    let table = Table::new(&stubs);
    Ok(Read {
        rows: table.rows(|_| true),
        notes,
    })
}

/// The rows of the bundled namespaces, each `(namespace, distribution)` read from
/// `stubs/<distribution>/` beside the standard library at `stubs/../stdlib` (typeshed's layout),
/// as `kb/ecosystem/typeshed_thirdparty.tsv` holds them past its `D` rows: each namespace's in
/// the order given.
pub fn bundled_rows(stubs_dir: &Path, bundled: &[(&str, &str)]) -> Result<Read, String> {
    let stdlib_dir = stubs_dir
        .parent()
        .map_or_else(|| PathBuf::from("stdlib"), |p| p.join("stdlib"));
    let mut notes = Vec::new();
    let stdlib_parsed = read_stdlib(&stdlib_dir, &mut notes)?;
    let (third_parsed, found) = read_namespaces(stubs_dir, bundled, &mut notes);
    let stdlib_modules = collect_all(&stdlib_parsed);
    let third_modules = collect_all(&third_parsed);
    let stdlib: Vec<&Module<'_>> = stdlib_modules.iter().collect();
    let stdlib_names = canonical_names(&Stubs::new(stdlib.clone()));
    let bundled_key = |key: &str| {
        bundled
            .iter()
            .any(|(namespace, _)| top_level(key) == *namespace)
    };
    let rows = rows_against(&stdlib, &third_modules, &found, &stdlib_names, bundled_key);
    let mut grouped = Vec::new();
    for (namespace, _) in bundled {
        grouped.extend(
            rows.iter()
                .filter(|row| top_level(row.split('\t').nth(1).unwrap_or("")) == *namespace)
                .cloned(),
        );
    }
    Ok(Read {
        rows: grouped,
        notes,
    })
}

/// [`bundled_rows`] without typeshed's `stdlib/`, as a library's stubs are read at run time:
/// each namespace is read on its own, and the names its stubs take from the standard library
/// and from the other bundled namespaces resolve through the skeletons heki embeds
/// (`kb/ecosystem/typeshed_skeletons.tsv`).
pub fn bundled_rows_on_skeletons(stubs_dir: &Path, bundled: &[(&str, &str)]) -> Read {
    let namespaces: Vec<&str> = bundled.iter().map(|(namespace, _)| *namespace).collect();
    let background = Background::embedded(&namespaces);
    let mut read = Read::default();
    for &(namespace, distribution) in bundled {
        let (parsed, found) =
            read_namespaces(stubs_dir, &[(namespace, distribution)], &mut read.notes);
        read.rows
            .extend(background.rows_of(namespace, &parsed, &found));
    }
    read
}

/// The embedded skeletons (`kb/ecosystem/typeshed_skeletons.tsv`), decoded: what the names a
/// library's stubs take from the standard library and from the bundled namespaces resolve
/// through when the library is read at run time.
#[derive(Debug)]
pub struct Background {
    skeletons: Vec<Skeleton>,
    /// The spellings the standard library's rows use for its classes.
    stdlib_names: HashMap<String, String>,
}

impl Background {
    /// `bundled`: the namespaces of the bundled stubs, whose skeletons are no part of the
    /// standard library.
    pub fn embedded(bundled: &[&str]) -> Background {
        let skeletons = read_skeletons(heki_kb::stubs::skeletons());
        let stdlib: Vec<Module<'_>> = (skeletons.iter())
            .filter(|s| !bundled.contains(&top_level(&s.name)))
            .map(Skeleton::module)
            .collect();
        let stdlib_names = canonical_names(&Stubs::new(stdlib.iter().collect()));
        Background {
            skeletons,
            stdlib_names,
        }
    }

    /// The rows of `parsed`, the modules of `namespace` (`found` names every module found there,
    /// also those that did not parse or read), against every other module of the background.
    fn rows_of(&self, namespace: &str, parsed: &[Parsed], found: &HashSet<String>) -> Vec<String> {
        let in_namespace = |key: &str| top_level(key) == namespace;
        let others: Vec<Module<'_>> = (self.skeletons.iter())
            .filter(|s| !in_namespace(&s.name))
            .map(Skeleton::module)
            .collect();
        let others: Vec<&Module<'_>> = others.iter().collect();
        let own = collect_all(parsed);
        rows_against(&others, &own, found, &self.stdlib_names, in_namespace)
    }
}

/// The rows of the top-level namespace `namespace` declared at `path` (a package directory, a
/// stub package `N-stubs`, or a module `N.pyi`), read against `background`. `seen` gets each
/// directory the reading listed and each file it read, as they were.
pub fn namespace_rows(
    background: &Background,
    namespace: &str,
    path: &Path,
    seen: &mut EnvironmentReads,
) -> Vec<String> {
    let files = if path.is_dir() {
        (module_files(path, Some(seen), |_| true).into_iter())
            .map(|(name, file, is_package)| {
                let name = match name.as_str() {
                    "" => namespace.to_owned(),
                    _ => format!("{namespace}.{name}"),
                };
                (name, file, is_package)
            })
            .collect()
    } else {
        vec![(namespace.to_owned(), path.to_path_buf(), false)]
    };
    let found = files.iter().map(|(name, ..)| name.clone()).collect();
    let parsed = parse_all(files, &mut Vec::new(), Some(seen));
    background.rows_of(namespace, &parsed, &found)
}

/// The modules of each `(namespace, distribution)` under `stubs/<distribution>/`, parsed, and
/// the names of every module found there, also of those that did not parse or read.
fn read_namespaces(
    stubs_dir: &Path,
    bundled: &[(&str, &str)],
    notes: &mut Vec<String>,
) -> (Vec<Parsed>, HashSet<String>) {
    let mut parsed = Vec::new();
    let mut found = HashSet::new();
    for (namespace, distribution) in bundled {
        let files = module_files(&stubs_dir.join(distribution), None, |name| {
            top_level(name) == *namespace
        });
        found.extend(files.iter().map(|(name, ..)| name.clone()));
        parsed.extend(parse_all(files, notes, None));
    }
    (parsed, found)
}

/// The rows of the modules `read` against the modules of `background`, those whose key `keep`
/// takes. A module of `read`, or one `found` names that did not parse or read, replaces the
/// `background` module of its name in its place: that module's rows do not describe it. A
/// standard-library class keeps the spelling the standard library's rows use (`stdlib_names`),
/// also where a library re-exports it, so those rows answer for its members.
fn rows_against(
    background: &[&Module<'_>],
    read: &[Module<'_>],
    found: &HashSet<String>,
    stdlib_names: &HashMap<String, String>,
    keep: impl Fn(&str) -> bool,
) -> Vec<String> {
    let mut combined: Vec<&Module<'_>> = background.to_vec();
    let mut at: HashMap<&str, usize> = (combined.iter().enumerate())
        .map(|(i, m)| (m.name.as_str(), i))
        .collect();
    for module in read {
        match at.get(module.name.as_str()) {
            Some(&i) => combined[i] = module,
            None => {
                at.insert(&module.name, combined.len());
                combined.push(module);
            }
        }
    }
    let names: HashSet<&str> = read.iter().map(|m| m.name.as_str()).collect();
    combined.retain(|m| names.contains(m.name.as_str()) || !found.contains(&m.name));
    let stubs = Stubs::new(combined);
    let mut table = Table::new(&stubs);
    let spellings: Vec<String> = table.canonical.keys().cloned().collect();
    for spelling in spellings {
        let definition = stubs.definition(&spelling);
        if let Some(name) = stdlib_names.get(&definition) {
            table.canonical.insert(spelling, name.clone());
        }
    }
    table.rows(keep)
}

fn top_level(name: &str) -> &str {
    name.split('.').next().unwrap_or(name)
}

/// One stub file, parsed.
struct Parsed {
    name: String,
    is_package: bool,
    module: heki_ast::ParsedModule,
}

fn read_stdlib(stdlib: &Path, notes: &mut Vec<String>) -> Result<Vec<Parsed>, String> {
    let versions_path = stdlib.join("VERSIONS");
    let text = std::fs::read_to_string(&versions_path)
        .map_err(|e| format!("{}: {e}", versions_path.display()))?;
    let versions = read_versions(&text);
    let found = module_files(stdlib, None, |name| supported(&versions, name));
    Ok(parse_all(found, notes, None))
}

fn read_versions(text: &str) -> HashMap<String, String> {
    let mut versions = HashMap::new();
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let (name, spec) = line.split_once(':').unwrap_or((line, ""));
        versions.insert(name.trim().to_owned(), spec.trim().to_owned());
    }
    versions
}

/// Whether the module `name` exists on the oldest Python a row holds on, by the `VERSIONS`
/// entry of it or of the closest package around it.
fn supported(versions: &HashMap<String, String>, name: &str) -> bool {
    let parts: Vec<&str> = name.split('.').collect();
    for i in (1..=parts.len()).rev() {
        let Some(spec) = versions.get(&parts[..i].join(".")) else {
            continue;
        };
        let newest = spec.split_once('-').map_or("", |(_, n)| n);
        if newest.is_empty() {
            return true;
        }
        let mut numbers = newest
            .split('.')
            .map(|p| p.trim().parse::<u32>().unwrap_or(0));
        let version = (numbers.next().unwrap_or(0), numbers.next().unwrap_or(0));
        return version >= OLDEST_PYTHON;
    }
    false
}

/// The stub modules under `root` (typeshed's `@tests` left out) whose names `keep` takes, in
/// the order of their paths' components, one file per module. `listed`, when given, gets each
/// directory as the listing the modules were found in saw it.
fn module_files(
    root: &Path,
    mut listed: Option<&mut EnvironmentReads>,
    keep: impl Fn(&str) -> bool,
) -> Vec<(String, PathBuf, bool)> {
    let mut paths = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        let mut names = Vec::new();
        for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                pending.push(path);
            } else if path.extension().is_some_and(|e| e == "pyi") && path.is_file() {
                paths.push(path);
            }
            names.push(entry.file_name());
        }
        if let Some(listed) = listed.as_deref_mut() {
            listed.insert(dir, Seen::listing(names));
        }
    }
    let mut found: Vec<(Vec<String>, PathBuf)> = paths
        .into_iter()
        .filter_map(|path| {
            let rel = path.strip_prefix(root).ok()?;
            let parts: Vec<String> = rel
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect();
            (!parts.iter().any(|p| p.starts_with('@'))).then_some((parts, path))
        })
        .collect();
    found.sort();
    let modules: Vec<(String, PathBuf, bool)> = found
        .into_iter()
        .filter_map(|(mut parts, path)| {
            let last = parts.pop()?;
            let stem = last.strip_suffix(".pyi")?.to_owned();
            let is_package = stem == "__init__";
            if !is_package {
                parts.push(stem);
            }
            let name = parts.join(".");
            keep(&name).then_some((name, path, is_package))
        })
        .collect();
    // A package shadows a module file of its name (`pkg/__init__.pyi` over `pkg.pyi`), as
    // Python's import system and type checkers find the module.
    let packages: HashSet<String> = (modules.iter())
        .filter(|(_, _, is_package)| *is_package)
        .map(|(name, ..)| name.clone())
        .collect();
    (modules.into_iter())
        .filter(|(name, _, is_package)| *is_package || !packages.contains(name))
        .collect()
}

/// The modules `found`, parsed. `seen`, when given, gets each file as the bytes parsed, also
/// when they are not UTF-8.
fn parse_all(
    found: Vec<(String, PathBuf, bool)>,
    notes: &mut Vec<String>,
    mut seen: Option<&mut EnvironmentReads>,
) -> Vec<Parsed> {
    let mut parsed = Vec::new();
    for (name, path, is_package) in found {
        let read = std::fs::read(&path);
        if let Some(seen) = seen.as_deref_mut() {
            let now = read
                .as_ref()
                .map_or(Seen::Absent, |bytes| Seen::file(bytes));
            seen.insert(path.clone(), now);
        }
        let decoded = read.and_then(|bytes| {
            String::from_utf8(bytes)
                .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e.utf8_error()))
        });
        let text = match decoded {
            Ok(text) => text,
            Err(e) => {
                notes.push(format!("{}: {e}; no rows for `{name}`", path.display()));
                continue;
            }
        };
        match heki_ast::parse_module(&text) {
            Ok(module) => parsed.push(Parsed {
                name,
                is_package,
                module,
            }),
            Err(errors) => {
                let message = errors.first().map_or("", |e| e.message.as_str());
                notes.push(format!(
                    "{}: syntax error ({message}); no rows for `{name}`",
                    path.display()
                ));
            }
        }
    }
    parsed
}

/// One module of the embedded skeletons (`scripts/build_typeshed_kb.py` gives the grammar), its
/// expressions parsed.
#[derive(Debug, Default)]
struct Skeleton {
    name: String,
    bindings: HashMap<String, String>,
    exported: HashSet<String>,
    all_names: Option<HashSet<String>>,
    star_from: Vec<String>,
    classes: Vec<(String, Vec<Expr>)>,
    functions: Vec<String>,
    variables: Vec<String>,
    typevars: HashSet<String>,
    aliases: Vec<(String, Expr)>,
}

impl Skeleton {
    /// The module as [`collect`] gives it from its stub file, without what only the module's own
    /// rows read: function definitions, annotations and class members.
    fn module(&self) -> Module<'_> {
        Module {
            name: self.name.clone(),
            // Only relative imports read it, and the skeleton's bindings are absolute.
            is_package: false,
            bindings: self.bindings.clone(),
            exported: self.exported.clone(),
            all_names: self.all_names.clone(),
            star_from: self.star_from.clone(),
            classes: (self.classes.iter())
                .map(|(name, bases)| {
                    let info = ClassInfo {
                        module: self.name.clone(),
                        name: name.clone(),
                        bases: bases.iter().collect(),
                        metaclass: None,
                        methods: HashMap::new(),
                        attributes: HashMap::new(),
                    };
                    (name.clone(), info)
                })
                .collect(),
            functions: (self.functions.iter())
                .map(|name| (name.clone(), Vec::new()))
                .collect(),
            aliases: (self.aliases.iter())
                .map(|(name, value)| (name.clone(), value))
                .collect(),
            typevars: self.typevars.clone(),
            variables: (self.variables.iter())
                .map(|name| (name.clone(), Vec::new()))
                .collect(),
        }
    }
}

fn read_skeletons(text: &str) -> Vec<Skeleton> {
    // The header's comment lines come before the first module.
    (text.split("\nM\t").skip(1)).map(read_skeleton).collect()
}

/// A module's section of the skeletons: its name, then its rows.
fn read_skeleton(section: &str) -> Skeleton {
    let (name, rows) = section.split_once('\n').unwrap_or((section, ""));
    let mut skeleton = Skeleton {
        name: name.to_owned(),
        ..Skeleton::default()
    };
    for row in rows.lines() {
        let mut fields = row.split('\t');
        let kind = fields.next().unwrap_or("");
        match kind {
            "I" => {
                let parts: Vec<&str> = fields.collect();
                for [name, target] in parts.as_chunks::<2>().0 {
                    (skeleton.bindings).insert((*name).to_owned(), (*target).to_owned());
                }
            }
            "E" => skeleton.exported.extend(fields.map(str::to_owned)),
            "L" => skeleton.all_names = Some(fields.map(str::to_owned).collect()),
            "S" => skeleton.star_from.extend(fields.map(str::to_owned)),
            "K" => {
                let class = fields.next().unwrap_or("").to_owned();
                let bases = fields.filter_map(heki_ast::parse_expression).collect();
                skeleton.classes.push((class, bases));
            }
            "F" => skeleton.functions.extend(fields.map(str::to_owned)),
            "V" => skeleton.variables.extend(fields.map(str::to_owned)),
            "T" => skeleton.typevars.extend(fields.map(str::to_owned)),
            // `Y <name> <value>`, the grammar's last kind.
            _ => {
                let alias = fields.next().unwrap_or("").to_owned();
                if let Some(value) = fields.next().and_then(heki_ast::parse_expression) {
                    skeleton.aliases.push((alias, value));
                }
            }
        }
    }
    skeleton
}

/// A function definition, with how a call reaches it: `f` a module function, `m` a method,
/// `c` a class or static method, `p` a property getter.
#[derive(Clone, Copy)]
struct FuncDef<'a> {
    node: &'a StmtFunctionDef,
    kind: char,
}

struct ClassInfo<'a> {
    module: String,
    name: String,
    bases: Vec<&'a Expr>,
    metaclass: Option<&'a Expr>,
    methods: HashMap<String, Vec<FuncDef<'a>>>,
    attributes: HashMap<String, Vec<&'a Expr>>,
}

impl ClassInfo<'_> {
    fn fqn(&self) -> String {
        format!("{}.{}", self.module, self.name)
    }
}

/// What one stub module declares and binds, every branch joined.
struct Module<'a> {
    name: String,
    is_package: bool,
    bindings: HashMap<String, String>,
    exported: HashSet<String>,
    all_names: Option<HashSet<String>>,
    star_from: Vec<String>,
    classes: HashMap<String, ClassInfo<'a>>,
    functions: HashMap<String, Vec<FuncDef<'a>>>,
    aliases: HashMap<String, &'a Expr>,
    typevars: HashSet<String>,
    variables: HashMap<String, Vec<&'a Expr>>,
}

impl Module<'_> {
    fn defines(&self, name: &str) -> bool {
        self.classes.contains_key(name)
            || self.functions.contains_key(name)
            || self.aliases.contains_key(name)
            || self.typevars.contains(name)
            || self.variables.contains_key(name)
    }
}

fn collect_all(parsed: &[Parsed]) -> Vec<Module<'_>> {
    parsed
        .iter()
        .map(|p| {
            let mut module = Module {
                name: p.name.clone(),
                is_package: p.is_package,
                bindings: HashMap::new(),
                exported: HashSet::new(),
                all_names: None,
                star_from: Vec::new(),
                classes: HashMap::new(),
                functions: HashMap::new(),
                aliases: HashMap::new(),
                typevars: HashSet::new(),
                variables: HashMap::new(),
            };
            collect(&mut module, p.module.suite(), None);
            module
        })
        .collect()
}

fn identifier(expr: &Expr) -> &str {
    match expr {
        Expr::Name(n) => n.id.as_str(),
        Expr::Attribute(a) => a.attr.as_str(),
        _ => "",
    }
}

fn is_typevar_call(value: &Expr) -> bool {
    matches!(value, Expr::Call(call) if TYPEVAR_FACTORIES.contains(&identifier(&call.func)))
}

fn is_alias_value(value: &Expr) -> bool {
    matches!(
        value,
        Expr::Name(_) | Expr::Attribute(_) | Expr::Subscript(_) | Expr::BinOp(_)
    )
}

fn decorator_names(node: &StmtFunctionDef) -> Vec<&str> {
    (node.decorator_list.iter())
        .map(|d| match &d.expression {
            Expr::Call(call) => &*call.func,
            other => other,
        })
        .map(identifier)
        .filter(|name| !name.is_empty())
        .collect()
}

fn names_in(value: &Expr) -> HashSet<String> {
    let elts = match value {
        Expr::List(list) => &list.elts[..],
        Expr::Tuple(tuple) => &tuple.elts[..],
        _ => return HashSet::new(),
    };
    (elts.iter())
        .filter_map(|e| match e {
            Expr::StringLiteral(s) => Some(s.value.to_str().to_owned()),
            _ => None,
        })
        .collect()
}

fn is_type_alias_annotation(annotation: &Expr) -> bool {
    identifier(annotation) == "TypeAlias"
}

fn add_all_names(module: &mut Module<'_>, value: &Expr) {
    let mut names = names_in(value);
    names.extend(module.all_names.take().unwrap_or_default());
    module.all_names = Some(names);
}

/// The declarations of `body`, into `class` (a class of `module` by name) when it is a class
/// body.
fn collect<'a>(module: &mut Module<'a>, body: &'a [Stmt], class: Option<&str>) {
    for stmt in body {
        match stmt {
            // Every version and platform branch: a row holds wherever heki runs.
            Stmt::If(branch) => {
                collect(module, &branch.body, class);
                for clause in &branch.elif_else_clauses {
                    collect(module, &clause.body, class);
                }
            }
            Stmt::FunctionDef(node) => add_function(module, node, class),
            Stmt::ClassDef(node) => {
                if class.is_none() {
                    add_class(module, node);
                }
            }
            _ if class.is_some() => {
                if let Stmt::AnnAssign(assign) = stmt
                    && let Expr::Name(target) = &*assign.target
                {
                    let info = module.classes.get_mut(class.unwrap_or("")).expect("class");
                    (info.attributes.entry(target.id.to_string()).or_default())
                        .push(&assign.annotation);
                }
            }
            Stmt::Import(import) => {
                for alias in &import.names {
                    let name = alias.name.as_str();
                    match &alias.asname {
                        Some(asname) => {
                            let asname = asname.as_str();
                            module.bindings.insert(asname.to_owned(), name.to_owned());
                            if asname == name {
                                module.exported.insert(asname.to_owned());
                            }
                        }
                        None => {
                            let top = top_level(name).to_owned();
                            module.bindings.insert(top.clone(), top);
                        }
                    }
                }
            }
            Stmt::ImportFrom(import) => {
                let source = absolute(
                    module,
                    import.level as usize,
                    import.module.as_ref().map(|m| m.as_str()),
                );
                for alias in &import.names {
                    let name = alias.name.as_str();
                    if name == "*" {
                        module.star_from.push(source.clone());
                        continue;
                    }
                    let bound = alias.asname.as_ref().map_or(name, |a| a.as_str());
                    module
                        .bindings
                        .insert(bound.to_owned(), format!("{source}.{name}"));
                    if alias.asname.as_ref().is_some_and(|a| a.as_str() == name) {
                        module.exported.insert(bound.to_owned());
                    }
                }
            }
            Stmt::Assign(assign) if assign.targets.len() == 1 => {
                let Expr::Name(target) = &assign.targets[0] else {
                    continue;
                };
                let id = target.id.as_str();
                if id == "__all__" {
                    add_all_names(module, &assign.value);
                } else if is_typevar_call(&assign.value) {
                    module.typevars.insert(id.to_owned());
                } else if is_alias_value(&assign.value) {
                    module.aliases.entry(id.to_owned()).or_insert(&assign.value);
                }
            }
            Stmt::AugAssign(assign) => {
                if let Expr::Name(target) = &*assign.target
                    && target.id.as_str() == "__all__"
                {
                    add_all_names(module, &assign.value);
                }
            }
            Stmt::AnnAssign(assign) => {
                let Expr::Name(target) = &*assign.target else {
                    continue;
                };
                let id = target.id.to_string();
                if is_type_alias_annotation(&assign.annotation) {
                    if let Some(value) = &assign.value {
                        module.aliases.entry(id).or_insert(value);
                    }
                } else if !TYPING_MODULES.contains(&module.name.as_str()) {
                    module
                        .variables
                        .entry(id)
                        .or_default()
                        .push(&assign.annotation);
                }
            }
            _ => {}
        }
    }
}

/// A class's first definition keeps its bases; the bodies of every definition (version
/// branches) are joined into it, and so is the first metaclass one names, which makes the class
/// on some Python.
fn add_class<'a>(module: &mut Module<'a>, node: &'a StmtClassDef) {
    let name = node.name.to_string();
    let named = (node.keywords().iter())
        .find(|k| {
            k.arg
                .as_ref()
                .is_some_and(|arg| arg.as_str() == "metaclass")
        })
        .map(|k| &k.value);
    let info = module
        .classes
        .entry(name.clone())
        .or_insert_with(|| ClassInfo {
            module: module.name.clone(),
            name: name.clone(),
            bases: node.bases().iter().collect(),
            metaclass: None,
            methods: HashMap::new(),
            attributes: HashMap::new(),
        });
    info.metaclass = info.metaclass.or(named);
    collect(module, &node.body, Some(&name));
}

fn add_function<'a>(module: &mut Module<'a>, node: &'a StmtFunctionDef, class: Option<&str>) {
    let Some(class) = class else {
        let defs = module.functions.entry(node.name.to_string()).or_default();
        defs.push(FuncDef { node, kind: 'f' });
        return;
    };
    let decorators = decorator_names(node);
    let has = |name: &str| decorators.contains(&name);
    if has("setter") || has("deleter") {
        return;
    }
    let kind = if has("property") || has("cached_property") {
        'p'
    } else if has("classmethod") || has("staticmethod") {
        'c'
    } else {
        'm'
    };
    let info = module.classes.get_mut(class).expect("class");
    let defs = info.methods.entry(node.name.to_string()).or_default();
    defs.push(FuncDef { node, kind });
}

/// The module a relative import of `level` names from `module`.
fn absolute(module: &Module<'_>, level: usize, target: Option<&str>) -> String {
    if level == 0 {
        return target.unwrap_or("").to_owned();
    }
    let base: Vec<&str> = module.name.split('.').collect();
    let keep = base.len() as isize - level as isize + isize::from(module.is_package);
    let keep = if keep < 0 {
        (base.len() as isize + keep).max(0) as usize
    } else {
        (keep as usize).min(base.len())
    };
    let mut parts = base[..keep].to_vec();
    parts.extend(target);
    parts.join(".")
}

/// The modules read, with where each name is defined through imports and star imports.
struct Stubs<'m, 'a> {
    modules: Vec<&'m Module<'a>>,
    by_name: HashMap<&'m str, &'m Module<'a>>,
    typevars: HashSet<String>,
    classes: HashMap<String, &'m ClassInfo<'a>>,
    functions: HashMap<String, &'m [FuncDef<'a>]>,
    variables: HashMap<String, &'m [&'a Expr]>,
    /// Each name's definition, and the re-exports followed to reach it.
    definitions: RefCell<HashMap<String, (String, usize)>>,
}

impl<'m, 'a> Stubs<'m, 'a> {
    fn new(modules: Vec<&'m Module<'a>>) -> Stubs<'m, 'a> {
        let by_name = modules.iter().map(|m| (m.name.as_str(), *m)).collect();
        let mut stubs = Stubs {
            modules,
            by_name,
            typevars: HashSet::new(),
            classes: HashMap::new(),
            functions: HashMap::new(),
            variables: HashMap::new(),
            definitions: RefCell::new(HashMap::new()),
        };
        for m in stubs.modules.clone() {
            for t in &m.typevars {
                stubs.typevars.insert(format!("{}.{t}", m.name));
            }
            for c in m.classes.values() {
                stubs.classes.insert(c.fqn(), c);
            }
            for (n, defs) in &m.functions {
                stubs.functions.insert(format!("{}.{n}", m.name), defs);
            }
            for (n, annotations) in &m.variables {
                stubs
                    .variables
                    .insert(format!("{}.{n}", m.name), annotations);
            }
        }
        stubs
    }

    fn module(&self, name: &str) -> Option<&'m Module<'a>> {
        self.by_name.get(name).copied()
    }

    fn split<'f>(&self, fqn: &'f str) -> Option<(&'m Module<'a>, &'f str)> {
        let (module, name) = fqn.rsplit_once('.').unwrap_or(("", fqn));
        let found = self.module(module)?;
        (!name.is_empty()).then_some((found, name))
    }

    /// Where the object `fqn` names is defined, through imports and star imports: `fqn`
    /// itself past [`MAX_REEXPORT_DEPTH`] re-exports.
    fn definition(&self, fqn: &str) -> String {
        self.definition_past(fqn, 0)
    }

    /// [`Stubs::definition`] of `fqn` reached through `hops` re-exports already: the import
    /// of a module binding a name is one.
    fn definition_past(&self, fqn: &str, hops: usize) -> String {
        match self.definition_in(fqn, &mut Vec::new()) {
            Some((found, more)) if hops + more <= MAX_REEXPORT_DEPTH => found,
            _ => fqn.to_owned(),
        }
    }

    /// The definition and the re-exports followed to it, a count that does not depend on which
    /// name was asked first; `None` when the walk was cut past [`MAX_REEXPORT_DEPTH`], which
    /// no cache keeps. A cycle ends at the name that closes it, as the script's does.
    fn definition_in(&self, fqn: &str, seen: &mut Vec<String>) -> Option<(String, usize)> {
        if let Some(found) = self.definitions.borrow().get(fqn) {
            return Some(found.clone());
        }
        if seen.len() > MAX_REEXPORT_DEPTH {
            return None;
        }
        let mut result = (fqn.to_owned(), 0);
        if let Some((module, name)) = self.split(fqn)
            && !seen.iter().any(|s| s == fqn)
            && !module.defines(name)
        {
            let next = match module.bindings.get(name) {
                Some(bound) => Some(bound.clone()),
                None => (module.star_from.iter())
                    .find(|source| {
                        self.module(source)
                            .is_some_and(|star| self.star_exports(star, name))
                    })
                    .map(|source| format!("{source}.{name}")),
            };
            if let Some(next) = next {
                seen.push(fqn.to_owned());
                let found = self.definition_in(&next, seen);
                seen.pop();
                let (definition, hops) = found?;
                result = (definition, hops + 1);
            }
        }
        (self.definitions.borrow_mut()).insert(fqn.to_owned(), result.clone());
        Some(result)
    }

    fn star_exports(&self, module: &Module<'_>, name: &str) -> bool {
        if let Some(all) = &module.all_names {
            return all.contains(name);
        }
        if name.starts_with('_') {
            return false;
        }
        module.defines(name) || module.exported.contains(name) || !module.star_from.is_empty()
    }

    fn resolve(&self, module: &Module<'_>, name: &str) -> Option<String> {
        if module.defines(name) {
            return Some(self.definition(&format!("{}.{name}", module.name)));
        }
        if let Some(bound) = module.bindings.get(name) {
            return Some(self.definition_past(bound, 1));
        }
        for source in &module.star_from {
            if self
                .module(source)
                .is_some_and(|star| self.star_exports(star, name))
            {
                return Some(self.definition_past(&format!("{source}.{name}"), 1));
            }
        }
        if self.module("builtins").is_some_and(|b| b.defines(name)) {
            return Some(format!("builtins.{name}"));
        }
        None
    }

    fn dotted(&self, module: &Module<'_>, expr: &Expr) -> Option<String> {
        match expr {
            Expr::Name(name) => self.resolve(module, name.id.as_str()),
            Expr::Attribute(attr) => {
                let head = self.dotted(module, &attr.value)?;
                Some(self.definition(&format!("{head}.{}", attr.attr.as_str())))
            }
            _ => None,
        }
    }
}

/// A type, before it is written as row text.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum T {
    Unknown,
    None,
    Never,
    SelfType,
    Param(usize),
    Lit(&'static str),
    Type(Box<T>),
    Union(Vec<T>),
    Cls(String, Vec<T>),
}

fn union(members: Vec<T>) -> T {
    let mut flat = Vec::new();
    for m in members {
        match m {
            T::Union(items) => flat.extend(items),
            other => flat.push(other),
        }
    }
    if flat.contains(&T::Unknown) {
        return T::Unknown;
    }
    let had_none = flat.contains(&T::None);
    let mut kept: Vec<(String, T)> = Vec::new();
    for m in flat {
        if m != T::None && m != T::Never && !kept.iter().any(|(_, k)| *k == m) {
            kept.push((serialize(&m), m));
        }
    }
    kept.sort_by(|a, b| a.0.cmp(&b.0));
    match kept.len() {
        0 if had_none => T::None,
        0 => T::Never,
        1 => kept.pop().expect("one").1,
        _ => T::Union(kept.into_iter().map(|(_, m)| m).collect()),
    }
}

fn serialize(t: &T) -> String {
    match t {
        // `None` and `Never` never reach row text: rows leave out their results.
        T::Unknown | T::None | T::Never => "?".to_owned(),
        T::SelfType => "Self".to_owned(),
        T::Param(n) => format!("~{n}"),
        T::Lit(text) => (*text).to_owned(),
        T::Type(inner) => format!("type[{}]", serialize(inner)),
        T::Union(members) => members.iter().map(serialize).collect::<Vec<_>>().join("|"),
        T::Cls(fqn, args) if args.is_empty() => fqn.clone(),
        T::Cls(fqn, args) => {
            let args: Vec<String> = args.iter().map(serialize).collect();
            format!("{fqn}[{}]", args.join(", "))
        }
    }
}

#[derive(Clone, Copy)]
struct Scope<'s, 'm, 'a> {
    module: &'m Module<'a>,
    params: &'s [String],
    depth: usize,
}

/// Annotations as types: names resolved through the modules read, type aliases followed.
struct Converter<'t, 'm, 'a> {
    stubs: &'t Stubs<'m, 'a>,
    canonical: &'t HashMap<String, String>,
    /// The steps the annotation being converted has taken.
    steps: Cell<usize>,
}

impl<'m, 'a> Converter<'_, 'm, 'a> {
    /// `expr` as a type; `None` when converting it takes more than [`MAX_TYPE_STEPS`] steps.
    fn bounded(&self, expr: Option<&Expr>, scope: Scope<'_, 'm, 'a>) -> Option<T> {
        self.steps.set(0);
        let t = self.convert(expr, scope);
        (self.steps.get() <= MAX_TYPE_STEPS).then_some(t)
    }

    /// [`Converter::bounded`], unknown past the bound.
    fn annotation(&self, expr: Option<&Expr>, scope: Scope<'_, 'm, 'a>) -> T {
        self.bounded(expr, scope).unwrap_or(T::Unknown)
    }

    fn cls(&self, fqn: &str, args: Vec<T>) -> T {
        let name = self.canonical.get(fqn).map_or(fqn, String::as_str);
        T::Cls(name.to_owned(), args)
    }

    fn name(&self, fqn: Option<&str>, scope: Scope<'_, 'm, 'a>) -> T {
        let Some(fqn) = fqn.filter(|f| !ANY_NAMES.contains(f)) else {
            return T::Unknown;
        };
        if MAYBE_NONE_NAMES.contains(&fqn) {
            return T::None;
        }
        if self.stubs.typevars.contains(fqn) {
            return match scope.params.iter().position(|p| p == fqn) {
                Some(at) => T::Param(at),
                None => T::Unknown,
            };
        }
        if SELF_NAMES.contains(&fqn) {
            return T::SelfType;
        }
        if NEVER_NAMES.contains(&fqn) {
            return T::Never;
        }
        if STR_NAMES.contains(&fqn) {
            return self.cls("builtins.str", Vec::new());
        }
        if BOOL_FORMS.contains(&fqn) {
            return self.cls("builtins.bool", Vec::new());
        }
        let (module, last) = fqn.rsplit_once('.').unwrap_or(("", fqn));
        if TYPING_MODULES.contains(&module)
            && let Some((_, target)) = TYPING_ALIASES.iter().find(|(n, _)| *n == last)
        {
            return self.cls(target, Vec::new());
        }
        if CALLABLE_FORMS.contains(&fqn) {
            return self.cls("collections.abc.Callable", Vec::new());
        }
        if let Some((module, name)) = self.stubs.split(fqn)
            && let Some(alias) = module.aliases.get(name)
        {
            if scope.depth >= MAX_ALIAS_DEPTH {
                return T::Unknown;
            }
            let alias_scope = Scope {
                module,
                params: &[],
                depth: scope.depth + 1,
            };
            return self.convert(Some(*alias), alias_scope);
        }
        if self.stubs.classes.contains_key(fqn) {
            return self.cls(fqn, Vec::new());
        }
        T::Unknown
    }

    fn convert(&self, expr: Option<&Expr>, scope: Scope<'_, 'm, 'a>) -> T {
        self.steps.set(self.steps.get() + 1);
        if self.steps.get() > MAX_TYPE_STEPS {
            return T::Unknown;
        }
        match expr {
            None => T::Unknown,
            Some(Expr::NoneLiteral(_)) => T::None,
            Some(Expr::StringLiteral(text)) => {
                match heki_ast::parse_expression(text.value.to_str()) {
                    Some(parsed) => self.convert(Some(&parsed), scope),
                    None => T::Unknown,
                }
            }
            Some(e @ (Expr::Name(_) | Expr::Attribute(_))) => {
                self.name(self.stubs.dotted(scope.module, e).as_deref(), scope)
            }
            Some(Expr::BinOp(op)) if op.op == Operator::BitOr => union(vec![
                self.convert(Some(&op.left), scope),
                self.convert(Some(&op.right), scope),
            ]),
            Some(Expr::Subscript(sub)) => self.subscript(&sub.value, &sub.slice, scope),
            Some(_) => T::Unknown,
        }
    }

    fn subscript(&self, value: &Expr, slice: &Expr, scope: Scope<'_, 'm, 'a>) -> T {
        let Some(head) = self.stubs.dotted(scope.module, value) else {
            return T::Unknown;
        };
        let items: Vec<&Expr> = match slice {
            Expr::Tuple(tuple) => tuple.elts.iter().collect(),
            other => vec![other],
        };
        let (head_module, last) = head.rsplit_once('.').unwrap_or(("", &head));
        let typing_form = TYPING_MODULES.contains(&head_module);
        let first = || items.first().copied();
        if typing_form && last == "Optional" {
            return union(vec![self.convert(first(), scope), T::None]);
        }
        if typing_form && last == "Union" {
            return union(items.iter().map(|i| self.convert(Some(i), scope)).collect());
        }
        if typing_form && WRAPPER_NAMES.contains(&last) {
            return self.convert(first(), scope);
        }
        if typing_form && last == "Literal" {
            return union(items.iter().map(|i| self.literal(i, scope)).collect());
        }
        if BOOL_FORMS.contains(&head.as_str()) {
            return self.cls("builtins.bool", Vec::new());
        }
        if TYPE_FORMS.contains(&head.as_str()) {
            let inner = self.convert(first(), scope);
            return match inner {
                T::Cls(..) | T::SelfType => T::Type(Box::new(inner)),
                _ => T::Unknown,
            };
        }
        if CALLABLE_FORMS.contains(&head.as_str()) {
            let result = match items.as_slice() {
                [_, result] => self.argument(result, scope),
                _ => T::Unknown,
            };
            return self.cls("collections.abc.Callable", vec![T::Lit("..."), result]);
        }
        let T::Cls(base, _) = self.name(Some(&head), scope) else {
            return T::Unknown;
        };
        if base == "builtins.tuple" {
            if matches!(slice, Expr::Tuple(tuple) if tuple.elts.is_empty()) {
                return self.cls("builtins.tuple", vec![T::Lit("()")]);
            }
            let args = (items.iter())
                .map(|i| match i {
                    Expr::EllipsisLiteral(_) => T::Lit("..."),
                    other => self.argument(other, scope),
                })
                .collect();
            return self.cls("builtins.tuple", args);
        }
        let args = items.iter().map(|i| self.argument(i, scope)).collect();
        T::Cls(base, args)
    }

    /// A type argument: a parameter list (`Callable`'s), `None` and `Never` say nothing.
    fn argument(&self, item: &Expr, scope: Scope<'_, 'm, 'a>) -> T {
        if matches!(item, Expr::List(_)) {
            return T::Unknown;
        }
        match self.convert(Some(item), scope) {
            T::None | T::Never => T::Unknown,
            t => t,
        }
    }

    fn literal(&self, item: &Expr, scope: Scope<'_, 'm, 'a>) -> T {
        let is_int = |e: &Expr| {
            matches!(e, Expr::BooleanLiteral(_))
                || matches!(e, Expr::NumberLiteral(n) if matches!(n.value, Number::Int(_)))
        };
        match item {
            Expr::NoneLiteral(_) => T::None,
            Expr::BooleanLiteral(_) => self.cls("builtins.bool", Vec::new()),
            e if is_int(e) => self.cls("builtins.int", Vec::new()),
            Expr::StringLiteral(_) => self.cls("builtins.str", Vec::new()),
            Expr::BytesLiteral(_) => self.cls("builtins.bytes", Vec::new()),
            Expr::UnaryOp(op) if is_int(&op.operand) => self.cls("builtins.int", Vec::new()),
            Expr::Attribute(attr) => {
                let enum_class = self.stubs.dotted(scope.module, &attr.value);
                self.name(enum_class.as_deref(), scope)
            }
            _ => T::Unknown,
        }
    }
}

/// The expressions directly under `expr`, in the order Python's `ast.iter_child_nodes` gives.
fn children(expr: &Expr) -> Vec<&Expr> {
    match expr {
        Expr::Subscript(s) => vec![&s.value, &s.slice],
        Expr::Tuple(t) => t.elts.iter().collect(),
        Expr::List(l) => l.elts.iter().collect(),
        Expr::Set(s) => s.elts.iter().collect(),
        Expr::BinOp(b) => vec![&b.left, &b.right],
        Expr::UnaryOp(u) => vec![&u.operand],
        Expr::Attribute(a) => vec![&a.value],
        Expr::Starred(s) => vec![&s.value],
        Expr::Call(c) => (std::iter::once(&*c.func))
            .chain(c.arguments.args.iter())
            .chain(c.arguments.keywords.iter().map(|k| &k.value))
            .collect(),
        _ => Vec::new(),
    }
}

/// The type variables `expr` names, breadth first as Python's `ast.walk` visits them.
fn typevars_in(stubs: &Stubs<'_, '_>, module: &Module<'_>, expr: &Expr, out: &mut Vec<String>) {
    let mut todo = VecDeque::from([expr]);
    while let Some(node) = todo.pop_front() {
        todo.extend(children(node));
        if matches!(node, Expr::Name(_) | Expr::Attribute(_))
            && let Some(fqn) = stubs.dotted(module, node)
            && stubs.typevars.contains(&fqn)
            && !out.contains(&fqn)
        {
            out.push(fqn);
        }
    }
}

/// A class's type parameters: the ones `Generic[...]` or `Protocol[...]` lists, else those its
/// bases' arguments name, in order.
fn class_params(stubs: &Stubs<'_, '_>, info: &ClassInfo<'_>) -> Vec<String> {
    let module = stubs.module(&info.module).expect("module of a class");
    for base in &info.bases {
        if let Expr::Subscript(sub) = base
            && stubs
                .dotted(module, &sub.value)
                .is_some_and(|head| PARAMETRIZERS.contains(&head.as_str()))
        {
            let mut found = Vec::new();
            typevars_in(stubs, module, &sub.slice, &mut found);
            return found;
        }
    }
    let mut found = Vec::new();
    for base in &info.bases {
        if let Expr::Subscript(sub) = base {
            typevars_in(stubs, module, &sub.slice, &mut found);
        }
    }
    found
}

fn substitute(t: &T, env: &[T]) -> T {
    match t {
        T::Param(n) => env.get(*n).cloned().unwrap_or(T::Unknown),
        T::Type(inner) => T::Type(Box::new(substitute(inner, env))),
        T::Union(members) => union(members.iter().map(|m| substitute(m, env)).collect()),
        T::Cls(fqn, args) => T::Cls(
            fqn.clone(),
            args.iter().map(|a| substitute(a, env)).collect(),
        ),
        other => other.clone(),
    }
}

/// How many nodes `t` has, a parameter `n` counted as `sizes[n]` nodes where `sizes` has it:
/// the size of [`substitute`]'s result, before unions drop repeated members.
fn node_count(t: &T, sizes: &[usize]) -> usize {
    match t {
        T::Param(n) => sizes.get(*n).copied().unwrap_or(1),
        T::Type(inner) => 1 + node_count(inner, sizes),
        T::Union(items) | T::Cls(_, items) => {
            1 + items.iter().map(|i| node_count(i, sizes)).sum::<usize>()
        }
        _ => 1,
    }
}

/// A base's arguments `written`, placed in the class that lists it, which the walk reached with
/// `env` (`None` for the class asked about; a class reached without arguments gives none, as
/// the script's does); `None` past [`MAX_MRO_ARGUMENT_NODES`], counted before they are built.
fn placed(written: &[T], env: Option<&[T]>) -> Option<Vec<T>> {
    let fits = |sizes: &[usize]| {
        written.iter().map(|w| node_count(w, sizes)).sum::<usize>() <= MAX_MRO_ARGUMENT_NODES
    };
    match env {
        None => fits(&[]).then(|| written.to_vec()),
        Some([]) => Some(Vec::new()),
        Some(env) => {
            let sizes: Vec<usize> = env.iter().map(|e| node_count(e, &[])).collect();
            fits(&sizes).then(|| written.iter().map(|w| substitute(w, env)).collect())
        }
    }
}

/// A class's base, by its definition: `(fqn, type arguments)`, the arguments `None` past
/// [`MAX_TYPE_STEPS`].
type Base = (String, Option<Vec<T>>);

struct Table<'t, 'm, 'a> {
    stubs: &'t Stubs<'m, 'a>,
    canonical: HashMap<String, String>,
    params: HashMap<String, Vec<String>>,
    bases: RefCell<HashMap<String, Vec<Base>>>,
    /// The classes by number, the nodes of the walks over bases.
    class_ids: Vec<&'t str>,
    ids: HashMap<&'t str, usize>,
}

impl<'t, 'm, 'a> Table<'t, 'm, 'a> {
    fn new(stubs: &'t Stubs<'m, 'a>) -> Table<'t, 'm, 'a> {
        let canonical = canonical_names(stubs);
        let mut class_ids: Vec<&str> = stubs.classes.keys().map(String::as_str).collect();
        class_ids.sort_unstable();
        let ids = class_ids.iter().enumerate().map(|(i, c)| (*c, i)).collect();
        let params = (stubs.classes.iter())
            .map(|(fqn, c)| (fqn.clone(), class_params(stubs, c)))
            .collect();
        Table {
            stubs,
            canonical,
            params,
            bases: RefCell::new(HashMap::new()),
            class_ids,
            ids,
        }
    }

    fn converter(&self) -> Converter<'_, 'm, 'a> {
        Converter {
            stubs: self.stubs,
            canonical: &self.canonical,
            steps: Cell::new(0),
        }
    }

    fn scope<'s>(
        &'s self,
        info: Option<&ClassInfo<'_>>,
        module: &'m Module<'a>,
    ) -> Scope<'s, 'm, 'a> {
        let params = info.and_then(|c| self.params.get(&c.fqn()));
        Scope {
            module,
            params: params.map_or(&[], Vec::as_slice),
            depth: 0,
        }
    }

    fn class_module(&self, info: &ClassInfo<'_>) -> &'m Module<'a> {
        self.stubs.module(&info.module).expect("module of a class")
    }

    /// The metaclass of the class's `M` row: the one a definition names, or the metaclass of a
    /// protocol for a class with `Protocol` among its bases.
    fn metaclass(&self, info: &ClassInfo<'_>) -> Option<String> {
        let module = self.class_module(info);
        if let Some(named) = info.metaclass {
            let fqn = self.stubs.dotted(module, named);
            return fqn.map(|fqn| self.canonical.get(&fqn).cloned().unwrap_or(fqn));
        }
        let protocol = |base: &Expr| {
            let head = match base {
                Expr::Subscript(sub) => &*sub.value,
                other => other,
            };
            (self.stubs.dotted(module, head)).is_some_and(|b| PROTOCOL_BASES.contains(&&*b))
        };
        (info.bases.iter().any(|b| protocol(b))).then(|| PROTOCOL_METACLASS.to_owned())
    }

    fn bases(&self, info: &ClassInfo<'_>) -> Vec<Base> {
        let fqn = info.fqn();
        if let Some(found) = self.bases.borrow().get(&fqn) {
            return found.clone();
        }
        let scope = self.scope(Some(info), self.class_module(info));
        let mut found = Vec::new();
        for expr in &info.bases {
            let head = match expr {
                Expr::Subscript(sub) => &*sub.value,
                other => other,
            };
            let Some(base) = self.stubs.dotted(scope.module, head) else {
                continue;
            };
            if PARAMETRIZERS.contains(&base.as_str())
                || base == "builtins.object"
                || !self.stubs.classes.contains_key(&base)
            {
                continue;
            }
            let Some(t) = self.converter().bounded(Some(expr), scope) else {
                found.push((base, None));
                continue;
            };
            if let T::Cls(name, args) = t
                && name != fqn
            {
                found.push((base, Some(args)));
            }
        }
        self.bases.borrow_mut().insert(fqn, found.clone());
        found
    }

    /// The bases past `fqn` in method resolution order, in `fqn`'s type parameters; `None`
    /// past [`MAX_MRO_ENTRIES`], or with an entry whose arguments are past
    /// [`MAX_MRO_ARGUMENT_NODES`] or [`MAX_TYPE_STEPS`].
    ///
    /// The script's order: each base, then the order past it, each class kept where it comes
    /// first, which is the classes in the order a walk depth first over the bases reaches them.
    /// A class reached through a base written without arguments has none, as there.
    fn mro(&self, fqn: &str) -> Option<Vec<T>> {
        let start = *self.ids.get(fqn)?;
        // The arguments each class is reached with, by the base that lists it last before it
        // is visited: the walk visits it from there. `None` past the bounds, which leaves no
        // order only where the walk keeps that entry, not where it reaches a class again.
        let reached: RefCell<HashMap<usize, Option<Vec<T>>>> = RefCell::new(HashMap::new());
        let mut linear = Vec::new();
        let next = |k: usize, out: &mut Vec<usize>| {
            // A class visited is within the bounds; the class asked about has no entry.
            let env = reached.borrow().get(&k).cloned().flatten();
            for (base, written) in self.bases(self.stubs.classes[self.class_ids[k]]) {
                let args = written.and_then(|written| placed(&written, env.as_deref()));
                let id = self.ids[base.as_str()];
                reached.borrow_mut().insert(id, args);
                out.push(id);
            }
        };
        let visit = |k: usize| {
            if k == start {
                return Visit::Expand;
            }
            let Some(args) = reached.borrow().get(&k).cloned().flatten() else {
                return Visit::Stop(());
            };
            linear.push(T::Cls(self.class_ids[k].to_owned(), args));
            if linear.len() > MAX_MRO_ENTRIES {
                Visit::Stop(())
            } else {
                Visit::Expand
            }
        };
        let budget = Budget::unmetered("library-types");
        match reach(&budget, [start], next, visit) {
            Answer::Known(None) => Some(linear),
            _ => None,
        }
    }

    fn result(
        &self,
        defs: &[FuncDef<'_>],
        scope: Scope<'_, 'm, 'a>,
        subscript: bool,
        called: bool,
    ) -> Vec<String> {
        let convert = self.converter();
        let mut typed = Vec::new();
        for d in defs {
            let t = convert.annotation(d.node.returns.as_deref(), scope);
            if t == T::None || t == T::Never {
                continue;
            }
            let mut text = serialize(&union(vec![t]));
            if subscript {
                text = format!("{}{text}", subscript_condition(d, scope, &convert));
            }
            typed.push((d, text));
        }
        // Overloads giving different results are told apart by how many arguments a call
        // passes by position; a subscript's are told apart by its index.
        let distinct: HashSet<&String> = typed.iter().map(|(_, text)| text).collect();
        let by_positions = called && !subscript && distinct.len() > 1;
        let mut alts: Vec<String> = Vec::new();
        for (d, text) in typed {
            let text = if by_positions {
                format!("{}{text}", positions_condition(d))
            } else {
                text
            };
            if !alts.contains(&text) {
                alts.push(text);
            }
        }
        if alts.iter().all(|a| a.rsplit(':').next() == Some("?")) {
            return Vec::new();
        }
        alts
    }

    /// The rows whose key (the name in their second field) `keep` takes, sorted.
    fn rows(&self, keep: impl Fn(&str) -> bool) -> Vec<String> {
        let mut out = BTreeSet::new();
        for (spelling, target) in &self.canonical {
            if spelling != target && keep(spelling) {
                out.insert(format!("A\t{spelling}\t{target}"));
            }
        }
        for (alias, target) in aliases_of_functions_and_variables(self.stubs) {
            if keep(&alias) {
                out.insert(format!("A\t{alias}\t{target}"));
            }
        }
        let convert = self.converter();
        for (fqn, info) in &self.stubs.classes {
            let name = self.canonical.get(fqn).unwrap_or(fqn);
            if !keep(name) {
                continue;
            }
            if let Some(mro) = self.mro(fqn)
                && !mro.is_empty()
            {
                let entries: Vec<String> = mro.iter().map(serialize).collect();
                out.insert(format!("C\t{name}\t{}", entries.join("\t")));
            }
            if let Some(metaclass) = self.metaclass(info) {
                out.insert(format!("M\t{name}\t{metaclass}"));
            }
            let scope = self.scope(Some(info), self.class_module(info));
            for (method, defs) in &info.methods {
                if SKIPPED_METHODS.contains(&method.as_str()) {
                    continue;
                }
                let getters: Vec<FuncDef<'_>> =
                    defs.iter().filter(|d| d.kind == 'p').copied().collect();
                if !getters.is_empty() {
                    let alts = self.result(&getters, scope, false, false);
                    if !alts.is_empty() {
                        out.insert(format!("R\t{name}.{method}\t{}", alts.join("|")));
                    }
                    continue;
                }
                if let Some(parameters) = positional_parameters(defs) {
                    out.insert(format!("P\t{name}.{method}\t{}", parameters.join("\t")));
                }
                let kind = if defs.iter().all(|d| d.kind == 'c') {
                    'c'
                } else {
                    'm'
                };
                let alts = self.result(defs, scope, method == "__getitem__", true);
                if !alts.is_empty() {
                    out.insert(format!("F\t{name}.{method}\t{kind}\t{}", alts.join("\t")));
                }
            }
            for (attr, annotations) in &info.attributes {
                let t = union(
                    annotations
                        .iter()
                        .map(|a| convert.annotation(Some(a), scope))
                        .collect(),
                );
                if !matches!(t, T::Unknown | T::None | T::Never) {
                    out.insert(format!("R\t{name}.{attr}\t{}", serialize(&t)));
                }
            }
        }
        for (fqn, defs) in &self.stubs.functions {
            if !keep(fqn) {
                continue;
            }
            if let Some(parameters) = positional_parameters(defs) {
                out.insert(format!("P\t{fqn}\t{}", parameters.join("\t")));
            }
            let module = self
                .stubs
                .module(fqn.rsplit_once('.').map_or("", |(m, _)| m));
            let Some(module) = module else { continue };
            let alts = self.result(defs, self.scope(None, module), false, true);
            if !alts.is_empty() {
                out.insert(format!("F\t{fqn}\tf\t{}", alts.join("\t")));
            }
        }
        for (fqn, annotations) in &self.stubs.variables {
            if !keep(fqn) {
                continue;
            }
            let module = self
                .stubs
                .module(fqn.rsplit_once('.').map_or("", |(m, _)| m));
            let Some(module) = module else { continue };
            let scope = self.scope(None, module);
            let t = union(
                annotations
                    .iter()
                    .map(|a| convert.annotation(Some(a), scope))
                    .collect(),
            );
            if !matches!(t, T::Unknown | T::None | T::Never) {
                out.insert(format!("V\t{fqn}\t{}", serialize(&t)));
            }
        }
        out.into_iter().collect()
    }
}

fn params_of<'a>(d: &FuncDef<'a>) -> Vec<&'a ParameterWithDefault> {
    let p = &d.node.parameters;
    p.posonlyargs.iter().chain(p.args.iter()).collect()
}

/// Whether a call binds the definition's first parameter to the receiver.
fn binds_receiver(d: &FuncDef<'_>) -> bool {
    d.kind == 'm' || decorator_names(d.node).contains(&"classmethod")
}

/// The kind and positional parameters of a `P` row, or `None` when the definitions differ.
///
/// Definitions agree when they are of one kind and each one's parameters start the longest
/// one's: an overload taking fewer positions (`getenv(key)`, `getenv(key, default)`) binds the
/// ones it takes alike. A parameter positional-only in one of them is positional-only in the
/// row. A parameter spelled `__name` (not a dunder) is positional-only, as type checkers read
/// the stubs written before PEP 570.
fn positional_parameters(defs: &[FuncDef<'_>]) -> Option<Vec<String>> {
    let mut kinds = BTreeSet::new();
    let mut longest: Vec<&str> = Vec::new();
    let mut positional_only = 0;
    for d in defs {
        let kind = if matches!(d.kind, 'm' | 'c') {
            d.kind
        } else {
            'f'
        };
        kinds.insert(kind);
        let mut params: Vec<&str> = params_of(d)
            .iter()
            .map(|p| p.parameter.name.as_str())
            .collect();
        let mut only = d.node.parameters.posonlyargs.len();
        if binds_receiver(d) {
            if params.is_empty() {
                return None;
            }
            params.remove(0);
            only = only.saturating_sub(1);
        }
        while only < params.len() && is_old_positional_only(params[only]) {
            only += 1;
        }
        let (shorter, longer) = if longest.len() < params.len() {
            (&longest, &params)
        } else {
            (&params, &longest)
        };
        if longer[..shorter.len()] != shorter[..] {
            return None;
        }
        let next = longer.clone();
        longest = next;
        positional_only = positional_only.max(only);
    }
    if kinds.len() != 1 {
        return None;
    }
    let kind = kinds.pop_first()?;
    let mut tokens = vec![kind.to_string()];
    tokens.extend(longest[..positional_only].iter().map(|p| (*p).to_owned()));
    if positional_only > 0 {
        tokens.push("/".to_owned());
    }
    tokens.extend(longest[positional_only..].iter().map(|p| (*p).to_owned()));
    Some(tokens)
}

/// `p<least>-<most>:`, the number of arguments a call passing them all by position passes to
/// the definition `d` (the receiver left out); `<most>` is empty when `d` takes `*args`. `k:`
/// when `d` requires a keyword-only argument, which no such call passes.
fn positions_condition(d: &FuncDef<'_>) -> String {
    if (d.node.parameters.kwonlyargs.iter()).any(|p| p.default.is_none()) {
        return "k:".to_owned();
    }
    let all = params_of(d);
    let defaults = all.iter().filter(|p| p.default.is_some()).count();
    let params = if binds_receiver(d) {
        all.len().saturating_sub(1)
    } else {
        all.len()
    };
    let least = params.saturating_sub(defaults);
    let most = if d.node.parameters.vararg.is_some() {
        String::new()
    } else {
        params.to_string()
    };
    format!("p{least}-{most}:")
}

fn is_old_positional_only(name: &str) -> bool {
    name.starts_with("__") && !name.ends_with("__")
}

/// `s:` for an overload of `__getitem__` taking only a slice, `i:` for one taking none.
fn subscript_condition<'m, 'a>(
    d: &FuncDef<'_>,
    scope: Scope<'_, 'm, 'a>,
    convert: &Converter<'_, 'm, 'a>,
) -> &'static str {
    let params = params_of(d);
    let Some(index) = params.get(1) else {
        return "";
    };
    let t = convert.annotation(index.parameter.annotation.as_deref(), scope);
    let members = match &t {
        T::Union(members) => members.iter().collect::<Vec<_>>(),
        other => vec![other],
    };
    let slices: Vec<bool> = (members.iter())
        .map(|m| matches!(m, T::Cls(name, _) if name == "builtins.slice"))
        .collect();
    if slices.iter().all(|s| *s) {
        return "s:";
    }
    if !slices.iter().any(|s| *s) && t != T::Unknown {
        return "i:";
    }
    ""
}

fn public(fqn: &str) -> bool {
    let module = fqn.rsplit_once('.').map_or("", |(m, _)| m);
    !module.split('.').any(|part| part.starts_with('_'))
}

/// Every exported spelling of each class, function and module variable, by its definition, in
/// the order the definitions are first found.
fn spellings(stubs: &Stubs<'_, '_>) -> Vec<(String, BTreeSet<String>)> {
    let mut found: Vec<(String, BTreeSet<String>)> = Vec::new();
    let mut at: HashMap<String, usize> = HashMap::new();
    let mut add = |target: String, spelling: String| {
        let i = *at.entry(target.clone()).or_insert_with(|| {
            found.push((target, BTreeSet::new()));
            found.len() - 1
        });
        found[i].1.insert(spelling);
    };
    let declared = |target: &str| {
        stubs.classes.contains_key(target)
            || stubs.functions.contains_key(target)
            || stubs.variables.contains_key(target)
    };
    for module in &stubs.modules {
        let mut names: BTreeSet<&String> = module.exported.iter().collect();
        names.extend(module.all_names.iter().flatten());
        for name in names {
            if module.defines(name) {
                continue;
            }
            let Some(bound) = module.bindings.get(name) else {
                continue;
            };
            let target = stubs.definition_past(bound, 1);
            if declared(&target) {
                add(target, format!("{}.{name}", module.name));
            }
        }
        for source in &module.star_from {
            let Some(star) = stubs.module(source) else {
                continue;
            };
            // An empty `__all__` lists the module's names as no `__all__` does, its private
            // ones included, as the script's does.
            let names: BTreeSet<&String> = match &star.all_names {
                Some(all) if !all.is_empty() => all.iter().collect(),
                all => (star.classes.keys())
                    .chain(star.functions.keys())
                    .chain(star.variables.keys())
                    .filter(|name| all.is_some() || !name.starts_with('_'))
                    .collect(),
            };
            for name in names {
                let target = stubs.definition_past(&format!("{source}.{name}"), 1);
                if declared(&target) {
                    add(target, format!("{}.{name}", module.name));
                }
            }
        }
    }
    found
}

fn preferred(definition: &str, names: &BTreeSet<String>) -> String {
    if public(definition) {
        return definition.to_owned();
    }
    let mut candidates: Vec<&String> = names.iter().filter(|n| public(n)).collect();
    candidates.sort_by_key(|n| (n.matches('.').count(), (*n).clone()));
    candidates
        .first()
        .map_or_else(|| definition.to_owned(), |n| (*n).clone())
}

/// Each spelling of a class, and the definition, to the spelling the rows use.
fn canonical_names(stubs: &Stubs<'_, '_>) -> HashMap<String, String> {
    let mut canonical = HashMap::new();
    for (definition, names) in spellings(stubs) {
        if !stubs.classes.contains_key(&definition) {
            continue;
        }
        let chosen = preferred(&definition, &names);
        for name in names.iter().chain(std::iter::once(&definition)) {
            canonical.insert(name.clone(), chosen.clone());
        }
    }
    for fqn in stubs.classes.keys() {
        canonical.entry(fqn.clone()).or_insert_with(|| fqn.clone());
    }
    canonical
}

fn aliases_of_functions_and_variables(stubs: &Stubs<'_, '_>) -> HashMap<String, String> {
    let mut found = HashMap::new();
    for (definition, names) in spellings(stubs) {
        if stubs.functions.contains_key(&definition) || stubs.variables.contains_key(&definition) {
            for name in names.into_iter().filter(|n| *n != definition) {
                found.insert(name, definition.clone());
            }
        }
    }
    found
}
