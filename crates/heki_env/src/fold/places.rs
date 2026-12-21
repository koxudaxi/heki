//! Exact origin lookup for values nested inside selector tables, expanding groups through the
//! same file, include, `selector::GROUP_KEYS`, and reason rules as [`super::fold`].

use super::{EntryPlace, GROUPS, LineStarts, read_files, settings_root, shown_path};
use crate::{ConfigLayout, selector};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// Where a value inside a selector table is written, with its resolved path and group metadata.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct NestedPlace {
    pub path: PathBuf,
    pub place: EntryPlace,
}

type FieldPlaces = HashMap<(String, String), (Vec<NestedPlace>, HashSet<NestedPlace>)>;
type TableIndex = HashMap<(PathBuf, u32, u32), FieldPlaces>;

/// Values inside requested selector tables of a configuration, indexed once per run.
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
        let mut group_memo: HashMap<String, Rc<GroupSummary>> = HashMap::new();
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
                &mut group_memo,
                &mut tables,
            );
        }
        Some(Self { tables })
    }

    /// The places where `value` is written in `field` inside the table starting at `(line, column)`
    /// in `path` (canonicalized as loaded).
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

/// Matching leaf inside a group summary. `place.place.reason` is `None` for leaves that still
/// inherit an enclosing group's reason.
#[derive(Clone, PartialEq, Eq, Hash)]
struct GroupLeaf {
    field: String,
    text: String,
    place: NestedPlace,
}

#[derive(Default)]
struct GroupSummary {
    leaves: Vec<GroupLeaf>,
}

/// Resolve a group independently of any caller's reason or field prefix so shared alias chains
/// and unwanted subgraphs are evaluated once in linear space. `visiting` guards active recursion
/// by group name alone to stop prefix-growing cycles.
fn resolve_group(
    name: &str,
    ctx: &ExpandCtx<'_>,
    memo: &mut HashMap<String, Rc<GroupSummary>>,
    visiting: &mut HashSet<String>,
) -> (Rc<GroupSummary>, bool) {
    if let Some(cached) = memo.get(name) {
        return (Rc::clone(cached), false);
    }
    let Some(def) = ctx.groups.get(name) else {
        return (Rc::new(GroupSummary::default()), false);
    };
    if !visiting.insert(name.to_owned()) {
        return (Rc::new(GroupSummary::default()), true);
    }
    let mut builder = GroupBuilder {
        ctx,
        memo,
        visiting,
        group: name,
        def_reason: def.reason.as_deref(),
        origin: {
            let (_, file, _, starts) = &ctx.files[def.file_idx];
            Origin {
                path: &file.path,
                shown: &ctx.shown[def.file_idx],
                starts,
                text: &file.text,
            }
        },
        leaves: Vec::new(),
        seen: HashSet::new(),
        hit_cycle: false,
    };
    match &def.entries {
        GroupEntries::Array(list) => {
            if def.reason.is_none()
                && list.len() == 1
                && let Some(child) = list
                    .get(0)
                    .and_then(|v| v.as_str())
                    .and_then(|s| s.strip_prefix('@'))
            {
                let (summary, cycled) = resolve_group(child, ctx, memo, visiting);
                visiting.remove(name);
                if !cycled {
                    memo.insert(name.to_owned(), Rc::clone(&summary));
                }
                return (summary, cycled);
            }
            for value in list {
                builder.collect_value(value, "", true);
            }
        }
        GroupEntries::Tables(tables) => {
            for table in tables {
                builder.collect_table(table, "");
            }
        }
    }
    let hit_cycle = builder.hit_cycle;
    let summary = Rc::new(GroupSummary {
        leaves: builder.leaves,
    });
    visiting.remove(name);
    if !hit_cycle {
        memo.insert(name.to_owned(), Rc::clone(&summary));
    }
    (summary, hit_cycle)
}

#[derive(Clone, Copy)]
struct Origin<'a> {
    path: &'a Path,
    shown: &'a str,
    starts: &'a LineStarts,
    text: &'a str,
}

struct GroupBuilder<'a, 'b> {
    ctx: &'a ExpandCtx<'b>,
    memo: &'a mut HashMap<String, Rc<GroupSummary>>,
    visiting: &'a mut HashSet<String>,
    group: &'a str,
    def_reason: Option<&'a str>,
    origin: Origin<'a>,
    leaves: Vec<GroupLeaf>,
    seen: HashSet<GroupLeaf>,
    hit_cycle: bool,
}

