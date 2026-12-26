//! The types typeshed's stubs declare for call results, attribute reads and module variables,
//! and the positional parameters of functions and methods: the standard library's
//! (`kb/ecosystem/typeshed_stdlib.tsv`) and a few libraries' (`typeshed_thirdparty.tsv`), both
//! written by `scripts/build_typeshed_kb.py` at a pinned typeshed revision. Layer 2 data for the
//! Advisory lane's receiver typing, reached only through
//! [`crate::EffectiveEcosystemKb::stubs`]: the Soundness lane never reads it. Types
//! and signatures only: a library's effects come from the catalog alone.
//!
//! The rows keep their type text as written (the grammar is the script's docstring); the
//! Advisory lane decodes it with the receiver's type arguments.

use rustc_hash::{FxHashMap, FxHashSet};
use std::borrow::Borrow;
use std::hash::Hash;
use std::sync::OnceLock;

const TABLE: &str = include_str!("../../../kb/ecosystem/typeshed_stdlib.tsv");
const THIRD_PARTY: &str = include_str!("../../../kb/ecosystem/typeshed_thirdparty.tsv");
const SKELETONS: &str = include_str!("../../../kb/ecosystem/typeshed_skeletons.tsv");

/// What the declaration reader takes from the standard library's modules and the bundled
/// namespaces' modules when it reads a library's stubs without them: each module's bindings,
/// exports, declared names, class bases and type aliases (`kb/ecosystem/typeshed_skeletons.tsv`,
/// written with the tables above). No lookup of the tables reads it.
pub fn skeletons() -> &'static str {
    SKELETONS
}

/// The declarations of the standard library and of the bundled libraries, each library's
/// decoded on the first lookup of a name under its namespace, so a project importing none of
/// them pays nothing for their rows.
#[derive(Debug, Default)]
pub struct StubTable {
    stdlib: Rows<&'static str>,
    third_party: ThirdParty,
}

/// Where the declarations of a bundled namespace come from (assumption R10): the stubs of
/// `distribution` describe its releases in `range`, at typeshed revision `revision`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StubSource {
    pub namespace: &'static str,
    pub distribution: &'static str,
    pub range: &'static str,
    pub revision: &'static str,
}

/// The bundled namespaces' `D` rows, and their rows, decoded on first use.
#[derive(Debug, Default)]
struct ThirdParty {
    sources: Vec<StubSource>,
    body: &'static str,
    sections: OnceLock<Vec<&'static str>>,
    rows: Vec<OnceLock<Rows<&'static str>>>,
}

impl ThirdParty {
    /// The `D` rows opening `text`; the rows past them are decoded later.
    fn parse(text: &'static str) -> ThirdParty {
        let (header, body) = text.split_at(Self::header_len(text));
        let sources: Vec<StubSource> = (header.lines())
            .filter(|row| !row.starts_with('#'))
            .filter_map(|row| {
                let mut fields = row.split('\t').skip(1);
                Some(StubSource {
                    namespace: fields.next()?,
                    distribution: fields.next()?,
                    range: fields.next()?,
                    revision: fields.next()?,
                })
            })
            .collect();
        let rows = sources.iter().map(|_| OnceLock::new()).collect();
        ThirdParty {
            sources,
            body,
            sections: OnceLock::new(),
            rows,
        }
    }

    /// The length of the comments and `D` rows opening `text`. The builder writes a digest of
    /// the rows there, so the header alone keys caches and no run reads the rows to start.
    fn header_len(text: &str) -> usize {
        (text.split_inclusive('\n'))
            .take_while(|line| line.starts_with('#') || line.starts_with("D\t"))
            .map(str::len)
            .sum()
    }

    /// Which namespace's rows answer for `name`.
    fn position(&self, name: &str) -> Option<usize> {
        let top = name.split('.').next()?;
        self.sources.iter().position(|s| s.namespace == top)
    }

    fn rows(&self, at: usize) -> &Rows<&'static str> {
        self.rows[at].get_or_init(|| {
            let sections = self.sections.get_or_init(|| self.split_sections());
            Rows::parse(sections[at], |s| s)
        })
    }

    /// Each namespace's run of rows: a row belongs to the namespace of its name.
    fn split_sections(&self) -> Vec<&'static str> {
        let body = self.body;
        let mut sections = vec![""; self.sources.len()];
        let (mut start, mut offset, mut current) = (0, 0, None);
        for line in body.split_inclusive('\n') {
            let name = line.split('\t').nth(1).unwrap_or("");
            let at = self.position(name);
            if at != current {
                if let Some(c) = current {
                    sections[c] = &body[start..offset];
                }
                (start, current) = (offset, at);
            }
            offset += line.len();
        }
        if let Some(c) = current {
            sections[c] = &body[start..offset];
        }
        sections
    }
}

