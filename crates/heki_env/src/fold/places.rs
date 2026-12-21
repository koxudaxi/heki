//! Exact origin lookup for values nested inside selector tables, expanding groups through the
//! same file, include, and reason rules as [`super::fold`].

use super::{EntryPlace, GROUPS, LineStarts, read_files, settings_root, shown_path};
use crate::ConfigLayout;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// Where a value written inside a selector table (directly or via a group) is defined.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct NestedPlace {
    pub path: PathBuf,
    pub place: EntryPlace,
}

type FieldPlaces = HashMap<(String, String), Vec<NestedPlace>>;
type TableIndex = HashMap<(PathBuf, u32, u32), FieldPlaces>;

/// Values inside requested selector tables of a configuration, indexed once per run.
pub struct TablePlaces {
    tables: TableIndex,
}

impl TablePlaces {
    /// Index every string value (expanded through groups, keeping each distinct group definition
    /// and innermost reason) inside each table entry starting at one of `wanted` (`(line, column)`,
    /// 1-based) in `main` or its included files.
    pub fn open(
        main: &Path,
        root: &Path,
        wanted: &HashMap<PathBuf, Vec<(u32, u32)>>,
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
                    let (list, reason) = match item.as_table_like() {
                        Some(table) => (
                            table.get("entries").and_then(|e| e.as_array()),
                            table
                                .get("reason")
                                .and_then(|r| r.as_str())
                                .map(str::to_owned),
                        ),
                        None => (item.as_array(), None),
                    };
                    if let Some(list) = list {
                        groups.insert(
                            name.to_owned(),
                            GroupDef {
                                file_idx: i,
                                reason,
                                list: list.clone(),
                            },
                        );
                    }
                }
            }
            parsed.push((i, file, doc, starts));
        }
        let ctx = ExpandCtx {
            files: &parsed,
            shown: &shown,
            groups: &groups,
        };
        let mut group_cache: HashMap<String, Vec<ExpandedItem>> = HashMap::new();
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
                &mut group_cache,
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
            .map_or(&[], Vec::as_slice)
    }
}

struct GroupDef {
    file_idx: usize,
    reason: Option<String>,
    list: toml_edit::Array,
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
}

#[derive(Clone)]
struct ExpandedItem {
    /// Relative dotted field path inside a selector table (`""` for a scalar entry).
    field: String,
    text: String,
    place: NestedPlace,
}

fn expand_group(
    name: &str,
    ctx: &ExpandCtx<'_>,
    cache: &mut HashMap<String, Vec<ExpandedItem>>,
    visiting: &mut HashSet<String>,
) -> Vec<ExpandedItem> {
    if let Some(cached) = cache.get(name) {
        return cached.clone();
    }
    let Some(def) = ctx.groups.get(name) else {
        return Vec::new();
    };
    if !visiting.insert(name.to_owned()) {
        return Vec::new();
    }
    let (_, file, _, starts) = &ctx.files[def.file_idx];
    let shown = &ctx.shown[def.file_idx];
    let mut out = Vec::new();
    for value in &def.list {
        collect_group_value(
            value,
            "",
            name,
            def.reason.as_deref(),
            &file.path,
            shown,
            starts,
            &file.text,
            ctx,
            cache,
            visiting,
            &mut out,
        );
    }
    visiting.remove(name);
    cache.insert(name.to_owned(), out.clone());
    out
}