impl GroupBuilder<'_, '_> {
    fn push(&mut self, leaf: GroupLeaf) {
        if self.seen.insert(leaf.clone()) {
            self.leaves.push(leaf);
        }
    }

    fn collect_table(&mut self, table: &dyn toml_edit::TableLike, prefix: &str) {
        for (key, item) in table.iter() {
            let field = join_field(prefix, key);
            let allows_groups = selector::GROUP_KEYS.contains(&key);
            if let Some(v) = item.as_value() {
                self.collect_value(v, &field, allows_groups);
            } else if let Some(tables) = item.as_array_of_tables() {
                for t in tables {
                    self.collect_table(t, &field);
                }
            } else if let Some(t) = item.as_table() {
                self.collect_table(t, &field);
            }
        }
    }

    fn collect_value(&mut self, value: &toml_edit::Value, field: &str, allows_groups: bool) {
        if let Some(s) = value.as_str() {
            if allows_groups && let Some(child_name) = s.strip_prefix('@') {
                let (child, cycled) = resolve_group(child_name, self.ctx, self.memo, self.visiting);
                self.hit_cycle |= cycled;
                for leaf in &child.leaves {
                    let mut place = leaf.place.clone();
                    if place.place.reason.is_none() {
                        place.place.reason = self.def_reason.map(str::to_owned);
                    }
                    self.push(GroupLeaf {
                        field: join_field(field, &leaf.field),
                        text: leaf.text.clone(),
                        place,
                    });
                }
                return;
            }
            if self.ctx.wanted_values.contains(s)
                && let Some(span) = value.span()
            {
                let place = NestedPlace {
                    path: self.origin.path.to_path_buf(),
                    place: EntryPlace {
                        file: self.origin.shown.to_owned(),
                        line: self
                            .origin
                            .starts
                            .line_column(self.origin.text, span.start)
                            .0,
                        group: Some(self.group.to_owned()),
                        reason: self.def_reason.map(str::to_owned),
                    },
                };
                self.push(GroupLeaf {
                    field: field.to_owned(),
                    text: s.to_owned(),
                    place,
                });
            }
        } else if let Some(array) = value.as_array() {
            for v in array {
                self.collect_value(v, field, allows_groups);
            }
        } else if let Some(table) = value.as_inline_table() {
            self.collect_table(table, field);
        }
    }
}

struct TableCollector<'a, 'b> {
    ctx: &'a ExpandCtx<'b>,
    memo: &'a mut HashMap<String, Rc<GroupSummary>>,
    origin: Origin<'a>,
    out: &'a mut FieldPlaces,
}

impl TableCollector<'_, '_> {
    fn record(&mut self, field: &str, text: &str, place: NestedPlace) {
        let entry = self
            .out
            .entry((field.to_owned(), text.to_owned()))
            .or_default();
        if entry.1.insert(place.clone()) {
            entry.0.push(place);
        }
    }

    fn collect_table(&mut self, table: &dyn toml_edit::TableLike, prefix: &str) {
        for (key, item) in table.iter() {
            let field = join_field(prefix, key);
            let allows_groups = selector::GROUP_KEYS.contains(&key);
            if let Some(v) = item.as_value() {
                self.collect_value(v, &field, allows_groups);
            } else if let Some(tables) = item.as_array_of_tables() {
                for t in tables {
                    self.collect_table(t, &field);
                }
            } else if let Some(t) = item.as_table() {
                self.collect_table(t, &field);
            }
        }
    }