/// One table's rows by name: `S` borrows the embedded text, or owns text read at run time.
#[derive(Debug)]
struct Rows<S> {
    aliases: FxHashMap<S, S>,
    bases: FxHashMap<S, S>,
    calls: FxHashMap<S, S>,
    metaclasses: FxHashMap<S, S>,
    reads: FxHashMap<S, S>,
    signatures: FxHashMap<S, S>,
    variables: FxHashMap<S, S>,
    /// The classes a method or attribute row is of: a class deriving from `object` alone has
    /// no class row.
    classes: FxHashSet<S>,
}

impl<S> Default for Rows<S> {
    fn default() -> Self {
        Rows {
            aliases: FxHashMap::default(),
            bases: FxHashMap::default(),
            calls: FxHashMap::default(),
            metaclasses: FxHashMap::default(),
            reads: FxHashMap::default(),
            signatures: FxHashMap::default(),
            variables: FxHashMap::default(),
            classes: FxHashSet::default(),
        }
    }
}

/// A kind of row, by its tag.
#[derive(Debug, Clone, Copy)]
enum Tag {
    Alias,
    Base,
    Call,
    Metaclass,
    Read,
    Signature,
    Variable,
}

/// The rows of one layer of declarations: the embedded tables' or rows read at run time.
#[derive(Debug, Clone, Copy)]
pub struct StubRows<'t>(RowsOf<'t>);

#[derive(Debug, Clone, Copy)]
enum RowsOf<'t> {
    Embedded(&'t Rows<&'static str>),
    Owned(&'t Rows<Box<str>>),
}

impl<'t> StubRows<'t> {
    fn get(self, tag: Tag, key: &str) -> Option<&'t str> {
        match self.0 {
            RowsOf::Embedded(rows) => rows.map(tag).get(key).copied(),
            RowsOf::Owned(rows) => rows.map(tag).get(key).map(|v| &**v),
        }
    }

    fn has(self, tag: Tag, key: &str) -> bool {
        self.get(tag, key).is_some()
    }

    /// The names whose alias row gives `class`.
    fn aliases_of(self, class: &str) -> Vec<String> {
        fn giving<S: Borrow<str>>(rows: &Rows<S>, class: &str) -> Vec<String> {
            (rows.aliases.iter())
                .filter(|(_, named)| (*named).borrow() == class)
                .map(|(alias, _)| alias.borrow().to_owned())
                .collect()
        }
        match self.0 {
            RowsOf::Embedded(rows) => giving(rows, class),
            RowsOf::Owned(rows) => giving(rows, class),
        }
    }

    fn has_members_of(self, class: &str) -> bool {
        match self.0 {
            RowsOf::Embedded(rows) => rows.classes.contains(class),
            RowsOf::Owned(rows) => rows.classes.contains(class),
        }
    }
}

/// Where the rows answering for a name come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TypeOrigin<'t> {
    /// typeshed's standard-library stubs, embedded.
    Stdlib,
    /// The stubs of a library heki bundles, embedded.
    Bundled(&'t StubSource),
    /// Declarations read at run time from an input the project names.
    Configured,
}

/// What the stubs declare a call returns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StubCall<'t> {
    pub kind: StubKind,
    results: &'t str,
}

/// What a call row declares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StubKind {
    /// A module function.
    Function,
    /// An instance method, which binds the instance it is called on.
    Method,
    /// A class or static method, which a call through the class object binds no instance to.
    OnClass,
}

impl<'t> StubCall<'t> {
    /// The declared results of the overloads, each with its subscript condition (`i:`, `s:`)
    /// if any; a call gives one of them.
    pub fn results(&self) -> impl Iterator<Item = &'t str> + use<'t> {
        self.results.split('\t')
    }
}

/// A member found along a class's MRO: `base` is the MRO entry that declares it (in the type
/// parameters of the class looked up), `None` for the class itself; `origin` is where the row
/// found comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StubMember<'t, T> {
    pub base: Option<&'t str>,
    pub found: T,
    pub origin: TypeOrigin<'t>,
}

