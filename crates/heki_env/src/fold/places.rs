//! Exact origin lookup for values nested inside selector tables, expanding groups through the
//! same file, include, `selector::GROUP_KEYS`, and reason rules as [`super::fold`].

use super::{EntryPlace, GROUPS, LineStarts, read_files, settings_root, shown_path};
use crate::{ConfigLayout, selector};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// Where a value written inside a selector table (directly or via a group) is defined.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct NestedPlace {
    pub path: PathBuf,
    pub place: EntryPlace,
}

type FieldPlaces = HashMap<(String, String), (Vec<NestedPlace>, HashSet<NestedPlace>)>;
type TableIndex = HashMap<(PathBuf, u32, u32), FieldPlaces>;

/// Values inside requested selector tables of a configuration, indexed once per run without
/// retaining intermediate group expansions.
pub struct TablePlaces {
    tables: TableIndex,
}

impl TablePlaces {
    /// Index occurrences of `wanted_values` (expanded through groups, keeping each distinct group
    /// definition and innermost reason) inside each table entry starting at one of `wanted`
    /// (`(line, column)`, 1-based) in `main` or its included files.
    pub fn open(
        main: &Path,
        root: &Path,
        wanted: &HashMap<PathBuf, Vec<(u32, u32)>>,
        wanted_values: &HashSet<&str>,
    ) -> Option<Self> {
        let text = std::fs::read_to_string(main).ok()?;
        let layout = ConfigLayout::of(main);
        let files = read_files(layout, main, &text, None, root).ok()?;
        let shown: Vec<String> = files.iter().map(|f| shown_path(&f.path, root)).collect();
        let mut parsed = Vec::with_capacity(files.len());
        let mut groups = HashMap::new();
        for (i, file) in files.iter().enumerate() {
            let Some(doc) = file.doc() else {
                continue;
            };
            let starts = LineStarts::of(&file.text);
            if let Some(env_root) = settings_root(doc.as_table(), file.layout)
                && let Some(group_table) = env_root.get(GROUPS).and_then(|g| g.as_table_like())
            {
                for (name, item) in group_table.iter() {
                    if let Some(def) = group_def(i, item) {
                        groups.insert(name.to_owned(), def);
                    }
                }
            }
            parsed.push((i, file, doc, starts));
        }
        let ctx = ExpandCtx {
            files: &parsed,
            shown: &shown,
            groups: &groups,
            wanted_values,
        };
        let mut tables = TableIndex::new();
        for (_, file, doc, starts) in &parsed {
            let Some(positions) = wanted.get(&file.path) else {
                continue;
            };
            let wanted_set: HashSet<(u32, u32)> = positions.iter().copied().collect();
            index_tables(
                doc.as_table(),
                &file.path,
                starts,
                &file.text,
                &wanted_set,
                &ctx,
                &mut tables,
            );
        }
        Some(Self { tables })
    }

    /// Every defining place of `value` at dotted `field` inside the table starting at
    /// `(path, line, column)`.
    pub fn resolve(
        &self,
        path: &Path,
        line: u32,
        column: u32,
        field: &str,
        value: &str,
    ) -> &[NestedPlace] {
        self.tables
            .get(&(path.to_path_buf(), line, column))
            .and_then(|m| m.get(&(field.to_owned(), value.to_owned())))
            .map_or(&[], |(list, _)| list.as_slice())
    }
}

enum GroupEntries {
    Array(toml_edit::Array),
    Tables(toml_edit::ArrayOfTables),
}

struct GroupDef {
    file_idx: usize,
    reason: Option<String>,
    entries: GroupEntries,
}

fn group_def(file_idx: usize, item: &toml_edit::Item) -> Option<GroupDef> {
    let Some(table) = item.as_table_like() else {
        return Some(GroupDef {
            file_idx,
            reason: None,
            entries: GroupEntries::Array(item.as_array()?.clone()),
        });
    };
    let reason = table
        .get("reason")
        .and_then(|r| r.as_str())
        .map(str::to_owned);
    let entries_item = table.get("entries")?;
    let entries = if let Some(array) = entries_item.as_array() {
        GroupEntries::Array(array.clone())
    } else {
        GroupEntries::Tables(entries_item.as_array_of_tables()?.clone())
    };
    Some(GroupDef {
        file_idx,
        reason,
        entries,
    })
}

