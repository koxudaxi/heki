//! The configuration block `heki recommend` prints: the keys its advice adds, written from the
//! types the configuration loader reads, for the file the project reads its configuration from.
//!
//! The block only adds. An array the configuration already sets (`lint.extend-select`) is
//! written whole, since TOML cannot append to it, with the additions named in a comment. Its
//! contract tables are the one text of each proposed contract: `heki init` writes them as they
//! are.

use heki_env::{ConfigLayout, HekiConfig};
use serde::Serialize;
use std::collections::BTreeMap;
use std::fmt::Write as _;

/// What the advice adds to the configuration.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Additions {
    /// The source roots to set, when the detected ones should be written out with others.
    pub src: Option<Vec<String>>,
    /// Rules to add to `lint.extend-select`.
    pub extend_select: Vec<String>,
    /// Rules that run already, to add to `lint.extend-select` for their heuristic reports, which
    /// a run withholds unless the rule is named.
    pub heuristic_of: Vec<String>,
    /// The contract tables to declare, in the order the block writes them.
    pub contracts: Vec<ProposedContract>,
}

/// A contract table the advice adds: the key of its kind, its keys as TOML lines and as JSON,
/// whether it is ready to enable, and whether it needs the source roots the advice sets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProposedContract {
    /// The key of the contract's kind (`write-owners`), the name of its array of tables.
    pub kind: &'static str,
    lines: String,
    keys: serde_json::Map<String, serde_json::Value>,
    ready: bool,
    needs_src: bool,
}

impl ProposedContract {
    /// The table declaring `entry`, a contract of the kind `kind` keys. `ready`: the trial kept it
    /// with high confidence, so that it can be enabled as it is. `needs_src`: it names its
    /// definitions as only the `src` of the advice names them.
    pub fn of<T: Serialize + Default>(
        kind: &'static str,
        entry: &T,
        ready: bool,
        needs_src: bool,
    ) -> Self {
        Self {
            kind,
            lines: set_lines(entry),
            keys: set_keys(entry),
            ready,
            needs_src,
        }
    }

    /// The table with `note`, which says why the table sets `key`, as a comment after the key's
    /// line. A table that leaves the key out stays as it is.
    pub fn noting(mut self, key: &str, note: &str) -> Self {
        let line_of_key = format!("{key} = ");
        self.lines = (self.lines.lines())
            .map(|line| {
                if line.starts_with(&line_of_key) {
                    format!("{line}  # {note}\n")
                } else {
                    format!("{line}\n")
                }
            })
            .collect();
        self
    }
}

/// The block as TOML, and as the keys and values it sets.
#[derive(Debug, Clone, PartialEq)]
pub struct Block {
    pub toml: String,
    /// The keys `toml` sets in the settings table itself (`src`), without the table's header:
    /// a file that holds the table already takes them below its own header.
    pub settings: String,
    /// The tables of `toml` after those keys that select rules, each with its header.
    pub tables: String,
    /// The contract tables of `toml`, after the others, in its order.
    pub contracts: Vec<ContractTable>,
    pub config: serde_json::Map<String, serde_json::Value>,
}

/// A contract table of the block, as it is written in the configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContractTable {
    /// The table with its header.
    pub toml: String,
    /// Whether the trial kept the contract with high confidence: it reports nothing on the code
    /// as it is, and heki saw all it is about, so it can be enabled as it is.
    pub ready: bool,
    /// Whether it names a definition as only the `src` of the block names it, a file below a
    /// source root the block adds: the table enabled needs `src` enabled too.
    pub needs_src: bool,
}

/// The lines of the keys of `entry` whose values differ from the type's default, those a user
/// writes, in the order of the type's fields.
fn set_lines<T: Serialize + Default>(entry: &T) -> String {
    let lines = |value: &T| {
        inline_arrays_of_tables(&toml::to_string(value).expect("a configuration entry is a table"))
    };
    let default = lines(&T::default());
    lines(entry)
        .lines()
        .filter(|line| !default.lines().any(|d| d == *line))
        .map(|line| format!("{line}\n"))
        .collect()
}

