//! The types typeshed's stubs declare for call results, attribute reads and module variables,
//! and the positional parameters of functions and methods: the standard library's
//! (`kb/ecosystem/typeshed_stdlib.tsv`) and a few libraries' (`typeshed_thirdparty.tsv`), both
//! written by `scripts/build_typeshed_kb.py` at a pinned typeshed revision. Layer 2 data for the
//! Advisory lane's receiver typing, reached only through
//! [`crate::EffectiveEcosystemKb::stubs`]: the Soundness lane never reads it (ADR-004). Types
//! and signatures only: a library's effects come from the catalog alone (ADR-005).
//!
//! The rows keep their type text as written (the grammar is the script's docstring); the
//! Advisory lane decodes it with the receiver's type arguments.

use std::collections::HashMap;
use std::sync::OnceLock;

const TABLE: &str = include_str!("../../../kb/ecosystem/typeshed_stdlib.tsv");
const THIRD_PARTY: &str = include_str!("../../../kb/ecosystem/typeshed_thirdparty.tsv");

/// The declarations of the standard library and of the bundled libraries, each library's
/// decoded on the first lookup of a name under its namespace, so a project importing none of
/// them pays nothing for their rows.
#[derive(Debug, Default)]
pub struct StubTable {
    stdlib: Rows,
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
    rows: Vec<OnceLock<Rows>>,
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

    fn rows(&self, at: usize) -> &Rows {
        self.rows[at].get_or_init(|| {
            let sections = self.sections.get_or_init(|| self.split_sections());
            Rows::parse(sections[at])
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

/// One table's rows by name, borrowing the embedded text.
#[derive(Debug, Default)]
struct Rows {
    aliases: HashMap<&'static str, &'static str>,
    bases: HashMap<&'static str, &'static str>,
    calls: HashMap<&'static str, &'static str>,
    reads: HashMap<&'static str, &'static str>,
    signatures: HashMap<&'static str, &'static str>,
    variables: HashMap<&'static str, &'static str>,
}

/// What the stubs declare a call returns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StubCall {
    pub kind: StubKind,
    results: &'static str,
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

/// The positional parameters the stubs declare for a function or method, the receiver of an
/// instance or class method left out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StubSignature {
    pub kind: StubKind,
    /// The names, tab separated, with `/` after the positional-only ones.
    params: &'static str,
}

impl StubSignature {
    /// The positional parameter at `position`.
    pub fn positional(&self, position: usize) -> Option<&'static str> {
        self.names().nth(position)
    }

    /// The position of the parameter the keyword `name` binds: none for a positional-only one,
    /// which a keyword never binds, nor for a name that is no positional parameter.
    pub fn keyword_position(&self, name: &str) -> Option<usize> {
        let positional_only = self.params.split('\t').position(|t| t == "/").unwrap_or(0);
        self.names()
            .position(|n| n == name)
            .filter(|&p| p >= positional_only)
    }

    /// The positional parameters, in order.
    pub fn names(&self) -> impl Iterator<Item = &'static str> {
        self.params
            .split('\t')
            .filter(|t| !t.is_empty() && *t != "/")
    }
}

impl StubCall {
    /// The declared results of the overloads, each with its subscript condition (`i:`, `s:`)
    /// if any; a call gives one of them.
    pub fn results(&self) -> impl Iterator<Item = &'static str> {
        self.results.split('\t')
    }
}

/// A member found along a class's MRO: `base` is the MRO entry that declares it (in the type
/// parameters of the class looked up), `None` for the class itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StubMember<T> {
    pub base: Option<&'static str>,
    pub found: T,
}

impl Rows {
    fn parse(text: &'static str) -> Rows {
        let mut table = Rows::default();
        for line in text.lines().filter(|l| !l.starts_with('#')) {
            let Some((tag, rest)) = line.split_once('\t') else {
                continue;
            };
            if tag == "P" {
                let (name, value) = rest.split_once('\t').unwrap_or((rest, ""));
                table.signatures.insert(name, value);
                continue;
            }
            let Some((name, value)) = rest.split_once('\t') else {
                continue;
            };
            let rows = match tag {
                "A" => &mut table.aliases,
                "C" => &mut table.bases,
                "F" => &mut table.calls,
                "R" => &mut table.reads,
                "V" => &mut table.variables,
                _ => continue,
            };
            rows.insert(name, value);
        }
        table
    }
}