impl<S: Borrow<str> + Eq + Hash> Rows<S> {
    fn parse<'a>(text: &'a str, own: impl Fn(&'a str) -> S) -> Rows<S> {
        let mut table = Rows::default();
        for line in text.lines().filter(|l| !l.starts_with('#')) {
            let Some((tag, rest)) = line.split_once('\t') else {
                continue;
            };
            if tag == "P" {
                let (name, value) = rest.split_once('\t').unwrap_or((rest, ""));
                table.note_member(tag, name, value, &own);
                table.signatures.insert(own(name), own(value));
                continue;
            }
            let Some((name, value)) = rest.split_once('\t') else {
                continue;
            };
            table.note_member(tag, name, value, &own);
            let rows = match tag {
                "A" => &mut table.aliases,
                "C" => &mut table.bases,
                "F" => &mut table.calls,
                "M" => &mut table.metaclasses,
                "R" => &mut table.reads,
                "V" => &mut table.variables,
                _ => continue,
            };
            rows.insert(own(name), own(value));
        }
        table
    }

    /// Notes the class of a method row (`F` or `P` of kind `m` or `c`) or an attribute row (`R`).
    fn note_member<'a>(
        &mut self,
        tag: &str,
        name: &'a str,
        value: &str,
        own: &impl Fn(&'a str) -> S,
    ) {
        let method =
            matches!(tag, "F" | "P") && matches!(value.split('\t').next(), Some("m" | "c"));
        if (method || tag == "R")
            && let Some((class, _)) = name.rsplit_once('.')
        {
            self.classes.insert(own(class));
        }
    }

    fn map(&self, tag: Tag) -> &FxHashMap<S, S> {
        match tag {
            Tag::Alias => &self.aliases,
            Tag::Base => &self.bases,
            Tag::Call => &self.calls,
            Tag::Metaclass => &self.metaclasses,
            Tag::Read => &self.reads,
            Tag::Signature => &self.signatures,
            Tag::Variable => &self.variables,
        }
    }

    fn keys(&self) -> impl Iterator<Item = &str> {
        [
            &self.aliases,
            &self.bases,
            &self.calls,
            &self.metaclasses,
            &self.reads,
            &self.signatures,
            &self.variables,
        ]
        .into_iter()
        .flat_map(|rows| rows.keys().map(Borrow::borrow))
    }
}

/// Rows in the builder's grammar read at run time, owning their text, answering for the
/// top-level namespaces their names start with.
#[derive(Debug, Default)]
pub struct OwnedStubTable {
    namespaces: FxHashSet<Box<str>>,
    rows: Rows<Box<str>>,
}

impl OwnedStubTable {
    /// The rows of `text`, one per line, as [`StubTable`]'s embedded text holds them.
    pub fn parse(text: &str) -> OwnedStubTable {
        let rows = Rows::parse(text, Box::from);
        let namespaces = (rows.keys())
            .filter_map(|name| name.split('.').next())
            .map(Box::from)
            .collect();
        OwnedStubTable { namespaces, rows }
    }

    /// Whether these rows answer for `name`: its top-level namespace is one they hold.
    pub fn answers_for(&self, name: &str) -> bool {
        name.split('.')
            .next()
            .is_some_and(|top| self.namespaces.contains(top))
    }

    pub fn rows(&self) -> StubRows<'_> {
        StubRows(RowsOf::Owned(&self.rows))
    }
}

/// Whether a name the stubs or the catalog join to a class is that class at run time. They also
/// join names of other objects: `typing.Pattern` is an alias object for annotations, not
/// `re.Pattern`, and `multiprocessing.Queue` a method making a `multiprocessing.queues.Queue`.
pub(crate) fn names_a_class(name: &str) -> bool {
    !matches!(
        name.rsplit_once('.'),
        Some(("typing" | "typing_extensions", _))
            | Some(("multiprocessing", "JoinableQueue" | "Queue" | "SimpleQueue"))
    )
}

/// Lookups over layers of rows: each name is answered by the one layer [`StubLayers::layer`]
/// picks for it, and a class's MRO may cross into other layers (a configured class with a
/// standard-library base).
pub trait StubLayers {
    /// The rows answering for `name`, and where they come from.
    fn layer(&self, name: &str) -> (StubRows<'_>, TypeOrigin<'_>);