    fn collect_value(&mut self, value: &toml_edit::Value, field: &str, allows_groups: bool) {
        if let Some(s) = value.as_str() {
            if allows_groups && let Some(group_name) = s.strip_prefix('@') {
                let mut visiting = HashSet::new();
                let (summary, _) = resolve_group(group_name, self.ctx, self.memo, &mut visiting);
                for leaf in &summary.leaves {
                    let full_field = join_field(field, &leaf.field);
                    self.record(&full_field, &leaf.text, leaf.place.clone());
                }
                return;
            }
            if self.ctx.wanted_values.contains(s)
                && let Some(span) = value.span()
            {
                let place = NestedPlace {
                    path: self.origin.path.to_path_buf(),
                    place: EntryPlace {
                        file: self.origin.shown.to_owned(),
                        line: self
                            .origin
                            .starts
                            .line_column(self.origin.text, span.start)
                            .0,
                        group: None,
                        reason: None,
                    },
                };
                self.record(field, s, place);
            }
        } else if let Some(array) = value.as_array() {
            for v in array {
                self.collect_value(v, field, allows_groups);
            }
        } else if let Some(table) = value.as_inline_table() {
            self.collect_table(table, field);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn index_tables(
    table: &dyn toml_edit::TableLike,
    path: &Path,
    starts: &LineStarts,
    text: &str,
    wanted: &HashSet<(u32, u32)>,
    ctx: &ExpandCtx<'_>,
    memo: &mut HashMap<String, Rc<GroupSummary>>,
    out: &mut TableIndex,
) {
    for (_, item) in table.iter() {
        if let Some(v) = item.as_value() {
            index_value_tables(v, path, starts, text, wanted, ctx, memo, out);
        } else if let Some(tables) = item.as_array_of_tables() {
            for t in tables {
                record_table(t, t.span(), path, starts, text, wanted, ctx, memo, out);
                index_tables(t, path, starts, text, wanted, ctx, memo, out);
            }
        } else if let Some(t) = item.as_table() {
            index_tables(t, path, starts, text, wanted, ctx, memo, out);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn index_value_tables(
    value: &toml_edit::Value,
    path: &Path,
    starts: &LineStarts,
    text: &str,
    wanted: &HashSet<(u32, u32)>,
    ctx: &ExpandCtx<'_>,
    memo: &mut HashMap<String, Rc<GroupSummary>>,
    out: &mut TableIndex,
) {
    if let Some(array) = value.as_array() {
        for v in array {
            index_value_tables(v, path, starts, text, wanted, ctx, memo, out);
        }
    } else if let Some(table) = value.as_inline_table() {
        record_table(
            table,
            table.span(),
            path,
            starts,
            text,
            wanted,
            ctx,
            memo,
            out,
        );
        index_tables(table, path, starts, text, wanted, ctx, memo, out);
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
    memo: &mut HashMap<String, Rc<GroupSummary>>,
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
    };
    let mut values = FieldPlaces::new();
    let mut collector = TableCollector {
        ctx,
        memo,
        origin,
        out: &mut values,
    };
    collector.collect_table(table, "");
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
            "[groups]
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

    #[test]
    fn stops_prefix_growing_cycles_and_memoizes_shared_alias_chains() {
        let dir =
            std::env::temp_dir().join(format!("heki_table_places_bounds_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let cfg = dir.join("heki.toml");
        let mut text = String::from("[groups]\n");
        text.push_str("cyc = [{ exclude = [\"@cyc\"] }]\n");
        text.push_str("leaf = [\"pkg.other:Item\"]\n");
        for i in 0..200 {
            if i == 0 {
                text.push_str("alias0 = [\"@leaf\"]\n");
            } else {
                text.push_str(&format!("alias{i} = [\"@alias{}\"]\n", i - 1));
            }
        }
        let mut excl = vec!["\"@cyc\"".to_owned()];
        for i in 0..200 {
            text.push_str(&format!(
                "r{i} = {{ reason = \"r{i}\", entries = [\"@alias199\"] }}\n"
            ));
            excl.push(format!("\"@r{i}\""));
        }
        let table_line = text.lines().count() + 2;
        text.push_str(&format!(
            "\n[[write-owners]]\nname = \"w\"\nallowed-writers = [\"app\"]\ntargets = [{{ classes = \"pkg.x:Store\", attributes = \"*\", exclude = [{}] }}]\n",
            excl.join(", ")
        ));
        std::fs::write(&cfg, &text).unwrap();
        let mut wanted = HashMap::new();
        let target_line = u32::try_from(table_line + 3).unwrap();
        wanted.insert(cfg.clone(), vec![(target_line, 12)]);
        let wanted_values: HashSet<&str> = ["pkg.x:Store"].into_iter().collect();
        let places = TablePlaces::open(&cfg, &dir, &wanted, &wanted_values).unwrap();
        assert!(
            places
                .resolve(&cfg, target_line, 12, "exclude", "pkg.other:Item")
                .is_empty()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
