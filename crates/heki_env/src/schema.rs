//! The tables of the configuration with the keys each accepts, derived from the types that read
//! them, and the checks that find a misplaced or misspelled key, and the key of a value of the
//! wrong type, so that the error can name the table the key belongs in and show a value it
//! takes.

use crate::defaults::{NOT_DEFAULTED, SUFFIX};
use crate::inline_suppressions::ALLOW_TABLE;
use crate::problem::{settings_root, table_items, table_name, tables_at};
use crate::{
    AllowTable, ArgSlotSetting, CallOwnerRule, ConfigError, ConfigLayout, EcosystemOverride,
    EffectBoundaryRule, GroupTable, HekiConfig, ImportBoundaryRule, ImportsConfig,
    InlineSuppressionTable, InvalidationRule, LambdaParameters, LintConfig, OrderedOutputSetting,
    ReadOnlyReturnRule, ReadOwnerRule, WriteOwnerRule,
};
use crate::{Docs, Problem};
use serde::Serialize;
use std::ops::Range;
use std::path::Path;
use std::sync::OnceLock;
use toml_edit::TableLike;

/// A table of the configuration: `lint`, a contract, or an entry of one (`ecosystem`); the
/// empty path is the top level.
pub(crate) struct Table {
    pub(crate) path: &'static str,
    /// `None` for a table whose keys are the user's: rule codes, globs.
    pub(crate) keys: Option<Vec<String>>,
}

fn keys_of<T: Default + Serialize>() -> Option<Vec<String>> {
    let value = serde_json::to_value(T::default()).expect("a configuration type serializes");
    Some(
        value
            .as_object()
            .into_iter()
            .flatten()
            .map(|(k, _)| k.clone())
            .collect(),
    )
}

pub(crate) fn tables() -> &'static [Table] {
    static TABLES: OnceLock<Vec<Table>> = OnceLock::new();
    TABLES.get_or_init(|| {
        let table = |path, keys| Table { path, keys };
        // The keys of a contract's defaults table: all but the ones that name one contract.
        let defaults = |path, keys: Option<Vec<String>>| {
            let keys = keys.map(|keys| {
                (keys.into_iter())
                    .filter(|k| !NOT_DEFAULTED.contains(&k.as_str()))
                    .collect()
            });
            Table { path, keys }
        };
        vec![
            table("", keys_of::<HekiConfig>()),
            table("lint", keys_of::<LintConfig>()),
            table("lint.severity", None),
            table("lint.per-file-ignores", None),
            table(
                "lint.inline-suppressions",
                keys_of::<InlineSuppressionTable>(),
            ),
            table(ALLOW_TABLE, keys_of::<AllowTable>()),
            table("write-owners", keys_of::<WriteOwnerRule>()),
            table("read-owners", keys_of::<ReadOwnerRule>()),
            table("call-owners", keys_of::<CallOwnerRule>()),
            table("effect-boundaries", keys_of::<EffectBoundaryRule>()),
            table("readonly-returns", keys_of::<ReadOnlyReturnRule>()),
            table("invalidation", keys_of::<InvalidationRule>()),
            table("import-boundaries", keys_of::<ImportBoundaryRule>()),
            defaults("write-owners-defaults", keys_of::<WriteOwnerRule>()),
            defaults("read-owners-defaults", keys_of::<ReadOwnerRule>()),
            defaults("call-owners-defaults", keys_of::<CallOwnerRule>()),
            defaults(
                "effect-boundaries-defaults",
                keys_of::<EffectBoundaryRule>(),
            ),
            defaults("readonly-returns-defaults", keys_of::<ReadOnlyReturnRule>()),
            defaults("invalidation-defaults", keys_of::<InvalidationRule>()),
            defaults(
                "import-boundaries-defaults",
                keys_of::<ImportBoundaryRule>(),
            ),
            table("groups", None),
            // A source's table is read whole with its own errors (`SourceTable`).
            table("sources", None),
            table(GROUP_TABLE, keys_of::<GroupTable>()),
            table("imports", keys_of::<ImportsConfig>()),
            table("imports.module-distributions", None),
            table(
                "library-types",
                keys_of::<crate::environment::LibraryTypesConfig>(),
            ),
            table("ecosystem", keys_of::<EcosystemOverride>()),
            table(
                "ecosystem.writes-in-order",
                keys_of::<OrderedOutputSetting>(),
            ),
            table("ecosystem.wraps-generator", keys_of::<ArgSlotSetting>()),
            table(LAMBDA_PARAMETERS, keys_of::<LambdaParameters>()),
        ]
    })
}

/// The schema of a group written as a table, whatever its name.
const GROUP_TABLE: &str = "groups.*";

/// The tables typing the parameters of lambdas ([`LambdaParameters`]), and the key of an
/// effect boundary they replace.
const LAMBDA_PARAMETERS: &str = "lambda-parameters";