/// `text`, a contract table as `toml` writes it, with each array of tables written inline after
/// the other keys (`scopes = [{ modules = ["pkg.*"], exclude = ["pkg.settings.<module>"] }]`):
/// as `[[scopes]]` sections, its tables would leave the contract's table. A contract has no key
/// holding a table of its own, and the tables of an array hold keys only, each on one line.
fn inline_arrays_of_tables(text: &str) -> String {
    let mut keys = String::new();
    let mut arrays: Vec<(&str, Vec<Vec<&str>>)> = Vec::new();
    let mut in_array = false;
    for line in text.lines().filter(|line| !line.is_empty()) {
        if let Some(key) = line.strip_prefix("[[").and_then(|l| l.strip_suffix("]]")) {
            // The tables of one array are written one after the other.
            if arrays.last().is_none_or(|(k, _)| *k != key) {
                arrays.push((key, Vec::new()));
            }
            (arrays.last_mut())
                .expect("the array just named")
                .1
                .push(Vec::new());
            in_array = true;
            continue;
        }
        in_array &= !line.starts_with('[');
        match arrays.last_mut().filter(|_| in_array) {
            Some((_, held)) => held.last_mut().expect("a table of the array").push(line),
            None => keys.push_str(&format!("{line}\n")),
        }
    }
    for (key, held) in arrays {
        let inline: Vec<String> = (held.iter())
            .map(|lines| format!("{{ {} }}", lines.join(", ")))
            .collect();
        keys.push_str(&format!("{key} = [{}]\n", inline.join(", ")));
    }
    keys
}

/// The keys of `entry` whose values differ from the type's default, as JSON.
pub(super) fn set_keys<T: Serialize + Default>(
    entry: &T,
) -> serde_json::Map<String, serde_json::Value> {
    let object = |value: &T| -> serde_json::Map<String, serde_json::Value> {
        serde_json::from_value(json(value)).expect("a configuration entry is a table")
    };
    let default = object(&T::default());
    object(entry)
        .into_iter()
        .filter(|(key, value)| default.get(key) != Some(value))
        .collect()
}

/// The block that adds `additions` to `current`, the configuration read from a file of `layout`.
pub fn render(additions: &Additions, current: &HekiConfig, layout: ConfigLayout) -> Block {
    let prefix = layout.table_prefix();
    let header = |name: &str| match (prefix, name) {
        (Some(prefix), "") => format!("[{prefix}]"),
        (Some(prefix), name) => format!("[{prefix}.{name}]"),
        (None, name) => format!("[{name}]"),
    };
    let mut settings = String::new();
    let mut tables = String::new();
    let mut config = serde_json::Map::new();
    if let Some(src) = &additions.src {
        let _ = writeln!(settings, "src = {}", array(src));
        config.insert("src".to_owned(), json(src));
    }
    if !additions.extend_select.is_empty() || !additions.heuristic_of.is_empty() {
        let mut whole = current.lint.extend_select.clone();
        let new = |codes: &[String]| -> Vec<String> {
            (codes.iter())
                .filter(|code| !whole.contains(code))
                .cloned()
                .collect()
        };
        let (added, heuristic) = (new(&additions.extend_select), new(&additions.heuristic_of));
        let mut named: Vec<&String> = added.iter().chain(&heuristic).collect();
        named.sort();
        whole.extend(named.into_iter().cloned());
        // Naming a rule that runs already adds only its heuristic reports: the comment says so,
        // so that the line does not read as turning the rule on.
        let what = match (added.as_slice(), heuristic.as_slice()) {
            (added, []) => added.join(", "),
            ([], heuristic) => format!(
                "the heuristic reports of {} (on already)",
                heuristic.join(", ")
            ),
            (added, heuristic) => format!(
                "{}, and the heuristic reports of {} (on already)",
                added.join(", "),
                heuristic.join(", ")
            ),
        };
        separate(&mut tables);
        let _ = writeln!(
            tables,
            "{}\nextend-select = {}  # adds {what}",
            header("lint"),
            array(&whole),
        );
        let mut lint = serde_json::Map::new();
        lint.insert("extend-select".to_owned(), json(&whole));
        config.insert("lint".to_owned(), lint.into());
    }
    let mut contracts = Vec::new();
    let mut arrays: BTreeMap<&str, Vec<serde_json::Value>> = BTreeMap::new();
    for proposed in &additions.contracts {
        contracts.push(ContractTable {
            toml: format!("[{}]\n{}", header(proposed.kind), proposed.lines),
            ready: proposed.ready,
            needs_src: proposed.needs_src,
        });
        (arrays.entry(proposed.kind).or_default())
            .push(serde_json::Value::Object(proposed.keys.clone()));
    }
    for (kind, values) in arrays {
        config.insert(kind.to_owned(), serde_json::Value::Array(values));
    }
    let mut toml = String::new();
    if !settings.is_empty() {
        if prefix.is_some() {
            let _ = writeln!(toml, "{}", header(""));
        }
        toml.push_str(&settings);
    }
    for table in std::iter::once(&tables).chain(contracts.iter().map(|c| &c.toml)) {
        if !table.is_empty() {
            separate(&mut toml);
            toml.push_str(table);
        }
    }
    Block {
        toml,
        settings,
        tables,
        contracts,
        config,
    }
}