impl StubTable {
    pub(crate) fn embedded() -> &'static StubTable {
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
            stdlib: Rows::parse(stdlib),
            third_party: ThirdParty::parse(third_party),
        }
    }

    /// The rows answering for `name`: its bundled namespace's, else the standard library's.
    fn rows(&self, name: &str) -> &Rows {
        match self.third_party.position(name) {
            Some(at) => self.third_party.rows(at),
            None => &self.stdlib,
        }
    }

    /// Where the declarations of `name` come from, when a bundled library's stubs declare it;
    /// `None` for the standard library's.
    pub fn source(&self, name: &str) -> Option<&StubSource> {
        self.third_party
            .position(name)
            .map(|at| &self.third_party.sources[at])
    }

    /// The spelling the table uses for the class or function `name` (a re-export, or a class's
    /// definition in a private module, names it otherwise).
    pub fn canonical<'a>(&self, name: &'a str) -> &'a str {
        self.rows(name).aliases.get(name).copied().unwrap_or(name)
    }

    /// What calling the module function `fqn` returns.
    pub fn function(&self, fqn: &str) -> Option<StubCall> {
        self.call_row(self.canonical(fqn))
    }

    /// What calling the method `name` on an instance (or the class object) of `class` returns,
    /// from the first class along its MRO that declares it.
    pub fn method(&self, class: &str, name: &str) -> Option<StubMember<StubCall>> {
        self.along_mro(class, name, |key| self.call_row(key))
    }

    /// What reading the attribute or property `name` on an instance of `class` gives.
    pub fn attribute(&self, class: &str, name: &str) -> Option<StubMember<&'static str>> {
        self.along_mro(class, name, |key| self.rows(key).reads.get(key).copied())
    }

    /// The type the module variable `fqn` (`sys.stdout`) is annotated with, under any spelling
    /// that re-exports it.
    pub fn variable(&self, fqn: &str) -> Option<&'static str> {
        let fqn = self.canonical(fqn);
        self.rows(fqn).variables.get(fqn).copied()
    }

    /// The positional parameters of the library function or method `symbol`: a module
    /// function's, or the method's of the first class along the MRO declaring it.
    pub fn signature(&self, symbol: &str) -> Option<StubSignature> {
        let row = |key: &str| {
            let value = *self.rows(key).signatures.get(key)?;
            let (kind, params) = value.split_once('\t').unwrap_or((value, ""));
            Some(StubSignature {
                kind: stub_kind(kind),
                params,
            })
        };
        if let Some(found) = row(self.canonical(symbol)) {
            return Some(found);
        }
        let (class, name) = symbol.rsplit_once('.')?;
        self.along_mro(class, name, row).map(|member| member.found)
    }

    /// Whether the stubs declare a member `name` of any kind (a method, an attribute, a
    /// property) on `class` or along its MRO.
    pub fn declares(&self, class: &str, name: &str) -> bool {
        let bound = |key: &str| {
            let rows = self.rows(key);
            (rows.calls.contains_key(key)
                || rows.reads.contains_key(key)
                || rows.signatures.contains_key(key))
            .then_some(())
        };
        self.along_mro(class, name, bound).is_some()
    }

    fn call_row(&self, key: &str) -> Option<StubCall> {
        let (kind, results) = self.rows(key).calls.get(key)?.split_once('\t')?;
        Some(StubCall {
            kind: stub_kind(kind),
            results,
        })
    }

    /// The first of `class` and its MRO entries declaring `name`, looked up with `row`. A
    /// class or a base that declares `name` as the other kind of member (a method where an
    /// attribute is asked for) ends the walk: the name is bound there.
    fn along_mro<T>(
        &self,
        class: &str,
        name: &str,
        row: impl Fn(&str) -> Option<T>,
    ) -> Option<StubMember<T>> {
        let class = self.canonical(class);
        let declared = |owner: &str| {
            let key = format!("{owner}.{name}");
            let rows = self.rows(&key);
            let bound = rows.calls.contains_key(key.as_str())
                || rows.reads.contains_key(key.as_str())
                || rows.signatures.contains_key(key.as_str());
            (bound, row(&key))
        };
        match declared(class) {
            (_, Some(found)) => return Some(StubMember { base: None, found }),
            (true, None) => return None,
            (false, None) => {}
        }
        let bases = self.rows(class).bases.get(class)?;
        for base in bases.split('\t') {
            let owner = base.split_once('[').map_or(base, |(head, _)| head);
            // A base is spelled by its definition module; its rows use the public name.
            match declared(self.canonical(owner)) {
                (_, Some(found)) => {
                    return Some(StubMember {
                        base: Some(base),
                        found,
                    });
                }
                (true, None) => return None,
                (false, None) => {}
            }
        }
        None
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
        let get = t.signature("m.Public.get").unwrap();
        assert_eq!(get.kind, StubKind::Method);
        assert_eq!(
            (get.positional(0), get.positional(1)),
            (Some("key"), Some("default"))
        );
        assert_eq!(get.positional(2), None);
        assert_eq!(get.keyword_position("key"), None);
        assert_eq!(get.keyword_position("default"), Some(1));
        let load = t.signature("m.load").unwrap();
        assert_eq!((load.kind, load.positional(0)), (StubKind::Function, None));
        assert!(t.signature("m.Child.get").is_none());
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