/// The table at `path`: `groups.<name>` is a group's table ([`GROUP_TABLE`]). The selector
/// tables of a list are read with the list.
fn table(path: &str) -> Option<&'static Table> {
    let find = |path: &str| tables().iter().find(|t| t.path == path);
    find(path).or_else(|| match path.split_once('.') {
        Some(("groups", name)) if !name.contains('.') => find(GROUP_TABLE),
        _ => None,
    })
}

fn child(table: &str, key: &str) -> String {
    if table.is_empty() {
        key.to_owned()
    } else {
        format!("{table}.{key}")
    }
}

/// A value each key takes, by `table.key`, else by the key alone (keys every contract has); in a
/// table whose keys are the user's (`lint.severity`), by `table.*`. The tables (`lint`, the
/// contracts, `ecosystem`) are shown by their headers instead.
const EXAMPLES: &[(&str, &str)] = &[
    ("target-version", r#""py312""#),
    ("required-version", r#"">=0.2""#),
    ("exclude", r#"[".venv", "build"]"#),
    ("extend-exclude", r#"["generated"]"#),
    ("src", r#"["src"]"#),
    ("baseline", r#""heki-baseline.toml""#),
    ("cache-dir", r#"".heki_cache""#),
    ("include", r#"["contracts/store.toml"]"#),
    ("groups.*", r#"["pkg.parser.*", "pkg.cli.parse"]"#),
    ("groups.*.entries", r#"["pkg.parser.*", "pkg.cli.parse"]"#),
    (
        "groups.*.reason",
        r#""The parser fills the model before anything reads it.""#,
    ),
    ("lint.select", r#"["EFF", "MUT101"]"#),
    ("lint.extend-select", r#"["EFF105"]"#),
    ("lint.ignore", r#"["OPT110"]"#),
    ("lint.severity", r#"{ MUT110 = "error" }"#),
    ("lint.per-file-ignores", r#"{ "tests/**" = ["EFF"] }"#),
    ("lint.severity.*", r#""error""#),
    ("lint.per-file-ignores.*", r#"["EFF"]"#),
    ("lint.relax-async-in-tests", "false"),
    ("lint.relax-slowdown-in-tests", "false"),
    ("lint.heuristic", "true"),
    ("lint.fail-on", r#""warning""#),
    ("lint.fail", r#"["IMP101"]"#),
    ("lint.unfixable", r#"["OPT110"]"#),
    ("lint.report-unused-suppressions", "true"),
    ("lint.require-suppression-codes", "true"),
    ("lint.inline-suppressions", r#""report""#),
    (
        "lint.inline-suppressions.deny",
        r#"["linters", "type-ignore"]"#,
    ),
    (
        "lint.inline-suppressions.message",
        r#""fix the code, or ask a maintainer to allow the comment""#,
    ),
    (
        "lint.inline-suppressions.allow",
        r#"[{ tools = ["type-checkers"], codes = ["import-untyped"] }]"#,
    ),
    (
        "lint.inline-suppressions.allow.scopes",
        r#"["app.legacy", "app.io.load"]"#,
    ),
    (
        "lint.inline-suppressions.allow.tools",
        r#"["type-checkers"]"#,
    ),
    (
        "lint.inline-suppressions.allow.codes",
        r#"["import-untyped"]"#,
    ),
    ("lint.unmatched-paths", r#""error""#),
    ("lint.unmatched-contract-entries", r#""error""#),
    ("lint.inherited-contract-entries", "true"),
    ("lint.set-order-output-warnings", "true"),
    ("lint.baseline-exact", "true"),
    ("lint.baseline-reasons", r#""required""#),
    ("lint.exceptions", r#"{ entries = ["pkg.api:generate"] }"#),
    ("lint.exceptions.entries", r#"["pkg.api:generate"]"#),
    ("name", r#""generation-store""#),
    ("targets", r#"["pkg.model.DataModel.fields"]"#),
    ("message", r#""use GenerationStore.set_fields() instead""#),
    ("fail", "true"),
    ("write-owners.baseline", r#""never""#),
    ("read-owners.baseline", r#""never""#),
    ("call-owners.baseline", r#""never""#),
    ("effect-boundaries.baseline", r#""never""#),
    ("readonly-returns.baseline", r#""never""#),
    ("invalidation.baseline", r#""never""#),
    ("import-boundaries.baseline", r#""never""#),
    ("source", r#""scripts/tables.py:120""#),
    (
        "entry-sources",
        r#"{ "pkg.model.DataModel.fields" = "scripts/tables.py:131" }"#,
    ),
    ("allowance-reasons", r#""required""#),
    ("unused-allowances", r#""error""#),
    (
        "exempt-decorators",
        r#"[{ name = "pytest.mark.allow_fail", reasons = "required" }]"#,
    ),
    ("fresh-objects", r#""allow""#),
    ("unresolved", r#""report""#),
    ("attribution", r#""lexical""#),
    ("own-receiver", r#""allow""#),
    ("allowed-protocols", r#"["pkg.protocols.Writable"]"#),
    ("references", r#""calls""#),
    ("include-overrides", "true"),
    (
        "write-owners.allowed-writers",
        r#"["pkg.parser.generation.*"]"#,
    ),
    ("write-owners.forbidden-writers", r#"["pkg.views.*"]"#),
    ("write-owners.guarded-by", r#""pkg.cache.Cache._lock""#),
    ("read-owners.allowed-readers", r#"["*GenerationStore*"]"#),
    ("read-owners.forbidden-readers", r#"["pkg.views.*"]"#),
    ("read-owners.guarded-by", r#""pkg.cache.Cache._lock""#),
    ("call-owners.targets", r#"["pkg.db.Session.commit"]"#),
    ("call-owners.allowed-callers", r#"["pkg.db.*"]"#),
    ("call-owners.forbidden-callers", r#"["pkg.views.*"]"#),
    ("call-owners.subclasses", "false"),
    ("call-owners.targets-call-each-other", r#""report""#),
    (
        "effect-boundaries.scopes",
        r#"["pkg.api", { modules = ["pkg.*"], exclude = ["pkg.settings"] }]"#,
    ),
    (
        "effect-boundaries.forbid",
        r#"["blocking", "import-probes"]"#,
    ),
    ("effect-boundaries.forbid-writes", r#"["DataModel.*"]"#),
    ("effect-boundaries.forbid-reads", r#"["Config.*"]"#),
    ("effect-boundaries.forbid-calls", r#"["GenerationStore.*"]"#),
    (
        "effect-boundaries.allow-writes",
        r#"["DataModel.base_classes"]"#,
    ),
    ("effect-boundaries.allow-reads", r#"["Config.debug"]"#),
    ("effect-boundaries.allowed-callees", r#"["pkg.logging.*"]"#),
    ("lambda-parameters.passed-to", r#""pkg.passes.PassSpec""#),
    ("lambda-parameters.parameter", r#""when""#),
    (
        "lambda-parameters.classes",
        r#"["pkg.parser.Parser", "pkg.state.*"]"#,
    ),
    (
        "readonly-returns.producers",
        r#"["pkg.parser.SchemaGraphBuilder.schema"]"#,
    ),
    ("readonly-returns.deep", "true"),
    (
        "invalidation.invalidators",
        r#"["GenerationStore.refresh_now"]"#,
    ),
    (
        "invalidation.exempt-writers",
        r#"["pkg.parser.generation.*"]"#,
    ),
    ("import-boundaries.importers", r#"["pkg.model.*"]"#),
    (
        "import-boundaries.exempt-importers",
        r#"["pkg.model.testing"]"#,
    ),
    (
        "import-boundaries.allowed-imports",
        r#"["<stdlib>", "pkg.model.*"]"#,
    ),
    (
        "import-boundaries.forbidden-imports",
        r#"["pkg.backends.*"]"#,
    ),
    (
        "import-boundaries.entry-packages",
        r#"["pkg.parser", "pkg.model"]"#,
    ),
    (
        "import-boundaries.relative-imports",
        r#"["pkg._runtime.*"]"#,
    ),
    (
        "import-boundaries.ignored-imports",
        r#"["pkg.model.legacy -> pkg.backends.sql"]"#,
    ),
    ("import-boundaries.type-checking", r#""report""#),
    ("import-boundaries.reach", r#""import-time""#),
    ("import-boundaries.module-reads", r#""report""#),
    ("imports.cycle-edges", r#"["body", "lazy"]"#),
    ("imports.module-distributions", r#"{ yaml = ["PyYAML"] }"#),
    ("imports.module-distributions.*", r#"["PyYAML"]"#),
    ("library-types.python", r#"".venv""#),
    ("library-types.discover-python", "true"),
    ("ecosystem.symbol", r#""mypkg.db.run_query""#),
    ("ecosystem.effects", r#"["blocking_db", "db_query"]"#),
    ("ecosystem.async-safe", "true"),
    ("ecosystem.offloads-blocking-arg", "0"),
    ("ecosystem.excluded", "true"),
    ("ecosystem.copy-sanitizer", r#""deep""#),
    ("ecosystem.return-type", r#""sqlite3.Connection""#),
    ("ecosystem.sync-lock-or-tx", "true"),
    ("ecosystem.non-reentrant-lock", "true"),
    ("ecosystem.one-at-a-time", r#""always""#),
    (
        "ecosystem.writes-in-order",
        r#"{ arg = 0, param = "data" }"#,
    ),
    ("ecosystem.task-scope", "true"),
    (
        "ecosystem.wraps-generator",
        r#"{ arg = 0, param = "dependency" }"#,
    ),
    ("ecosystem.context-token", "true"),
    ("ecosystem.data-value", r#""json""#),
    ("ecosystem.data-key", "true"),
    ("ecosystem.nondeterminism", r#""clock""#),
    ("ecosystem.attribute-type", r#""mypkg.client.Chat""#),
    ("ecosystem.writes-in-order.arg", "0"),
    ("ecosystem.writes-in-order.param", r#""data""#),
    ("ecosystem.writes-in-order.sorted-by", r#""sort_keys""#),
    ("ecosystem.writes-in-order.sorted-by-default", "true"),
    ("ecosystem.wraps-generator.arg", "0"),
    ("ecosystem.wraps-generator.param", r#""dependency""#),
];

/// What a key that takes values of more than one type takes, by `table.key`: its example shows
/// one of them.
const FORMS: &[(&str, &str)] = &[
    (
        "lint.inline-suppressions",
        "`\"allow\"`, `\"report\"`, or a table of `deny`, `allow`, and `message`",
    ),
    (
        "lint.inline-suppressions.deny",
        "`\"all\"` or a list of tools and groups",
    ),
    (
        "ecosystem.context-token",
        "`true`, `false`, or a table naming the reset (`{ reset = \"opentelemetry.context.detach\" }`)",
    ),
    (
        "ecosystem.data-value",
        "a kind of data value (`\"json\"`) or `false`",
    ),
    (
        "ecosystem.nondeterminism",
        "`\"clock\"`, `\"random\"`, or `false`",
    ),
];

/// A line that sets the key `key` of `table` to a value it takes, and what that value is (`a
/// string`): `select = ["EFF", "MUT101"]`, or the header of a table key (`[tool.heki.lint]`).
fn example(layout: ConfigLayout, table: &str, key: &str) -> Option<(String, &'static str)> {
    // A defaults table takes the values of its contract's keys, a group's table those of
    // `groups.*`.
    let table = table.strip_suffix(SUFFIX).unwrap_or(table);
    let table = self::table(table).map_or(table, |t| t.path);
    let path = child(table, key);
    if table.is_empty() && self::table(&path).is_some() {
        let kind = if HekiConfig::CONTRACT_KEYS.contains(&key)
            || key == "ecosystem"
            || key == LAMBDA_PARAMETERS
        {
            "an array of tables"
        } else {
            "a table"
        };
        return Some((table_name(layout, key), kind));
    }
    let value = EXAMPLES
        .iter()
        .find(|(k, _)| *k == path)
        .or_else(|| EXAMPLES.iter().find(|(k, _)| *k == key))
        .or_else(|| EXAMPLES.iter().find(|(k, _)| *k == format!("{table}.*")))
        .map(|(_, v)| *v)?;
    let parsed: toml::Table = toml::from_str(&format!("v = {value}")).ok()?;
    if let Some((_, kind)) = FORMS.iter().find(|(k, _)| *k == path) {
        return Some((format!("{key} = {value}"), kind));
    }
    let kind = match parsed.get("v")? {
        toml::Value::String(_) => "a string",
        toml::Value::Integer(_) => "an integer",
        toml::Value::Boolean(_) => "`true` or `false`",
        toml::Value::Array(_) => "an array",
        _ => "a table",
    };
    Some((format!("{key} = {value}"), kind))
}

/// The settings of the configuration `doc` (the text of `path`) in tables heki knows: no
/// `[tool.heki]` outside a `pyproject.toml`, no setting at the top level of one, and no key a
/// table does not have.
pub(crate) fn check_keys(
    layout: ConfigLayout,
    path: &Path,
    text: &str,
    doc: &toml_edit::Table,
) -> Result<(), ConfigError> {
    let at = |span: Option<Range<usize>>| span.map(|s| crate::problem::line_column(text, s.start));
    match layout {
        ConfigLayout::TopLevel => {
            if let Some((key, _)) = doc.get_key_value("tool") {
                return Err(ConfigError::ToolTable {
                    path: path.to_path_buf(),
                    position: at(key.span()),
                });
            }
        }
        ConfigLayout::PyProject => {
            if let Some((key, _)) = doc
                .iter()
                .find(|(k, _)| HekiConfig::KEYS.contains(k))
                .and_then(|(k, _)| doc.get_key_value(k))
            {
                return Err(ConfigError::TopLevelSetting {
                    path: path.to_path_buf(),
                    key: key.get().to_owned(),
                    position: at(key.span()),
                });
            }
        }
    }
    let Some(root) = settings_root(doc, layout) else {
        return Ok(());
    };
    check_required_version(layout, path, text, root)?;
    match unknown_key("", root) {
        Some(unknown) => Err(ConfigError::UnknownKey {
            path: path.to_path_buf(),
            layout,
            position: at(unknown.span),
            instead: instead_of(layout, root, &unknown.table, &unknown.key),
            table: unknown.table,
            key: unknown.key,
            keys_inside: unknown.keys_inside,
        }),
        None => Ok(()),
    }
}

/// What to write instead of the removed key `key` of `table`, when that depends on the values
/// of the configuration (`root`): for `lambda-parameters` (and `self-type`, its one class) of
/// the effect boundaries, the `lambda-parameters` tables typing what each boundary's classes
/// typed (its own, else the defaults table's), one for each passed-to table of its scopes (its
/// own, else the defaults table's), the first for each callable and parameter, as the first
/// boundary typing a lambda won. Without a passed-to table, one table with the first classes,
/// naming an example callable.
fn instead_of<'r>(
    layout: ConfigLayout,
    root: &'r dyn TableLike,
    table: &str,
    key: &str,
) -> Vec<String> {
    let kind = table.strip_suffix(SUFFIX).unwrap_or(table);
    if kind != "effect-boundaries" || (key != LAMBDA_PARAMETERS && key != "self-type") {
        return Vec::new();
    }
    let defaults = root.get(&format!("{kind}{SUFFIX}"));
    // A table's own list, else the defaults table's: an empty list takes the default.
    let effective = |boundary: Option<&'r dyn TableLike>, key: &str| {
        let set = |item: &&toml_edit::Item| item.as_array().is_none_or(|a| !a.is_empty());
        let own = boundary.and_then(|b| b.get(key)).filter(set);
        own.or_else(|| defaults.and_then(|d| d.get(key)).filter(set))
    };
    // The classes of the key: a list, or the one class of `self-type`.
    let strings = |item: Option<&toml_edit::Item>| -> Vec<String> {
        match item.and_then(toml_edit::Item::as_value) {
            Some(toml_edit::Value::Array(values)) => (values.iter())
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect(),
            value => value
                .and_then(|v| v.as_str())
                .map(str::to_owned)
                .into_iter()
                .collect(),
        }
    };
    let header = table_name(layout, LAMBDA_PARAMETERS);
    let written = |passed_to: &str, parameter: &str, classes: &[String]| {
        let classes: Vec<String> = classes.iter().map(|c| format!("{c:?}")).collect();
        format!(
            "`{header}` with `passed-to = {passed_to:?}`, `parameter = {parameter:?}`, and `classes = [{}]`",
            classes.join(", ")
        )
    };
    let mut first = strings(effective(None, key));
    let mut written_for: Vec<(&str, &str)> = Vec::new();
    let mut lines = Vec::new();
    for (boundary, _) in root.get(kind).map(tables_at).unwrap_or_default() {
        let classes = strings(effective(Some(boundary), key));
        if first.is_empty() {
            first.clone_from(&classes);
        }
        for (scope, _) in effective(Some(boundary), "scopes")
            .map(tables_at)
            .unwrap_or_default()
        {
            let value = |key: &str| scope.get(key).and_then(toml_edit::Item::as_str);
            if let (Some(passed_to), Some(parameter)) = (value("passed-to"), value("parameter"))
                && !classes.is_empty()
                && !written_for.contains(&(passed_to, parameter))
            {
                lines.push(written(passed_to, parameter, &classes));
                written_for.push((passed_to, parameter));
            }
        }
    }
    if lines.is_empty() {
        lines.push(written("pkg.passes.PassSpec", "when", &first));
    }
    lines
}

/// The release `required-version` asks for, checked before any other key: an older heki cannot
/// know the keys a newer one reads, so what it says about them would be a guess.
fn check_required_version(
    layout: ConfigLayout,
    path: &Path,
    text: &str,
    root: &dyn TableLike,
) -> Result<(), ConfigError> {
    let Some((key, item)) = root.get_key_value("required-version") else {
        return Ok(());
    };
    let Some(required) = item.as_str() else {
        return Ok(());
    };
    let position = item
        .span()
        .map(|s| crate::problem::line_column(text, s.start));
    match crate::version_satisfies(required, crate::VERSION) {
        Some(true) => Ok(()),
        Some(false) => Err(ConfigError::RequiredVersion {
            path: path.to_path_buf(),
            position,
            required: required.to_owned(),
            running: crate::VERSION,
        }),
        None => Err(ConfigError::Value {
            path: path.to_path_buf(),
            layout,
            position,
            key: Some((String::new(), key.get().to_owned())),
            message: format!(
                "`{required}` is not accepted: each comma-separated clause is an operator (`==`, `!=`, `>=`, `>`, `<=`, `<`, `~=`, `===`) and a release of digits and dots, such as `>=0.2.4, <0.3`; pre-, post-, and development-release suffixes are not accepted"
            ),
        }),
    }
}

struct UnknownKey {
    table: String,
    key: String,
    span: Option<Range<usize>>,
    /// The keys of the unknown key's own table, when it is one.
    keys_inside: Vec<String>,
}

/// The first key of `t` (the table at `path`) or of a table below it that its table does not
/// have.
fn unknown_key(path: &str, t: &dyn TableLike) -> Option<UnknownKey> {
    let schema = table(path)?;
    let keys: Vec<&str> = t.iter().map(|(k, _)| k).collect();
    for k in keys {
        let (key, item) = t.get_key_value(k)?;
        if schema
            .keys
            .as_ref()
            .is_some_and(|known| !known.iter().any(|known| known == k))
        {
            return Some(UnknownKey {
                table: path.to_owned(),
                key: k.to_owned(),
                span: key.span(),
                keys_inside: table_items(item)
                    .iter()
                    .flat_map(|inner| inner.iter().map(|(k, _)| k.to_owned()))
                    .collect(),
            });
        }
        // A group written as a list holds entries, its tables selector tables.
        if path == "groups" && item.is_array() {
            continue;
        }
        let below = child(path, k);
        if let Some(found) = table_items(item)
            .into_iter()
            .find_map(|inner| unknown_key(&below, inner))
        {
            return Some(found);
        }
    }
    None
}

/// The table and key whose value holds byte `offset` of the configuration, the innermost one.
pub(crate) fn key_at(path: &str, t: &dyn TableLike, offset: usize) -> Option<(String, String)> {
    let keys: Vec<&str> = t.iter().map(|(k, _)| k).collect();
    for k in keys {
        let item = t.get(k)?;
        let below = child(path, k);
        if let Some(found) = table_items(item)
            .into_iter()
            .find_map(|inner| key_at(&below, inner, offset))
        {
            return Some(found);
        }
        if item.span().is_some_and(|s| s.contains(&offset)) {
            return Some((path.to_owned(), k.to_owned()));
        }
    }
    None
}

/// The tables a release renamed, by their old path: the old name is unknown, with no alias,
/// and the error names the new one.
const RENAMED_TABLES: &[(&str, &str)] = &[("import-owners", "import-boundaries")];

/// The keys a release removed, and the keys written by analogy with a key their table has, by
/// their table (`lint` or a contract kind, whose defaults table counts as its own) and the key:
/// the key is unknown, and the error says what to write instead.
const KEY_HELP: &[(&str, &str, &str)] = &[
    (
        "effect-boundaries",
        "exclude",
        "`exclude` goes in a table of `scopes`: `scopes = [{ modules = [\"m.*\"], exclude = [\"m.config\"] }]`",
    ),
    (
        "effect-boundaries",
        "self-type",
        "`self-type` is removed: list the class in `classes` of a `lambda-parameters` table, whose first entry types the first parameter",
    ),
    (
        "effect-boundaries",
        LAMBDA_PARAMETERS,
        "`lambda-parameters` is removed from `effect-boundaries`: the classes belong to the lambdas, so a top-level `lambda-parameters` table names the callable and the parameter they are passed to",
    ),
    (
        "effect-boundaries",
        "write-targets",
        "`write-targets` is removed: list the attributes whose writes the boundary forbids in `forbid-writes`, and keep the exceptions in `allow-writes`",
    ),
    (
        "effect-boundaries",
        "write-universe",
        "`write-universe` is removed: list the attributes whose writes the boundary forbids in `forbid-writes`, and keep the exceptions in `allow-writes`",
    ),
    (
        "effect-boundaries",
        "read-targets",
        "`read-targets` is removed: list the attributes whose reads the boundary forbids in `forbid-reads`, and keep the exceptions in `allow-reads`",
    ),
    (
        "effect-boundaries",
        "read-universe",
        "`read-universe` is removed: list the attributes whose reads the boundary forbids in `forbid-reads`, and keep the exceptions in `allow-reads`",
    ),
    (
        "effect-boundaries",
        "call-targets",
        "`call-targets` is removed: list the callees the boundary forbids in `forbid-calls`",
    ),
    (
        "effect-boundaries",
        "import-probes",
        "`import-probes` is removed: for `\"report\"`, add `\"import-probes\"` to `forbid`, and for `\"allow\"`, the default, drop the key",
    ),
    (
        "write-owners",
        "exempt-methods",
        "`exempt-methods` is removed: list the methods in `allowed-writers`, a method name as a function table (`{ methods = \"__deepcopy__\" }`)",
    ),
    (
        "read-owners",
        "exempt-methods",
        "`exempt-methods` is removed: list the methods in `allowed-readers`, a method name as a function table (`{ methods = \"__deepcopy__\" }`)",
    ),
    (
        "call-owners",
        "exempt-methods",
        "`exempt-methods` is removed: list the methods in `allowed-callers`, a method name as a function table (`{ methods = \"__deepcopy__\" }`)",
    ),
    (
        "write-owners",
        "protocol-subclasses",
        "`protocol-subclasses` is removed: an `allowed-protocols` entry takes in the subclasses of the protocols it matches, and a selector table leaves classes out with `exclude` (`{ names = [\"*Host\"], exclude = [\"pkg.Impl\"] }`)",
    ),
    (
        "read-owners",
        "protocol-subclasses",
        "`protocol-subclasses` is removed: an `allowed-protocols` entry takes in the subclasses of the protocols it matches, and a selector table leaves classes out with `exclude` (`{ names = [\"*Host\"], exclude = [\"pkg.Impl\"] }`)",
    ),
    (
        "call-owners",
        "protocol-subclasses",
        "`protocol-subclasses` is removed: an `allowed-protocols` entry takes in the subclasses of the protocols it matches, and a selector table leaves classes out with `exclude` (`{ names = [\"*Host\"], exclude = [\"pkg.Impl\"] }`)",
    ),
    (
        "write-owners",
        "allowed-writers-marked-by",
        "`allowed-writers-marked-by` is removed: check what `allowed-writers` may name in a project test that reads the configuration",
    ),
    (
        "write-owners",
        "allowed-writers-decorated-by",
        "`allowed-writers-decorated-by` is removed: check the decorators of the functions `allowed-writers` names in a project test that reads the configuration and the code with `ast`",
    ),
    (
        "write-owners",
        "forbid-cached-property-on",
        "`forbid-cached-property-on` is removed: check it in a project test, no `functools.cached_property` in `vars(cls)` of the classes and of their subclasses (`cls.__subclasses__()`)",
    ),
    (
        "write-owners",
        "unlisted-dict-keys",
        "`unlisted-dict-keys` is removed: check the `__dict__` keys the code writes in a project test over the writes `heki inspect --project` lists (`writes.attrs`)",
    ),
    (
        "write-owners",
        "unlisted-attributes",
        "`unlisted-attributes` is removed: check the attributes the code writes in a project test over the writes `heki inspect --project` lists (`writes.attrs`)",
    ),
    (
        "write-owners",
        "universe",
        "`universe` is removed: check the attributes the code writes in a project test over the writes `heki inspect --project` lists (`writes.attrs`)",
    ),
    (
        "",
        "path-boundaries",
        "`path-boundaries` and its rule `EFF202` are removed: keep tests off the files below a directory with a project test or a fixture",
    ),
    (
        "",
        "path-boundaries-defaults",
        "`path-boundaries` and its rule `EFF202` are removed: keep tests off the files below a directory with a project test or a fixture",
    ),
    (
        "effect-boundaries",
        "allow-calls",
        "`allowed-callees` lists the callees the boundary allows, and heki does not follow the calls into them",
    ),
    (
        "effect-boundaries",
        "allowed-calls",
        "`allowed-callees` lists the callees the boundary allows, and heki does not follow the calls into them",
    ),
    (
        "effect-boundaries",
        "allow-callees",
        "`allowed-callees` lists the callees the boundary allows, and heki does not follow the calls into them",
    ),
    (
        "lint",
        "measured-heuristic",
        "`measured-heuristic` is removed: `MUT107`, `OPT103`, `OPT110`, `OPT111`, `OPT121`, and `OPT130` are opt-in, so name the ones to run in `extend-select`",
    ),
    (
        "lint",
        "preview",
        "`preview` is removed: no rule is a preview rule, and a rule runs when `select` or `extend-select` names its code or name",
    ),
];

/// `problem` about the key `key` that `table` does not have, with what to do: what replaces a
/// removed key, the new name of a renamed table, the table the key belongs in (and the keys its
/// own table takes), the tables of a table it should not have opened, or the keys its table has.
pub(crate) fn explain_unknown_key(
    problem: Problem,
    layout: ConfigLayout,
    (table, key): (&str, &str),
    keys_inside: &[String],
    instead: &[String],
) -> Problem {
    let path = child(table, key);
    let kind = table.strip_suffix(SUFFIX).unwrap_or(table);
    if let Some((_, _, help)) =
        (KEY_HELP.iter()).find(|(t, removed, _)| *t == kind && *removed == key)
    {
        let problem = (instead.iter()).fold(problem.help(*help), |p, line| p.help(line.as_str()));
        // The lines written instead name a `lambda-parameters` table.
        let docs = if instead.is_empty() {
            kind
        } else {
            LAMBDA_PARAMETERS
        };
        return problem.docs(Docs::of_table(docs));
    }
    if let Some((old, new)) = RENAMED_TABLES.iter().find(|(old, _)| *old == path) {
        let header = table_name(layout, new);
        return problem
            .help(format!(
                "`{}` is now `{header}`: rename the table, its keys are the same",
                header.replacen(new, old, 1)
            ))
            .docs(Docs::of_table(new));
    }
    if let Some(kind) = table.strip_suffix(SUFFIX)
        && NOT_DEFAULTED.contains(&key)
    {
        return problem
            .help(format!(
                "`{key}` names one contract and cannot be defaulted: set it in each table of {}",
                table_name(layout, kind)
            ))
            .docs(Docs::of_table(kind));
    }
    let known = self::table(table)
        .and_then(|t| t.keys.as_deref())
        .unwrap_or_default();
    if let Some(inside) = keys_inside.iter().find(|k| known.contains(k)) {
        let header = table_name(layout, &child(table, inside));
        return problem
            .help(format!(
                "heki has no `{key}` table: its keys belong in {} itself (`{header}`)",
                table_name(layout, table)
            ))
            .docs(Docs::of_key(table, inside));
    }
    let homes: Vec<&Table> = tables()
        .iter()
        .filter(|t| t.path != table && !t.path.ends_with(SUFFIX))
        .filter(|t| {
            t.keys
                .as_ref()
                .is_some_and(|keys| keys.iter().any(|k| k == key))
        })
        .collect();
    if let Some(home) = homes.first() {
        let names: Vec<String> = homes.iter().map(|t| table_name(layout, t.path)).collect();
        let mut problem = problem.help(format!(
            "`{key}` is a key of {}: move it there",
            names.join(", ")
        ));
        if let Some((line, _)) = example(layout, home.path, key) {
            problem = problem.help(format!("for example: `{line}`"));
        }
        if !table.is_empty() && !known.is_empty() {
            let keys: Vec<String> = known.iter().map(|k| format!("`{k}`")).collect();
            problem = problem.help(format!(
                "{} takes {}",
                table_name(layout, table),
                keys.join(", ")
            ));
        }
        return problem.docs(Docs::of_key(home.path, key));
    }
    let mut problem = problem.one_of(key, known).docs(Docs::of_table(table));
    if crate::problem::nearest(key, known.iter().map(String::as_str)).is_empty() {
        problem = problem.help(format!(
            "`{key}` may be a key of a newer heki than {}: `required-version` makes an older heki refuse to run, and the changelog lists what each release adds ({})",
            crate::VERSION,
            crate::problem::CHANGELOG
        ));
    }
    problem
}

/// What the value of `key` in `table` takes, with an example.
pub(crate) fn value_help(layout: ConfigLayout, table: &str, key: &str) -> Option<String> {
    let (line, kind) = example(layout, table, key)?;
    Some(format!("`{key}` takes {kind}, for example: `{line}`"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every key of every table has an example, and each example is a value the key takes.
    #[test]
    fn every_key_has_an_example_its_table_reads() {
        // A `lambda-parameters` table takes all its keys.
        let lambda_parameters = ["passed-to", "parameter", "classes"]
            .map(|key| {
                example(ConfigLayout::TopLevel, LAMBDA_PARAMETERS, key)
                    .unwrap()
                    .0
            })
            .join("\n");
        for t in tables() {
            for key in t.keys.iter().flatten() {
                let (line, _) = example(ConfigLayout::TopLevel, t.path, key)
                    .unwrap_or_else(|| panic!("no example of `{key}` in `{}`", t.path));
                let text = match t.path {
                    "" if key == LAMBDA_PARAMETERS => format!("{line}\n{lambda_parameters}\n"),
                    "" => format!("{line}\n"),
                    LAMBDA_PARAMETERS => format!("[[{LAMBDA_PARAMETERS}]]\n{lambda_parameters}\n"),
                    "ecosystem.writes-in-order" | "ecosystem.wraps-generator" => {
                        let (table, key) = t.path.split_once('.').unwrap();
                        format!("[[{table}]]\n[{table}.{key}]\n{line}\n")
                    }
                    path if path == "lint"
                        || path == "imports"
                        || path == "library-types"
                        || path.ends_with(SUFFIX) =>
                    {
                        format!("[{path}]\n{line}\n")
                    }
                    GROUP_TABLE => format!("[groups.parser]\n{line}\n"),
                    "lint.inline-suppressions" => {
                        format!("[lint.inline-suppressions]\n{line}\n")
                    }
                    ALLOW_TABLE if key == "tools" => format!("[[{ALLOW_TABLE}]]\n{line}\n"),
                    ALLOW_TABLE => {
                        format!("[[{ALLOW_TABLE}]]\ntools = [\"type-checkers\"]\n{line}\n")
                    }
                    contract => format!("[[{contract}]]\n{line}\n"),
                };
                // Read, not folded: the example of `include` names a file that is not there.
                let parsed =
                    ConfigLayout::TopLevel.read(Path::new("heki.toml"), &text, Path::new(""));
                assert!(parsed.is_ok(), "{text}: {parsed:?}");
            }
        }
    }
}
