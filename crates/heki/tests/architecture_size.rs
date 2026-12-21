//! Source-file line limits and core struct field-count ratchets (AGENTS.md, invariant 10).
//!
//! New source files under `crates/*/src/` stay at or below [`MAX_SOURCE_LINES`]. Existing files
//! above that limit are listed in `file_sizes.allow` with their ceiling; the test fails when any
//! file exceeds its ceiling or stays listed after shrinking to or below [`MAX_SOURCE_LINES`].
//! Core declaration and summary structs also have field-count ceilings that only shrink.

#[path = "common/paths.rs"]
mod paths;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use syn::{Fields, Item};

const MAX_SOURCE_LINES: usize = 2_000;

/// Core structs whose field counts are ratcheted to their exact current counts so shrinkage locks
/// in immediately with no reusable headroom.
const STRUCT_FIELD_LIMITS: &[(&str, &str, usize)] = &[
    ("crates/heki_effect/src/lib.rs", "EffectSummary", 100),
    ("crates/heki_effect/src/lib.rs", "CallSite", 52),
    ("crates/heki_effect/src/resolver.rs", "ProjectDecls", 68),
    ("crates/heki_effect/src/resolver.rs", "ModuleDecls", 65),
    ("crates/heki_effect/src/resolver.rs", "ClassDecl", 65),
    ("crates/heki_effect/src/resolver.rs", "FunctionDecl", 45),
];

fn collect_rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let entries = fs::read_dir(dir)
        .unwrap_or_else(|err| panic!("failed to read directory {}: {err}", dir.display()));
    let mut paths: Vec<PathBuf> = entries
        .map(|entry| {
            entry
                .unwrap_or_else(|err| panic!("failed to read entry in {}: {err}", dir.display()))
                .path()
        })
        .collect();
    paths.sort();
    for path in paths {
        if path.is_dir() {
            collect_rs_files(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            out.push(path);
        }
    }
}

fn read_allowlist(path: &Path) -> BTreeMap<String, usize> {
    let text = fs::read_to_string(path)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", path.display()));
    let mut allowed = BTreeMap::new();
    for (index, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let rel = parts.next().unwrap_or_else(|| {
            panic!(
                "invalid allowlist entry at {}:{}",
                path.display(),
                index + 1
            )
        });
        let limit: usize = parts
            .next()
            .and_then(|s| s.parse().ok())
            .unwrap_or_else(|| {
                panic!(
                    "missing numeric ceiling at {}:{}",
                    path.display(),
                    index + 1
                )
            });
        assert!(
            parts.next().is_none(),
            "unexpected trailing token at {}:{}",
            path.display(),
            index + 1
        );
        assert!(
            limit > MAX_SOURCE_LINES,
            "entry {rel} has ceiling {limit} <= {MAX_SOURCE_LINES}: remove it from file_sizes.allow"
        );
        assert!(
            allowed.insert(rel.to_owned(), limit).is_none(),
            "duplicate entry {rel} in {}",
            path.display()
        );
    }
    allowed
}

#[test]
fn source_files_stay_within_size_ratchet() {
    let root = paths::repo_root();
    let allow_path = root.join("crates/heki/tests/file_sizes.allow");
    let allowed = read_allowlist(&allow_path);

    let crates_dir = root.join("crates");
    let mut src_files = Vec::new();
    for entry in fs::read_dir(&crates_dir).expect("read crates/") {
        let entry = entry.expect("read crates/ entry");
        let src_dir = entry.path().join("src");
        if src_dir.is_dir() {
            collect_rs_files(&src_dir, &mut src_files);
        }
    }
    src_files.sort();

    let mut seen = BTreeSet::new();
    let mut violations = Vec::new();
    for path in src_files {
        let rel = path
            .strip_prefix(&root)
            .expect("strip root")
            .to_string_lossy()
            .replace('\\', "/");
        let lines = fs::read_to_string(&path)
            .unwrap_or_else(|err| panic!("failed to read {rel}: {err}"))
            .lines()
            .count();
        seen.insert(rel.clone());

        match allowed.get(&rel) {
            Some(&limit) => {
                if lines > limit {
                    violations.push(format!(
                        "{rel}: {lines} lines exceeds ratchet ceiling {limit} (split or shrink it)"
                    ));
                } else if lines <= MAX_SOURCE_LINES {
                    violations.push(format!(
                        "{rel}: {lines} lines is now <= {MAX_SOURCE_LINES}; remove it from file_sizes.allow"
                    ));
                } else if lines < limit {
                    violations.push(format!(
                        "{rel}: {lines} lines is below stale ceiling {limit}; tighten file_sizes.allow to {lines}"
                    ));
                }
            }
            None if lines > MAX_SOURCE_LINES => {
                violations.push(format!(
                    "{rel}: {lines} lines exceeds {MAX_SOURCE_LINES} (split into smaller modules)"
                ));
            }
            None => {}
        }
    }

    for rel in allowed.keys() {
        if !seen.contains(rel) {
            violations.push(format!(
                "{rel}: listed in file_sizes.allow but file no longer exists"
            ));
        }
    }

    assert!(
        violations.is_empty(),
        "source-file size ratchet failed:\n{}",
        violations.join("\n")
    );
}

#[test]
fn core_structs_stay_within_field_ratchet() {
    let root = paths::repo_root();
    let mut by_file: BTreeMap<&str, Vec<(&str, usize)>> = BTreeMap::new();
    for &(rel, name, limit) in STRUCT_FIELD_LIMITS {
        by_file.entry(rel).or_default().push((name, limit));
    }

    let mut violations = Vec::new();
    for (rel, specs) in by_file {
        let text = fs::read_to_string(root.join(rel))
            .unwrap_or_else(|err| panic!("failed to read {rel}: {err}"));
        let ast =
            syn::parse_file(&text).unwrap_or_else(|err| panic!("failed to parse {rel}: {err}"));

        let mut counts = BTreeMap::new();
        for item in ast.items {
            if let Item::Struct(item_struct) = item {
                let n = match item_struct.fields {
                    Fields::Named(named) => named.named.len(),
                    Fields::Unnamed(unnamed) => unnamed.unnamed.len(),
                    Fields::Unit => 0,
                };
                counts.insert(item_struct.ident.to_string(), n);
            }
        }

        for (name, limit) in specs {
            match counts.get(name) {
                Some(&actual) if actual > limit => {
                    violations.push(format!(
                        "{rel}: struct `{name}` has {actual} fields (ceiling {limit}); move rule-specific facts into a separate type or module"
                    ));
                }
                Some(&actual) if actual < limit => {
                    violations.push(format!(
                        "{rel}: struct `{name}` shrunk to {actual} fields (stale ceiling {limit}); tighten STRUCT_FIELD_LIMITS to {actual}"
                    ));
                }
                Some(_) => {}
                None => {
                    violations.push(format!(
                        "{rel}: ratcheted struct `{name}` not found (update STRUCT_FIELD_LIMITS)"
                    ));
                }
            }
        }
    }

    assert!(
        violations.is_empty(),
        "core struct field ratchet failed:\n{}",
        violations.join("\n")
    );
}