struct ExpandCtx<'a> {
    files: &'a [(
        usize,
        &'a super::File,
        &'a toml_edit::Document<String>,
        LineStarts,
    )],
    shown: &'a [String],
    groups: &'a HashMap<String, GroupDef>,
    wanted_values: &'a HashSet<&'a str>,
}

struct Collector<'a, 'b> {
    ctx: &'a ExpandCtx<'b>,
    out: &'a mut FieldPlaces,
    /// `(group, prefix, reason)` already streamed into `out` for the current table.
    expanded: HashSet<(String, String, Option<String>)>,
}

impl Collector<'_, '_> {
    fn record(&mut self, field: &str, text: &str, place: NestedPlace) {
        if !self.ctx.wanted_values.contains(text) {
            return;
        }
        let entry = self
            .out
            .entry((field.to_owned(), text.to_owned()))
            .or_default();
        if entry.1.insert(place.clone()) {
            entry.0.push(place);
        }
    }

    fn expand_group(&mut self, name: &str, prefix: &str, outer_reason: Option<&str>) {
        let Some(def) = self.ctx.groups.get(name) else {
            return;
        };
        let reason = def.reason.as_deref().or(outer_reason);
        let key = (
            name.to_owned(),
            prefix.to_owned(),
            reason.map(str::to_owned),
        );
        if !self.expanded.insert(key) {
            return;
        }
        let (_, file, _, starts) = &self.ctx.files[def.file_idx];
        let shown = &self.ctx.shown[def.file_idx];
        let origin = Origin {
            path: &file.path,
            shown,
            starts,
            text: &file.text,
            group: Some(name),
            reason,
        };
        match &def.entries {
            GroupEntries::Array(list) => {
                for value in list {
                    self.collect_value(value, prefix, true, origin);
                }
            }
            GroupEntries::Tables(tables) => {
                for table in tables {
                    self.collect_table(table, prefix, origin);
                }
            }
        }
    }

    fn collect_table(
        &mut self,
        table: &dyn toml_edit::TableLike,
        prefix: &str,
        origin: Origin<'_>,
    ) {
        for (key, item) in table.iter() {
            let field = join_field(prefix, key);
            let allows_groups = selector::GROUP_KEYS.contains(&key);
            if let Some(v) = item.as_value() {
                self.collect_value(v, &field, allows_groups, origin);
            } else if let Some(tables) = item.as_array_of_tables() {
                for t in tables {
                    self.collect_table(t, &field, origin);
                }
            } else if let Some(t) = item.as_table() {
                self.collect_table(t, &field, origin);
            }
        }
    }

    fn collect_value(
        &mut self,
        value: &toml_edit::Value,
        field: &str,
        allows_groups: bool,
        origin: Origin<'_>,
    ) {
        if let Some(s) = value.as_str() {
            if allows_groups && let Some(group_name) = s.strip_prefix('@') {
                self.expand_group(group_name, field, origin.reason);
                return;
            }
            if let Some(span) = value.span() {
                let place = NestedPlace {
                    path: origin.path.to_path_buf(),
                    place: EntryPlace {
                        file: origin.shown.to_owned(),
                        line: origin.starts.line_column(origin.text, span.start).0,
                        group: origin.group.map(str::to_owned),
                        reason: origin.reason.map(str::to_owned),
                    },
                };
                self.record(field, s, place);
            }
        } else if let Some(array) = value.as_array() {
            for v in array {
                self.collect_value(v, field, allows_groups, origin);
            }
        } else if let Some(table) = value.as_inline_table() {
            self.collect_table(table, field, origin);
        }
    }
}

#[derive(Clone, Copy)]
struct Origin<'a> {
    path: &'a Path,
    shown: &'a str,
    starts: &'a LineStarts,
    text: &'a str,
    group: Option<&'a str>,
    reason: Option<&'a str>,
}

fn index_tables(
    table: &dyn toml_edit::TableLike,
    path: &Path,
    starts: &LineStarts,
    text: &str,
    wanted: &HashSet<(u32, u32)>,
    ctx: &ExpandCtx<'_>,
    out: &mut TableIndex,
) {
    for (_, item) in table.iter() {
        if let Some(v) = item.as_value() {
            index_value_tables(v, path, starts, text, wanted, ctx, out);
        } else if let Some(tables) = item.as_array_of_tables() {
            for t in tables {
                record_table(t, t.span(), path, starts, text, wanted, ctx, out);
                index_tables(t, path, starts, text, wanted, ctx, out);
            }
        } else if let Some(t) = item.as_table() {
            index_tables(t, path, starts, text, wanted, ctx, out);
        }
    }
}