/// An array of strings as TOML writes it inline.
fn array(values: &[String]) -> toml::Value {
    toml::Value::try_from(values).expect("strings are TOML values")
}

/// `value` as JSON.
fn json<T: Serialize>(value: &T) -> serde_json::Value {
    serde_json::to_value(value).expect("configuration values are JSON values")
}

/// A blank line before the next table.
fn separate(toml: &mut String) {
    if !toml.is_empty() {
        toml.push('\n');
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use heki_env::{EffectBoundaryRule, ReadOwnerRule, WriteOwnerRule};

    fn write_owner() -> WriteOwnerRule {
        WriteOwnerRule {
            name: "Order.items writers".into(),
            targets: vec!["app.models.Order.items".into()],
            allowed_writers: vec!["app.store".into()],
            unresolved: Some("report".into()),
            ..WriteOwnerRule::default()
        }
    }

    fn read_owner() -> ReadOwnerRule {
        ReadOwnerRule {
            name: "Cache._entries readers".into(),
            targets: vec!["app.cache.Cache._entries".into()],
            allowed_readers: vec!["app.cache".into()],
            ..ReadOwnerRule::default()
        }
    }

    fn boundary() -> EffectBoundaryRule {
        EffectBoundaryRule {
            name: "app.domain without I/O".into(),
            scopes: vec!["app.domain.*".into()],
            forbid: vec!["blocking".into()],
            ..EffectBoundaryRule::default()
        }
    }

    fn additions() -> Additions {
        Additions {
            src: Some(vec!["backend".into(), String::new()]),
            extend_select: vec!["EFF105".into(), "EFF106".into()],
            heuristic_of: Vec::new(),
            contracts: vec![
                ProposedContract::of("write-owners", &write_owner(), true, false),
                ProposedContract::of("read-owners", &read_owner(), false, false),
                ProposedContract::of("effect-boundaries", &boundary(), false, false),
            ],
        }
    }

    /// The configuration in `text`, read as the file `name` of a directory without other files.
    fn parse(name: &str, text: &str) -> HekiConfig {
        let path = std::env::temp_dir()
            .join("heki-block-parse-back")
            .join(name);
        ConfigLayout::of(&path)
            .parse(&path, text, path.parent().unwrap())
            .unwrap()
    }

    /// `text` with `block` merged in as a user would: keys before the first table go first, a
    /// key of a table the file has replaces its line there, and the other tables are appended.
    fn merged(text: &str, block: &str) -> String {
        let mut out = text.to_owned();
        for part in block.trim_end().split("\n\n") {
            let (header, keys) = part.split_once('\n').unwrap_or((part, ""));
            if !header.starts_with('[') {
                out = format!("{part}\n{out}");
            } else if header.starts_with("[[") || !out.contains(&format!("{header}\n")) {
                out.push_str(&format!("\n{part}\n"));
            } else {
                for line in keys.lines() {
                    let key = format!("{} = ", line.split(" = ").next().unwrap());
                    let old = out
                        .lines()
                        .find(|l| l.starts_with(&key))
                        .unwrap()
                        .to_owned();
                    out = out.replace(&old, line);
                }
            }
        }
        out
    }

    #[test]
    fn the_block_parses_back_to_the_additions() {
        for (file, layout, existing, expected_select) in [
            (
                "pyproject.toml",
                ConfigLayout::PyProject,
                "",
                vec!["EFF105", "EFF106"],
            ),
            (
                "heki.toml",
                ConfigLayout::TopLevel,
                "",
                vec!["EFF105", "EFF106"],
            ),
            (
                "pyproject.toml",
                ConfigLayout::PyProject,
                "[project]\nname = \"t\"\n\n[tool.heki.lint]\nextend-select = [\"EFF105\"]\nignore = [\"MUT101\"]\n\n[[tool.heki.write-owners]]\nname = \"old\"\ntargets = [\"a.B.c\"]\n",
                vec!["EFF105", "EFF106"],
            ),
            (
                "heki.toml",
                ConfigLayout::TopLevel,
                "[lint]\nextend-select = [\"MUT108\"]\n",
                vec!["MUT108", "EFF105", "EFF106"],
            ),
        ] {
            let current = parse(file, existing);
            let additions = additions();
            let block = render(&additions, &current, layout);
            let parsed = parse(file, &merged(existing, &block.toml));
            assert_eq!(
                parsed.lint.extend_select, expected_select,
                "{file}:\n{}",
                block.toml
            );
            assert_eq!(parsed.lint.ignore, current.lint.ignore);
            assert_eq!(parsed.src, additions.src);
            assert_eq!(
                parsed.write_owners[current.write_owners.len()..],
                [write_owner()]
            );
            assert_eq!(parsed.read_owners, [read_owner()]);
            assert_eq!(parsed.effect_boundaries, [boundary()]);
            // Each contract table parses back alone, and keeps its mark.
            let alone: Vec<(HekiConfig, bool)> = (block.contracts.iter())
                .map(|t| (parse(file, &t.toml), t.ready))
                .collect();
            assert_eq!(
                (alone.iter())
                    .map(|(c, ready)| (c.write_owners.len(), c.read_owners.len(), *ready))
                    .collect::<Vec<_>>(),
                [(1, 0, true), (0, 1, false), (0, 0, false)]
            );
            assert_eq!(alone[2].0.effect_boundaries, [boundary()]);
            // The JSON form holds the same keys and values.
            let config = serde_json::Value::Object(block.config.clone());
            assert_eq!(
                config["lint"]["extend-select"],
                serde_json::json!(expected_select)
            );
            assert_eq!(config["src"], serde_json::json!(["backend", ""]));
            assert_eq!(
                config["write-owners"][0],
                serde_json::json!({
                    "name": "Order.items writers",
                    "targets": ["app.models.Order.items"],
                    "allowed-writers": ["app.store"],
                    "unresolved": "report",
                })
            );
            assert_eq!(
                config["effect-boundaries"][0]["forbid"],
                serde_json::json!(["blocking"])
            );
        }
    }

    #[test]
    fn the_block_is_written_for_the_file_and_names_what_it_adds() {
        let current = parse(
            "pyproject.toml",
            "[tool.heki.lint]\nextend-select = [\"EFF105\"]\n",
        );
        let only_rules = Additions {
            extend_select: vec!["EFF106".into()],
            ..Additions::default()
        };
        assert_eq!(
            render(&only_rules, &current, ConfigLayout::PyProject).toml,
            "[tool.heki.lint]\nextend-select = [\"EFF105\", \"EFF106\"]  # adds EFF106\n"
        );
        // A rule that runs already is named for its heuristic reports, and the comment says so.
        for (heuristic_of, expected) in [
            (
                vec![],
                "[lint]\nextend-select = [\"EFF106\"]  # adds EFF106\n",
            ),
            (
                vec!["EFF101".to_owned()],
                "[lint]\nextend-select = [\"EFF101\", \"EFF106\"]  # adds EFF106, and the heuristic reports of EFF101 (on already)\n",
            ),
        ] {
            let named = Additions {
                extend_select: vec!["EFF106".into()],
                heuristic_of,
                ..Additions::default()
            };
            let block = render(&named, &HekiConfig::default(), ConfigLayout::TopLevel);
            assert_eq!(block.toml, expected);
        }
        let on_already = Additions {
            heuristic_of: vec!["EFF101".into(), "EFF103".into()],
            ..Additions::default()
        };
        assert_eq!(
            render(&on_already, &HekiConfig::default(), ConfigLayout::TopLevel).toml,
            "[lint]\nextend-select = [\"EFF101\", \"EFF103\"]  # adds the heuristic reports of EFF101, EFF103 (on already)\n"
        );
        let block = render(&additions(), &HekiConfig::default(), ConfigLayout::TopLevel).toml;
        assert!(
            block.starts_with("src = [\"backend\", \"\"]\n\n[lint]\n")
                && block.contains("\n\n[[write-owners]]\nname = \"Order.items writers\"\n")
                && block.ends_with("forbid = [\"blocking\"]\n"),
            "{block}"
        );
        // The keys of the settings table itself come apart from the tables, for a file that
        // holds that table's header already.
        let split = render(
            &additions(),
            &HekiConfig::default(),
            ConfigLayout::PyProject,
        );
        assert_eq!(split.settings, "src = [\"backend\", \"\"]\n");
        assert!(
            split.tables.starts_with("[tool.heki.lint]\n"),
            "{}",
            split.tables
        );
        let contracts: String = (split.contracts.iter())
            .map(|c| format!("\n{}", c.toml))
            .collect();
        assert_eq!(
            split.toml,
            format!(
                "[tool.heki]\n{}\n{}{contracts}",
                split.settings, split.tables
            )
        );
        let nothing = render(&Additions::default(), &current, ConfigLayout::PyProject);
        assert_eq!((nothing.toml.as_str(), nothing.config.len()), ("", 0));
        assert_eq!(
            (nothing.settings.as_str(), nothing.tables.as_str()),
            ("", "")
        );
    }

    #[test]
    fn import_boundary_exclusions_round_trip() {
        use heki_env::{ImportBoundaryRule, ImportExclusion};
        let pair: ImportExclusion = serde_json::from_value(serde_json::json!({
            "importer": "app.domain.legacy",
            "imported": "app.web.views",
        }))
        .unwrap();
        for (name, exclude) in [
            ("none", vec![]),
            (
                "importers",
                vec![ImportExclusion::Importers("app.domain.test_x".into())],
            ),
            ("pair", vec![pair.clone()]),
            (
                "mixed",
                vec![ImportExclusion::Importers("app.domain.test_x".into()), pair],
            ),
        ] {
            let rule = ImportBoundaryRule {
                name: format!("layer-{name}"),
                importers: Some(vec!["app.domain.*".into()]),
                exclude,
                forbid_imports: vec!["app.web.*".into()],
                ..ImportBoundaryRule::default()
            };
            let additions = Additions {
                contracts: vec![ProposedContract::of(
                    "import-boundaries",
                    &rule,
                    true,
                    false,
                )],
                ..Additions::default()
            };
            let block = render(&additions, &HekiConfig::default(), ConfigLayout::TopLevel);
            let parsed = parse("heki.toml", &block.toml);
            assert_eq!(parsed.import_boundaries, [rule], "{name}:\n{}", block.toml);
        }
    }
}