#[allow(clippy::too_many_arguments)]
fn collect_group_value(
    value: &toml_edit::Value,
    prefix: &str,
    group_name: &str,
    group_reason: Option<&str>,
    path: &Path,
    shown: &str,
    starts: &LineStarts,
    text: &str,
    ctx: &ExpandCtx<'_>,
    cache: &mut HashMap<String, Vec<ExpandedItem>>,
    visiting: &mut HashSet<String>,
    out: &mut Vec<ExpandedItem>,
) {
    if let Some(s) = value.as_str() {
        if let Some(inner_name) = s.strip_prefix('@') {
            for mut item in expand_group(inner_name, ctx, cache, visiting) {
                item.field = join_field(prefix, &item.field);
                if item.place.place.reason.is_none() {
                    item.place.place.reason = group_reason.map(str::to_owned);
                }
                out.push(item);
            }
            return;
        }
        if let Some(span) = value.span() {
            out.push(ExpandedItem {
                field: prefix.to_owned(),
                text: s.to_owned(),
                place: NestedPlace {
                    path: path.to_path_buf(),
                    place: EntryPlace {
                        file: shown.to_owned(),
                        line: starts.line_column(text, span.start).0,
                        group: Some(group_name.to_owned()),
                        reason: group_reason.map(str::to_owned),
                    },
                },
            });
        }
    } else if let Some(array) = value.as_array() {
        for v in array {
            collect_group_value(
                v,
                prefix,
                group_name,
                group_reason,
                path,
                shown,
                starts,
                text,
                ctx,
                cache,
                visiting,
                out,
            );
        }
    } else if let Some(table) = value.as_inline_table() {
        for (key, v) in table.iter() {
            let field = join_field(prefix, key);
            collect_group_value(
                v,
                &field,
                group_name,
                group_reason,
                path,
                shown,
                starts,
                text,
                ctx,
                cache,
                visiting,
                out,
            );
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
    cache: &mut HashMap<String, Vec<ExpandedItem>>,
    out: &mut TableIndex,
) {
    for (_, item) in table.iter() {
        if let Some(v) = item.as_value() {
            index_value_tables(v, path, starts, text, wanted, ctx, cache, out);
        } else if let Some(tables) = item.as_array_of_tables() {
            for t in tables {
                record_table(t, t.span(), path, starts, text, wanted, ctx, cache, out);
                index_tables(t, path, starts, text, wanted, ctx, cache, out);
            }
        } else if let Some(t) = item.as_table() {
            index_tables(t, path, starts, text, wanted, ctx, cache, out);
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
    cache: &mut HashMap<String, Vec<ExpandedItem>>,
    out: &mut TableIndex,
) {
    if let Some(array) = value.as_array() {
        for v in array {
            index_value_tables(v, path, starts, text, wanted, ctx, cache, out);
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
            cache,
            out,
        );
        index_tables(table, path, starts, text, wanted, ctx, cache, out);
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
    cache: &mut HashMap<String, Vec<ExpandedItem>>,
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
    let mut values = FieldPlaces::new();
    let mut visiting = HashSet::new();
    collect_table(
        table,
        "",
        path,
        shown,
        starts,
        text,
        ctx,
        cache,
        &mut visiting,
        &mut values,
    );
    out.insert((path.to_path_buf(), at.0, at.1), values);
}

#[allow(clippy::too_many_arguments)]
fn collect_table(
    table: &dyn toml_edit::TableLike,
    prefix: &str,
    path: &Path,
    shown: &str,
    starts: &LineStarts,
    text: &str,
    ctx: &ExpandCtx<'_>,
    cache: &mut HashMap<String, Vec<ExpandedItem>>,
    visiting: &mut HashSet<String>,
    out: &mut FieldPlaces,
) {
    for (key, item) in table.iter() {
        let field = join_field(prefix, key);
        if let Some(v) = item.as_value() {
            collect_value(
                v, &field, path, shown, starts, text, ctx, cache, visiting, out,
            );
        } else if let Some(tables) = item.as_array_of_tables() {
            for t in tables {
                collect_table(
                    t, &field, path, shown, starts, text, ctx, cache, visiting, out,
                );
            }
        } else if let Some(t) = item.as_table() {
            collect_table(
                t, &field, path, shown, starts, text, ctx, cache, visiting, out,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn collect_value(
    value: &toml_edit::Value,
    field: &str,
    path: &Path,
    shown: &str,
    starts: &LineStarts,
    text: &str,
    ctx: &ExpandCtx<'_>,
    cache: &mut HashMap<String, Vec<ExpandedItem>>,
    visiting: &mut HashSet<String>,
    out: &mut FieldPlaces,
) {
    if let Some(s) = value.as_str() {
        if let Some(group_name) = s.strip_prefix('@') {
            for item in expand_group(group_name, ctx, cache, visiting) {
                let key = (join_field(field, &item.field), item.text);
                push_unique(out.entry(key).or_default(), item.place);
            }
            return;
        }
        if let Some(span) = value.span() {
            let place = NestedPlace {
                path: path.to_path_buf(),
                place: EntryPlace {
                    file: shown.to_owned(),
                    line: starts.line_column(text, span.start).0,
                    group: None,
                    reason: None,
                },
            };
            push_unique(
                out.entry((field.to_owned(), s.to_owned())).or_default(),
                place,
            );
        }
    } else if let Some(array) = value.as_array() {
        for v in array {
            collect_value(
                v, field, path, shown, starts, text, ctx, cache, visiting, out,
            );
        }
    } else if let Some(table) = value.as_inline_table() {
        collect_table(
            table, field, path, shown, starts, text, ctx, cache, visiting, out,
        );
    }
}

fn join_field(prefix: &str, key: &str) -> String {
    match (prefix.is_empty(), key.is_empty()) {
        (true, _) => key.to_owned(),
        (false, true) => prefix.to_owned(),
        (false, false) => format!("{prefix}.{key}"),
    }
}

fn push_unique(places: &mut Vec<NestedPlace>, place: NestedPlace) {
    if !places.contains(&place) {
        places.push(place);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_nested_groups_reasons_and_grouped_tables() {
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
tbl = [{ classes = \"pkg.x:Store\", attributes = \"*\" }]

[[write-owners]]
name = \"w\"
allowed-writers = [\"app\"]

[[write-owners.targets]]
classes = \"pkg.x:Store\"
attributes = \"*\"
exclude = [\"@a\", \"@outer\", \"@tbl\"]
",
        )
        .unwrap();
        let mut wanted = HashMap::new();
        wanted.insert(cfg.clone(), vec![(11, 1)]);
        let places = TablePlaces::open(&cfg, &dir, &wanted).unwrap();
        let excl = places.resolve(&cfg, 11, 1, "exclude", "pkg.x:Store");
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
        let tbl = places.resolve(&cfg, 11, 1, "exclude.classes", "pkg.x:Store");
        assert_eq!(tbl.len(), 1);
        assert_eq!(
            (tbl[0].place.line, tbl[0].place.group.as_deref()),
            (5, Some("tbl"))
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