    /// The spelling the rows use for the class or function `name` (a re-export, or a class's
    /// definition in a private module, names it otherwise).
    fn canonical<'a>(&'a self, name: &'a str) -> &'a str {
        self.layer(name).0.get(Tag::Alias, name).unwrap_or(name)
    }

    /// The classes after the library class `class` along its MRO, as its class row lists them
    /// (type arguments dropped), or `None` when the rows hold no class of that name.
    fn class_mro(&self, class: &str) -> Option<Vec<&str>> {
        let class = self.canonical(class);
        let bases = self.layer(class).0.get(Tag::Base, class)?;
        Some(
            (bases.split('\t'))
                .map(|base| base.split_once('[').map_or(base, |(head, _)| head))
                .collect(),
        )
    }

    /// The metaclass a definition of the library class `class` names, `typing._ProtocolMeta` for
    /// a protocol, as its metaclass row gives it: `None` for one made by the metaclass of its
    /// bases.
    fn metaclass(&self, class: &str) -> Option<&str> {
        let class = self.canonical(class);
        self.layer(class).0.get(Tag::Metaclass, class)
    }

    /// Whether the rows hold the class `class`: its class row, or a row of a method or an
    /// attribute of it.
    fn holds_class(&self, class: &str) -> bool {
        let class = self.canonical(class);
        let rows = self.layer(class).0;
        rows.has(Tag::Base, class) || rows.has_members_of(class)
    }

    /// Every name the rows join to the class `name` names, its own included: those a re-export or
    /// an assignment gives it (`json.JSONDecoder` of `json.decoder.JSONDecoder`), and some of
    /// other objects ([`names_a_class`]). Nothing for a name that is no class: an alias row of a
    /// function may stand for another platform's (`ntpath.join` of `posixpath.join`).
    fn class_names(&self, name: &str) -> Vec<String> {
        if !self.holds_class(name) {
            return Vec::new();
        }
        let class = self.canonical(name);
        let mut names = self.layer(name).0.aliases_of(class);
        names.push(class.to_owned());
        names
    }

    /// The library class whose members an instance of `class` has: `class` itself, or the
    /// library class it is a state of when the layers know one (a catalog class:
    /// `zipfile.ZipFile(path)`, a `zipfile.ZipFile` opened on a path).
    fn instance_class<'a>(&'a self, class: &'a str) -> &'a str {
        class
    }

    /// What calling the module function `fqn` returns.
    fn function(&self, fqn: &str) -> Option<StubCall<'_>> {
        call_row(self, self.canonical(fqn))
    }

    /// What calling the method `name` on an instance (or the class object) of `class` returns,
    /// from the first class along its MRO that declares it.
    fn method(&self, class: &str, name: &str) -> Option<StubMember<'_, StubCall<'_>>> {
        along_mro(self, class, name, |key| call_row(self, key))
    }

    /// What reading the attribute or property `name` on an instance of `class` gives.
    fn attribute(&self, class: &str, name: &str) -> Option<StubMember<'_, &str>> {
        along_mro(self, class, name, |key| {
            self.layer(key).0.get(Tag::Read, key)
        })
    }

    /// The row of the positional parameters of the method `name` on an instance of `class`, from
    /// the first class along its MRO that declares it (`m\tpos\twhence\t/`: the kind, the
    /// names without the receiver, `/` after the positional-only ones): `None` when that class
    /// declares it without such a row (an attribute, a method whose definitions name a position
    /// differently).
    fn positions(&self, class: &str, name: &str) -> Option<StubMember<'_, &str>> {
        along_mro(self, class, name, |key| {
            self.layer(key).0.get(Tag::Signature, key)
        })
    }

    /// Where the rows of the module function or variable `fqn` come from, under any spelling
    /// that re-exports it.
    fn origin_of(&self, fqn: &str) -> TypeOrigin<'_> {
        self.layer(self.canonical(fqn)).1
    }

    /// The type the module variable `fqn` (`sys.stdout`) is annotated with, under any spelling
    /// that re-exports it.
    fn variable(&self, fqn: &str) -> Option<&str> {
        let fqn = self.canonical(fqn);
        self.layer(fqn).0.get(Tag::Variable, fqn)
    }

    /// Whether the stubs declare a member `name` of any kind (a method, an attribute, a
    /// property) on `class` or along its MRO.
    fn declares(&self, class: &str, name: &str) -> bool {
        let bound = |key: &str| {
            let rows = self.layer(key).0;
            (rows.has(Tag::Call, key) || rows.has(Tag::Read, key) || rows.has(Tag::Signature, key))
                .then_some(())
        };
        along_mro(self, class, name, bound).is_some()
    }
}