fn index_value_tables(
    value: &toml_edit::Value,
    path: &Path,
    starts: &LineStarts,
    text: &str,
    wanted: &HashSet<(u32, u32)>,
    ctx: &ExpandCtx<'_>,
    out: &mut TableIndex,
) {
    if let Some(array) = value.as_array() {
        for v in array {
            index_value_tables(v, path, starts, text, wanted, ctx, out);
        }
    } else if let Some(table) = value.as_inline_table() {
        record_table(table, table.span(), path, starts, text, wanted, ctx, out);
        index_tables(table, path, starts, text, wanted, ctx, out);
    }
}

#[allow(clippy::too_many_arguments)]
fn record_table(
    table: &dyn toml_edit::TableLike,
    span: Option<std::ops::Range<usize>>,
    path: &Path,
    starts: &LineStarts,
    text: &str,
    wanted: &HashSet<(u32, u32)>,
    ctx: &ExpandCtx<'_>,
    out: &mut TableIndex,
) {
    let Some(at) = span.map(|s| starts.line_column(text, s.start)) else {
        return;
    };
    if !wanted.contains(&at) {
        return;
    }
    let shown = ctx
        .files
        .iter()
        .find(|(_, f, _, _)| f.path == path)
        .map(|(i, _, _, _)| ctx.shown[*i].as_str())
        .unwrap_or_default();
    let origin = Origin {
        path,
        shown,
        starts,
        text,
        group: None,
        reason: None,
    };
    let mut values = FieldPlaces::new();
    let mut collector = Collector {
        ctx,
        out: &mut values,
        expanded: HashSet::new(),
    };
    collector.collect_table(table, "", origin);
    out.insert((path.to_path_buf(), at.0, at.1), values);
}

fn join_field(prefix: &str, key: &str) -> String {
    match (prefix.is_empty(), key.is_empty()) {
        (true, _) => key.to_owned(),
        (false, true) => prefix.to_owned(),
        (false, false) => format!("{prefix}.{key}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_nested_groups_reasons_tables_and_respects_group_keys() {
        let dir = std::env::temp_dir().join(format!("heki_table_places_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let cfg = dir.join("heki.toml");
        std::fs::write(
            &cfg,
            "\
[groups]
a = { reason = \"from-a\", entries = [\"pkg.x:Store\"] }
b = [\"pkg.x:Store\"]
outer = { reason = \"from-outer\", entries = [\"@b\"] }
unused = [\"pkg.x:Store\"]

[[groups.tbl.entries]]
classes = \"pkg.x:Store\"
attributes = \"*\"

[[write-owners]]
name = \"w\"
allowed-writers = [\"app\"]

[[write-owners.targets]]
classes = \"@unused\"
attributes = \"*\"
exclude = [\"@a\", \"@outer\", \"@tbl\"]
",
        )
        .unwrap();
        let mut wanted = HashMap::new();
        wanted.insert(cfg.clone(), vec![(15, 1)]);
        let wanted_values: HashSet<&str> = ["pkg.x:Store"].into_iter().collect();
        let places = TablePlaces::open(&cfg, &dir, &wanted, &wanted_values).unwrap();
        let excl = places.resolve(&cfg, 15, 1, "exclude", "pkg.x:Store");
        assert_eq!(excl.len(), 2);
        assert_eq!(
            (
                excl[0].place.line,
                excl[0].place.group.as_deref(),
                excl[0].place.reason.as_deref()
            ),
            (2, Some("a"), Some("from-a"))
        );
        assert_eq!(
            (
                excl[1].place.line,
                excl[1].place.group.as_deref(),
                excl[1].place.reason.as_deref()
            ),
            (3, Some("b"), Some("from-outer"))
        );
        let tbl = places.resolve(&cfg, 15, 1, "exclude.classes", "pkg.x:Store");
        assert_eq!(tbl.len(), 1);
        assert_eq!(
            (tbl[0].place.line, tbl[0].place.group.as_deref()),
            (8, Some("tbl"))
        );
        assert!(
            places
                .resolve(&cfg, 15, 1, "classes", "pkg.x:Store")
                .is_empty()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