fn call_row<'t, L: StubLayers + ?Sized>(layers: &'t L, key: &str) -> Option<StubCall<'t>> {
    let (kind, results) = layers.layer(key).0.get(Tag::Call, key)?.split_once('\t')?;
    Some(StubCall {
        kind: stub_kind(kind),
        results,
    })
}

/// The first of `class` and its MRO entries declaring `name`, looked up with `row`. A class or
/// a base that declares `name` as the other kind of member (a method where an attribute is
/// asked for) ends the walk: the name is bound there.
fn along_mro<'t, L: StubLayers + ?Sized, T>(
    layers: &'t L,
    class: &str,
    name: &str,
    row: impl Fn(&str) -> Option<T>,
) -> Option<StubMember<'t, T>> {
    let class = layers.canonical(layers.instance_class(class));
    let declared = |owner: &str| {
        let key = [owner, ".", name].concat();
        let (rows, origin) = layers.layer(&key);
        let bound = rows.has(Tag::Call, &key)
            || rows.has(Tag::Read, &key)
            || rows.has(Tag::Signature, &key);
        (bound, row(&key), origin)
    };
    match declared(class) {
        (_, Some(found), origin) => {
            return Some(StubMember {
                base: None,
                found,
                origin,
            });
        }
        (true, None, _) => return None,
        (false, None, _) => {}
    }
    let bases = layers.layer(class).0.get(Tag::Base, class)?;
    for base in bases.split('\t') {
        let owner = base.split_once('[').map_or(base, |(head, _)| head);
        // A base is spelled by its definition module; its rows use the public name.
        match declared(layers.canonical(owner)) {
            (_, Some(found), origin) => {
                return Some(StubMember {
                    base: Some(base),
                    found,
                    origin,
                });
            }
            (true, None, _) => return None,
            (false, None, _) => {}
        }
    }
    None
}

impl StubTable {
    /// The stubs of the standard library and of the bundled libraries, which every project
    /// reads alike ([`crate::EffectiveEcosystemKb::stubs`]).
    pub fn embedded() -> &'static StubTable {
        static PARSED: OnceLock<StubTable> = OnceLock::new();
        PARSED.get_or_init(|| StubTable::parse(TABLE, THIRD_PARTY))
    }

    /// The digest inputs of the embedded tables: the bundled libraries' header carries the
    /// digest of their rows.
    pub(crate) fn texts() -> [&'static str; 2] {
        [TABLE, &THIRD_PARTY[..ThirdParty::header_len(THIRD_PARTY)]]
    }

    fn parse(stdlib: &'static str, third_party: &'static str) -> StubTable {
        StubTable {
            stdlib: Rows::parse(stdlib, |s| s),
            third_party: ThirdParty::parse(third_party),
        }
    }

    /// Where the declarations of `name` come from, when a bundled library's stubs declare it;
    /// `None` for the standard library's.
    pub fn source(&self, name: &str) -> Option<&StubSource> {
        self.third_party
            .position(name)
            .map(|at| &self.third_party.sources[at])
    }

    /// The bundled namespaces, in the order of their rows.
    pub fn bundled(&self) -> &[StubSource] {
        &self.third_party.sources
    }
}

impl StubLayers for StubTable {
    /// Its bundled namespace's rows, else the standard library's.
    fn layer(&self, name: &str) -> (StubRows<'_>, TypeOrigin<'_>) {
        match self.third_party.position(name) {
            Some(at) => (
                StubRows(RowsOf::Embedded(self.third_party.rows(at))),
                TypeOrigin::Bundled(&self.third_party.sources[at]),
            ),
            None => (StubRows(RowsOf::Embedded(&self.stdlib)), TypeOrigin::Stdlib),
        }
    }
}

fn stub_kind(tag: &str) -> StubKind {
    match tag {
        "f" => StubKind::Function,
        "c" => StubKind::OnClass,
        _ => StubKind::Method,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table() -> StubTable {
        StubTable::parse(
            concat!(
                "# header\n",
                "A\tm.Public\tm._impl.Base\n",
                "C\tm.Child\tm._impl.Base[~0, builtins.int]\n",
                "F\tm._impl.Base.get\tm\t~1\n",
                "F\tm._impl.Base.make\tc\tSelf\n",
                "F\tm.Child.items\tm\ti:~0\ts:Self\n",
                "F\tm.load\tf\tbuiltins.str\n",
                "R\tm._impl.Base.size\tbuiltins.int\n",
                "R\tm.Child.get\tbuiltins.str\n",
                "P\tm._impl.Base.get\tm\tkey\t/\tdefault\n",
                "P\tm.load\tf\n",
                "V\tm._impl.out\tm.Child\n",
                "A\tm.out\tm._impl.out\n",
                "bad line\n",
                "F\tm.no_kind\n",
                "Z\tm.unknown_tag\tvalue\n",
            ),
            concat!(
                "# header\n",
                "D\tlib\tlib-dist\t==1.*\trev\n",
                "D\tother\tother-dist\t~=2.0\trev\n",
                "D\tunused\tunused-dist\t==3\trev\n",
                "A\tlib.Error\tlib._impl.Error\n",
                "A\tlib.Base\tm._impl.Base\n",
                "C\tlib._impl.Error\tm.Child\n",
                "F\tlib.parse\tf\tm.Child\n",
                "V\tlib.default\tlib._impl.Error\n",
                "F\tother.make\tf\tlib._impl.Error\n",
            ),
        )
    }

    #[test]
    fn rows_are_found_by_spelling_and_along_the_mro() {
        let t = table();
        assert_eq!(t.canonical("m.Public"), "m._impl.Base");
        assert_eq!(t.canonical("m.Other"), "m.Other");
        let load = t.function("m.load").unwrap();
        assert_eq!(load.kind, StubKind::Function);
        assert_eq!(load.results().collect::<Vec<_>>(), ["builtins.str"]);
        assert!(t.function("m.missing").is_none());
        let items = t.method("m.Child", "items").unwrap();
        assert_eq!(items.base, None);
        assert_eq!(
            items.found.results().collect::<Vec<_>>(),
            ["i:~0", "s:Self"]
        );
        let make = t.method("m.Child", "make").unwrap();
        assert_eq!(make.base, Some("m._impl.Base[~0, builtins.int]"));
        assert_eq!(make.found.kind, StubKind::OnClass);
        assert_eq!(items.found.kind, StubKind::Method);
        let size = t.attribute("m.Child", "size").unwrap();
        assert_eq!(size.found, "builtins.int");
        assert_eq!(t.attribute("m.Public", "size").unwrap().base, None);
        // `Child` binds `get` as an attribute: the base's method is not reached, and the other
        // way round for `items`.
        assert!(t.method("m.Child", "get").is_none());
        assert!(t.attribute("m.Child", "items").is_none());
        assert!(t.method("m.Child", "missing").is_none());
        assert!(t.method("m.Unknown", "get").is_none());
        // A class row, a method row (`m._impl.Base` has no class row) or an attribute row holds
        // a class. A module function's rows hold none.
        assert!(t.holds_class("m.Child"));
        assert!(t.holds_class("m.Public"));
        assert!(!t.holds_class("m.Unknown"));
        assert!(t.class_names("m.Unknown").is_empty());
        assert!(!t.holds_class("m"));
        assert_eq!(t.variable("m.out"), Some("m.Child"));
        assert_eq!(t.variable("m._impl.out"), Some("m.Child"));
        assert_eq!(t.variable("m.load"), None);
    }

    /// A bundled namespace's rows answer for its names, with its source; a class it declares
    /// finds members along bases the standard library declares, and a name it re-exports from
    /// the standard library reaches that table's rows.
    #[test]
    fn bundled_namespaces_answer_for_their_names() {
        let t = table();
        assert!(t.third_party.rows.iter().all(|r| r.get().is_none()));
        assert_eq!(t.canonical("lib.Error"), "lib._impl.Error");
        let source = t.source("lib.parse").unwrap();
        assert_eq!(
            (source.distribution, source.range, source.revision),
            ("lib-dist", "==1.*", "rev")
        );
        assert_eq!(t.source("m.load"), None);
        assert!(t.third_party.rows[1].get().is_none());
        assert_eq!(
            t.function("lib.parse")
                .unwrap()
                .results()
                .collect::<Vec<_>>(),
            ["m.Child"]
        );
        let items = t.method("lib.Error", "items").unwrap();
        assert_eq!(items.base, Some("m.Child"));
        assert_eq!(
            t.method("lib.Base", "make").unwrap().found.kind,
            StubKind::OnClass
        );
        assert_eq!(t.variable("lib.default"), Some("lib._impl.Error"));
        assert!(t.function("other.make").is_some());
        assert!(t.function("unused.anything").is_none());
        assert!(t.function("lib.missing").is_none());
    }

    /// Rows read at run time answer for their namespaces before the embedded ones, and find
    /// members along a base the standard library declares, each row with its origin.
    #[test]
    fn owned_rows_answer_for_their_namespaces() {
        struct Layers(OwnedStubTable, StubTable);
        impl StubLayers for Layers {
            fn layer(&self, name: &str) -> (StubRows<'_>, TypeOrigin<'_>) {
                if self.0.answers_for(name) {
                    return (self.0.rows(), TypeOrigin::Configured);
                }
                self.1.layer(name)
            }
        }
        let owned = OwnedStubTable::parse(concat!(
            "C\tcfg.Box\tm.Child\n",
            "A\tcfg.Alias\tcfg.Box\n",
            "F\tcfg.Box.open\tm\tcfg.Box\n",
            "F\tlib.parse\tf\tcfg.Box\n",
            "V\tcfg.default\tcfg.Box\n",
            "P\tcfg.load\tf\tpath\n",
            "R\tcfg.Plain.size\tbuiltins.int\n",
        ));
        assert!(owned.answers_for("cfg.anything") && owned.answers_for("lib.parse"));
        assert!(!owned.answers_for("m.Child"));
        let t = Layers(owned, table());
        let open = t.method("cfg.Alias", "open").unwrap();
        assert_eq!((open.base, open.origin), (None, TypeOrigin::Configured));
        assert!(t.holds_class("cfg.Alias") && t.holds_class("cfg.Plain"));
        assert!(!t.holds_class("cfg.load"));
        assert_eq!(t.class_names("cfg.Box"), ["cfg.Alias", "cfg.Box"]);
        assert!(t.class_names("cfg.load").is_empty());
        let items = t.method("cfg.Box", "items").unwrap();
        assert_eq!(
            (items.base, items.origin),
            (Some("m.Child"), TypeOrigin::Stdlib)
        );
        assert_eq!(
            t.function("lib.parse")
                .unwrap()
                .results()
                .collect::<Vec<_>>(),
            ["cfg.Box"]
        );
        assert_eq!(t.variable("cfg.default"), Some("cfg.Box"));
        assert!(matches!(t.layer("lib.Error").1, TypeOrigin::Configured));
        assert!(t.method("lib.Error", "items").is_none());
        assert!(matches!(t.1.layer("lib.Error").1, TypeOrigin::Bundled(s) if s.namespace == "lib"));
        assert_eq!(t.1.bundled().len(), 3);
    }

    #[test]
    fn the_embedded_tables_have_a_section_per_bundled_namespace() {
        let t = StubTable::embedded();
        let third_party = &t.third_party;
        assert_eq!(third_party.sources.len(), third_party.rows.len());
        for (at, source) in third_party.sources.iter().enumerate() {
            let section = third_party.split_sections()[at];
            assert!(
                section.lines().all(|l| l
                    .split('\t')
                    .nth(1)
                    .unwrap()
                    .starts_with(source.namespace)),
                "{}",
                source.namespace
            );
            assert!(!section.is_empty(), "{}", source.namespace);
        }
        let parse = t.function("dateutil.parser.isoparse").unwrap();
        assert_eq!(parse.results().collect::<Vec<_>>(), ["datetime.datetime"]);
        assert_eq!(
            t.source("dateutil.parser").unwrap().distribution,
            "python-dateutil"
        );
    }

    #[test]
    fn the_embedded_table_types_builtin_methods() {
        let t = StubTable::embedded();
        let strip = t.method("builtins.str", "strip").unwrap();
        assert_eq!(strip.found.results().collect::<Vec<_>>(), ["builtins.str"]);
        assert!(
            t.method("builtins.bool", "bit_length")
                .unwrap()
                .base
                .is_some()
        );
        assert_eq!(t.variable("sys.stdout"), Some("typing.TextIO"));
    }
}
