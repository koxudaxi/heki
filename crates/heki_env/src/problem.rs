//! What a command says when it cannot do what it was asked (a configuration it cannot read, a
//! rule it does not know, a path that does not exist): the message, where the cause is, what to
//! do about it, the page of the documentation that explains it, and the names it might have
//! meant. The command line prints it in the layout of a report, `--output-format json` as an
//! object, and the language server in its log, so all of them say the same thing.

use crate::{ConfigLayout, HekiConfig};
use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::{Serialize, Serializer};
use std::borrow::Cow;
use std::ops::Range;
use std::path::{Path, PathBuf};

/// The documentation site (`site_url` in `zensical.toml`).
pub const SITE: &str = "https://heki.koxudaxi.dev/";

/// What each release changed, on the default branch (the binary also prints its own release's
/// section with `heki version --changelog`).
pub const CHANGELOG: &str = "https://github.com/koxudaxi/heki/blob/main/CHANGELOG.md";

/// Where heki's bugs are reported.
pub const ISSUES: &str = "https://github.com/koxudaxi/heki/issues";

macro_rules! docs_pages {
    ($($variant:ident => $path:literal,)*) => {
        /// A page of the documentation, or a section of one, that heki's output points to.
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum Docs {
            $($variant,)*
        }

        impl Docs {
            /// Every page and section the output can point to.
            pub const ALL: &'static [Self] = &[$(Self::$variant,)*];

            /// The page below the site root, with the anchor of its section.
            pub const fn path(self) -> &'static str {
                match self {
                    $(Self::$variant => $path,)*
                }
            }
        }
    };
}

docs_pages! {
    Home => "",
    GettingStarted => "getting-started/",
    Configuration => "configuration/",
    CodingAgents => "coding-agents/",
    AgentSkill => "coding-agents/#agent-skill-experimental",
    InstallSkill => "coding-agents/#install-the-skill",
    LlmsTxt => "llms.txt",
    ConfigFiles => "configuration/#where-heki-finds-the-configuration",
    ConfigTables => "configuration/#which-tables-hold-the-settings",
    SourceRoots => "configuration/#module-names-follow-the-source-roots",
    TopLevel => "configuration/#top-level-settings",
    TargetVersion => "configuration/#the-default-target-version",
    RequiredVersion => "configuration/#requiring-a-heki-version",
    CheckedFiles => "configuration/#which-files-are-checked",
    Lint => "configuration/#rule-selection-toolhekilint",
    InlineSuppressions => "configuration/#denying-inline-suppressions",
    Contracts => "configuration/#contracts",
    MigratingContracts => "contracts/migrating/#removed-forms-and-keys",
    ContractNames => "contracts/#naming-a-contract",
    WriteOwners => "configuration/#write-owners",
    ReadOwners => "configuration/#read-owners",
    CallOwners => "configuration/#call-owners",
    EffectBoundaries => "configuration/#effect-boundaries",
    ReadonlyReturns => "configuration/#readonly-returns",
    Invalidation => "configuration/#invalidation",
    ImportBoundaries => "configuration/#import-boundaries",
    WalkMirrors => "configuration/#walk-mirrors",
    Groups => "configuration/#named-groups",
    AllowanceReasons => "configuration/#reasons-for-allowances",
    Include => "configuration/#several-configuration-files",
    Imports => "configuration/#imports-toolhekiimports",
    LibraryTypes => "configuration/#library-types-toolhekilibrary-types",
    Ecosystem => "configuration/#ecosystem-knowledge-toolhekiecosystem",
    LambdaParameters => "contracts/effects/#types-of-the-lambdas-parameters",
    Rules => "rules/",
    Baselines => "adoption/#ratchet-baselines",
    BaselineReasons => "adoption/#reasons-for-entries",
    Snapshots => "adoption/#effect-snapshots-mut103",
    Fixes => "fixes/#how-fix-applies-fixes",
    CliCheck => "cli-reference/#heki-check",
    CliServer => "cli-reference/#heki-server",
    CliRule => "cli-reference/#heki-rule",
    CliSnapshot => "cli-reference/#heki-snapshot",
    CliAssumptions => "cli-reference/#heki-assumptions",
    CliInspect => "cli-reference/#heki-inspect",
    CliRecommend => "cli-reference/#heki-recommend",
    CliInit => "cli-reference/#heki-init",
    CliSkillInstall => "cli-reference/#heki-skill-install",
    CliVersion => "cli-reference/#heki-version",
    Inspect => "coding-agents/#what-a-function-does-heki-inspect-experimental",
    InspectProject => "coding-agents/#facts-of-every-function-for-project-tests-experimental",
    InspectWalk => "contracts/walk-mirrors/#listing-the-places-heki-inspect-walk",
    Init => "getting-started/#set-up-a-repository-heki-init",
}

impl Docs {
    pub fn url(self) -> String {
        format!("{SITE}{}", self.path())
    }

    /// The section of the configuration page that describes the table `table` (`lint`,
    /// `write-owners`; empty for the top level).
    pub fn of_table(table: &str) -> Self {
        if table.starts_with("lint.inline-suppressions") {
            return Self::InlineSuppressions;
        }
        let table = table.split('.').next().unwrap_or_default();
        // A defaults table is described with its contract.
        match table.strip_suffix(crate::defaults::SUFFIX).unwrap_or(table) {
            "lint" => Self::Lint,
            "write-owners" => Self::WriteOwners,
            "read-owners" => Self::ReadOwners,
            "call-owners" => Self::CallOwners,
            "effect-boundaries" => Self::EffectBoundaries,
            "readonly-returns" => Self::ReadonlyReturns,
            "invalidation" => Self::Invalidation,
            "import-boundaries" => Self::ImportBoundaries,
            "walk-mirrors" => Self::WalkMirrors,
            "imports" => Self::Imports,
            "library-types" => Self::LibraryTypes,
            "ecosystem" => Self::Ecosystem,
            "lambda-parameters" => Self::LambdaParameters,
            "groups" => Self::Groups,
            "include" => Self::Include,
            _ => Self::TopLevel,
        }
    }

    /// The section that describes the key `key` of the table `table`: a top-level key with a
    /// section of its own has it.
    pub fn of_key(table: &str, key: &str) -> Self {
        match (table, key) {
            ("", "target-version") => Self::TargetVersion,
            ("", "exclude" | "extend-exclude") => Self::CheckedFiles,
            ("", "required-version") => Self::RequiredVersion,
            ("", "src") => Self::SourceRoots,
            ("", "baseline") => Self::Baselines,
            ("", table) => Self::of_table(table),
            ("lint", "inline-suppressions") => Self::InlineSuppressions,
            (table, _) => Self::of_table(table),
        }
    }
}

impl Serialize for Docs {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.url())
    }
}

/// The URL of one of the pages and sections of [`Docs::ALL`].
impl JsonSchema for Docs {
    fn schema_name() -> Cow<'static, str> {
        "Docs".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        let urls: Vec<String> = Self::ALL.iter().map(|d| d.url()).collect();
        json_schema!({
            "description": "The page of the documentation, or the section of one, that explains it.",
            "type": "string",
            "enum": urls,
        })
    }
}

/// The name of the report of a file that does not parse or decode, which is of no rule: the
/// name Ruff and ty give a syntax error. A Python file that is not text in its encoding is a
/// syntax error to Python too.
pub const INVALID_SYNTAX: &str = "invalid-syntax";

/// The settings that ask for the reports on suppression comments. Such a report is of no rule
/// and takes its setting as its name.
pub mod suppression_settings {
    pub const REPORT_UNUSED: &str = "report-unused-suppressions";
    pub const REQUIRE_CODES: &str = "require-suppression-codes";
    pub const INLINE: &str = "inline-suppressions";
}

/// The page of the rule named `slug`. A report of no rule has the section that describes it
/// instead: for [`INVALID_SYNTAX`], the section on the files heki checks, which says how to leave
/// a file out, and for the name of a setting of [`suppression_settings`], the section that lists
/// the setting.
pub fn rule_page(slug: &str) -> String {
    use suppression_settings::{INLINE, REPORT_UNUSED, REQUIRE_CODES};
    match slug {
        INVALID_SYNTAX => Docs::CheckedFiles.url(),
        REPORT_UNUSED | REQUIRE_CODES | INLINE => Docs::Lint.url(),
        _ => format!("{SITE}rules/{slug}/"),
    }
}

/// A file, and a position in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Location {
    pub path: PathBuf,
    /// The 1-based line and byte column, when the cause is at one.
    pub position: Option<(u32, u32)>,
}

/// `path`, and `line` and `column` when there is a position.
impl JsonSchema for Location {
    fn schema_name() -> Cow<'static, str> {
        "Location".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "title": Self::schema_name(),
            "description": "A file, and a position in it.",
            "type": "object",
            "properties": {
                "path": {
                    "description": "The file, as `heki check` prints paths.",
                    "type": "string",
                },
                "line": {
                    "description": "The 1-based line, when the cause is at a position.",
                    "type": "integer",
                    "minimum": 0,
                    "format": "uint32",
                },
                "column": {
                    "description": "The 1-based byte column; written with `line`.",
                    "type": "integer",
                    "minimum": 0,
                    "format": "uint32",
                },
            },
            "required": ["path"],
            "additionalProperties": false,
        })
    }
}

impl Serialize for Location {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap as _;
        let mut map = serializer.serialize_map(None)?;
        map.serialize_entry("path", &self.path.to_string_lossy())?;
        if let Some((line, column)) = self.position {
            map.serialize_entry("line", &line)?;
            map.serialize_entry("column", &column)?;
        }
        map.end()
    }
}

/// A value of the configuration, found again in the configuration file to show where it is:
/// the first `value` (an entry of an array, or the whole value) of the key `key` in the table
/// `table` (`lint`, `write-owners`; empty for the top level), in the entry named `entry` of an
/// array of tables (a table without a name is named ``). `None` matches any key or value.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Setting {
    pub table: String,
    pub entry: Option<String>,
    pub key: Option<String>,
    pub value: Option<String>,
}

impl Setting {
    /// A `table.key` context, as contract errors name the key they read.
    pub fn of_context(context: &str, value: Option<&str>) -> Self {
        let (table, key) = context.split_once('.').unwrap_or((context, ""));
        Self {
            table: table.to_owned(),
            entry: None,
            key: (!key.is_empty()).then(|| key.to_owned()),
            value: value.map(str::to_owned),
        }
    }
}

/// What a command could not do, and how to fix it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, JsonSchema, thiserror::Error)]
#[error("{message}")]
#[schemars(deny_unknown_fields)]
pub struct Problem {
    /// What went wrong.
    pub message: String,
    /// Where the cause is, when it is in a file: `path`, and `line` and `column` when it is at
    /// a position.
    #[serde(flatten)]
    pub location: Option<Location>,
    /// What to do about it, one step per line.
    pub help: Vec<String>,
    /// The page of the documentation that explains it.
    pub docs: Option<Docs>,
    /// The names it might have meant, the closest first.
    pub candidates: Vec<String>,
    /// Every entry of the configuration it is about, when the help names only the first ones.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub entries: Vec<RemovedEntry>,
    /// The value of the configuration it is about, until [`Problem::locate`] finds it.
    #[serde(skip)]
    #[schemars(skip)]
    pub setting: Option<Setting>,
}

impl Problem {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            ..Self::default()
        }
    }

    pub fn help(mut self, help: impl Into<String>) -> Self {
        self.help.push(help.into());
        self
    }

    pub fn docs(mut self, docs: Docs) -> Self {
        self.docs = Some(docs);
        self
    }

    /// The candidates, with a help line offering the first ones.
    pub fn did_you_mean(mut self, candidates: Vec<String>) -> Self {
        if let Some(line) = did_you_mean(&candidates) {
            self.help.insert(0, line);
        }
        self.candidates = candidates;
        self
    }

    /// `word`, which is none of `names`: the names that look like it, else all of them.
    pub fn one_of<S: AsRef<str>>(self, word: &str, names: &[S]) -> Self {
        let near = nearest(word, names.iter().map(AsRef::as_ref));
        if near.is_empty() {
            let listed: Vec<String> = names.iter().map(|n| format!("`{}`", n.as_ref())).collect();
            let mut problem = self.help(format!("expected one of {}", listed.join(", ")));
            problem.candidates = names.iter().map(|n| n.as_ref().to_owned()).collect();
            problem
        } else {
            self.did_you_mean(near.into_iter().map(str::to_owned).collect())
        }
    }

    pub fn at(mut self, path: &Path, line: u32, column: u32) -> Self {
        self.location = Some(Location {
            path: path.to_path_buf(),
            position: Some((line, column)),
        });
        self
    }

    /// The cause is the file at `path` as a whole.
    pub fn at_file(mut self, path: &Path) -> Self {
        self.location = Some(Location {
            path: path.to_path_buf(),
            position: None,
        });
        self
    }

    pub fn setting(mut self, setting: Setting) -> Self {
        self.setting = Some(setting);
        self
    }

    /// The location of its configuration value: where `config_file`, the file the run read its
    /// configuration from, or a file its `include` lists writes it, else the group a list took
    /// it from.
    pub fn locate(self, config_file: Option<&Path>) -> Self {
        let wanted = self.setting.as_ref().filter(|_| self.location.is_none());
        let found = wanted
            .zip(config_file)
            .and_then(|(setting, main)| find_setting(main, setting));
        match found {
            Some((path, (line, column))) => self.at(&path, line, column),
            None => self,
        }
    }
}

/// Where `main`, a configuration file, or a file its `include` lists writes `setting`, else the
/// group a list took it from: the file, and the line and column.
pub fn find_setting(main: &Path, setting: &Setting) -> Option<(PathBuf, (u32, u32))> {
    (find_settings(main, setting).into_iter().next())
        .or_else(|| crate::fold::group_origin(main, setting))
}

/// Every place `main` and the files its `include` lists write `setting`, in their order: one for
/// each table that writes it. A contract without `name` is named by its subject
/// ([`crate::HekiConfig::derived_names`]), which no table writes, so an entry name that no table
/// has is looked for in the tables without one.
pub fn find_settings(main: &Path, setting: &Setting) -> Vec<(PathBuf, (u32, u32))> {
    let table = Setting {
        key: None,
        value: None,
        ..setting.clone()
    };
    let derived = setting
        .entry
        .as_deref()
        .is_some_and(|entry| !entry.is_empty())
        && settings_in_files(main, &table).is_empty();
    if !derived {
        return settings_in_files(main, setting);
    }
    let unnamed = Setting {
        entry: Some(String::new()),
        ..setting.clone()
    };
    settings_in_files(main, &unnamed)
}

/// [`find_settings`] of the tables named as `setting` says, searching every file's explicit
/// tables before falling back to defaults tables, and preferring direct value matches over nested
/// selector fields so neither an unused main-file default nor a nested valid field shadows the
/// offending entry.
fn settings_in_files(main: &Path, setting: &Setting) -> Vec<(PathBuf, (u32, u32))> {
    let included = crate::included_files(main);
    let files: Vec<(PathBuf, String, ConfigLayout)> =
        std::iter::once((main.to_path_buf(), ConfigLayout::of(main)))
            .chain(included.into_iter().map(|p| (p, ConfigLayout::TopLevel)))
            .map(|(path, layout)| {
                let text = std::fs::read_to_string(&path).unwrap_or_default();
                (path, text, layout)
            })
            .collect();
    let collect = |locate: fn(&str, ConfigLayout, &Setting, SpanMode) -> Vec<Range<usize>>,
                   mode: SpanMode| {
        files
            .iter()
            .flat_map(|(path, text, layout)| {
                (locate(text, *layout, setting, mode).into_iter())
                    .map(|at| (path.clone(), line_column(text, at.start)))
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>()
    };
    let explicit_direct = collect(locate_explicit, SpanMode::Direct);
    if !explicit_direct.is_empty() {
        return explicit_direct;
    }
    if setting.key.is_some() {
        let defaults_direct = collect(locate_defaults, SpanMode::Direct);
        if !defaults_direct.is_empty() {
            return defaults_direct;
        }
    }
    if setting.value.is_none() {
        return Vec::new();
    }
    let explicit_nested = collect(locate_explicit, SpanMode::Nested);
    if !explicit_nested.is_empty() || setting.key.is_none() {
        return explicit_nested;
    }
    collect(locate_defaults, SpanMode::Nested)
}

/// An entry of the configuration written in a form heki no longer reads, and how it is written
/// now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct RemovedEntry {
    /// The key that lists it, as `table.key` (`write-owners.allowed-writers`).
    pub key: String,
    /// The entry as it is written.
    pub entry: String,
    /// The entries to write in its place.
    pub instead: Vec<String>,
    /// How what `instead` selects differs from what the entry selected, when no entry of the
    /// key selects the same: `instead` is then the closest spelling.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub differs: Option<String>,
    /// Where it is written, when the configuration says.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub place: Option<crate::EntryPlace>,
}

/// An error that says what to do about it.
pub trait Explain {
    fn explain(&self) -> Problem;
}

impl Explain for Problem {
    fn explain(&self) -> Problem {
        self.clone()
    }
}

/// "did you mean `a` or `b`?" for the first two of `candidates`.
fn did_you_mean(candidates: &[String]) -> Option<String> {
    let quoted: Vec<String> = candidates
        .iter()
        .take(2)
        .map(|c| format!("`{c}`"))
        .collect();
    (!quoted.is_empty()).then(|| format!("did you mean {}?", quoted.join(" or ")))
}

/// The candidates that look like `word`, the closest first: at most three, each as similar as
/// `clap` requires for its own suggestions (a Jaro similarity above 0.7, ignoring case).
pub fn nearest<'c>(word: &str, candidates: impl IntoIterator<Item = &'c str>) -> Vec<&'c str> {
    let word = word.to_lowercase();
    let mut scored: Vec<(f64, &str)> = candidates
        .into_iter()
        .map(|c| (strsim::jaro(&word, &c.to_lowercase()), c))
        .filter(|(score, _)| *score > 0.7)
        .collect();
    scored.sort_by(|a, b| b.0.total_cmp(&a.0));
    scored.into_iter().take(3).map(|(_, c)| c).collect()
}

/// The 1-based line and byte column of byte `offset` of `text`.
pub fn line_column(text: &str, offset: usize) -> (u32, u32) {
    let before = &text[..offset.min(text.len())];
    let line = before.matches('\n').count() + 1;
    let column = before.len() - before.rfind('\n').map_or(0, |i| i + 1) + 1;
    (to_u32(line), to_u32(column))
}

/// The byte offsets at which the lines of a text start, so each position of the text is found
/// without scanning the text before it again.
pub struct LineStarts(Vec<usize>);

impl LineStarts {
    pub fn of(text: &str) -> Self {
        let newlines = text.match_indices('\n').map(|(i, _)| i + 1);
        Self(std::iter::once(0).chain(newlines).collect())
    }

    /// [`line_column`] of `offset` in the text these starts are of.
    pub fn line_column(&self, text: &str, offset: usize) -> (u32, u32) {
        let offset = offset.min(text.len());
        let line = self.0.partition_point(|start| *start <= offset);
        (to_u32(line), to_u32(offset - self.0[line - 1] + 1))
    }
}

fn to_u32(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

#[derive(Clone, Copy)]
enum SpanMode {
    Direct,
    Nested,
}

/// The spans of `setting` in the configuration `text`, one for each table that writes it: in its
/// own tables, else, for a key an entry of a contract leaves to its defaults, in the contract's
/// defaults table.
#[cfg(test)]
fn locate_settings(text: &str, layout: ConfigLayout, setting: &Setting) -> Vec<Range<usize>> {
    for mode in [SpanMode::Direct, SpanMode::Nested] {
        let found = locate_explicit(text, layout, setting, mode);
        if !found.is_empty() {
            return found;
        }
        if setting.key.is_some() {
            let found = locate_defaults(text, layout, setting, mode);
            if !found.is_empty() {
                return found;
            }
        }
    }
    Vec::new()
}

fn locate_explicit(
    text: &str,
    layout: ConfigLayout,
    setting: &Setting,
    mode: SpanMode,
) -> Vec<Range<usize>> {
    let doc = toml_edit::Document::parse(text).ok();
    let Some(root) = (doc.as_ref()).and_then(|doc| settings_root(doc.as_table(), layout)) else {
        return Vec::new();
    };
    locate_in(
        root,
        &setting.table,
        setting.entry.as_deref(),
        setting,
        mode,
    )
}

fn locate_defaults(
    text: &str,
    layout: ConfigLayout,
    setting: &Setting,
    mode: SpanMode,
) -> Vec<Range<usize>> {
    let doc = toml_edit::Document::parse(text).ok();
    let Some(root) = (doc.as_ref()).and_then(|doc| settings_root(doc.as_table(), layout)) else {
        return Vec::new();
    };
    let defaults = match setting.table.split_once('.') {
        Some((kind, rest)) => format!("{kind}{}.{rest}", crate::defaults::SUFFIX),
        None => format!("{}{}", setting.table, crate::defaults::SUFFIX),
    };
    locate_in(root, &defaults, None, setting, mode)
}

/// The span of the key and value of `setting` in each of the tables of `table` that writes it,
/// those of the entry named `entry` only when there is one: its `name`, or the `passed-to` of a
/// table without one (a `lambda-parameters` table), else ``.
fn locate_in(
    root: &dyn toml_edit::TableLike,
    table: &str,
    entry: Option<&str>,
    setting: &Setting,
    mode: SpanMode,
) -> Vec<Range<usize>> {
    let mut tables = vec![root];
    for part in table.split('.').filter(|p| !p.is_empty()) {
        tables = tables
            .into_iter()
            .filter_map(|t| t.get(part))
            .flat_map(table_items)
            .collect();
    }
    tables
        .into_iter()
        .filter(|t| {
            let named = t.get("name").or_else(|| t.get("passed-to"));
            let named = named.map_or(Some(""), toml_edit::Item::as_str);
            entry.is_none_or(|name| named == Some(name))
        })
        .filter_map(|t| {
            let keys: Vec<&str> = t.iter().map(|(k, _)| k).collect();
            keys.into_iter()
                .filter(|k| setting.key.as_deref().is_none_or(|wanted| wanted == *k))
                .find_map(|k| {
                    let (key, item) = t.get_key_value(k)?;
                    match &setting.value {
                        None => key.span(),
                        Some(value) => value_span(item, value, mode),
                    }
                })
        })
        .collect()
}

/// The table that holds the settings in a file of `layout`.
pub(crate) fn settings_root(
    doc: &toml_edit::Table,
    layout: ConfigLayout,
) -> Option<&dyn toml_edit::TableLike> {
    match layout.table_prefix() {
        Some(_) => doc.get("tool")?.get("heki")?.as_table_like(),
        None => Some(doc),
    }
}

/// The tables an item holds: itself, or each table of an array of tables.
pub(crate) fn table_items(item: &toml_edit::Item) -> Vec<&dyn toml_edit::TableLike> {
    (tables_at(item).into_iter()).map(|(t, _)| t).collect()
}

/// [`table_items`], each with the offset where it starts: its header, or its `{` when inline.
pub(crate) fn tables_at(item: &toml_edit::Item) -> Vec<(&dyn toml_edit::TableLike, Option<usize>)> {
    let start = |span: Option<Range<usize>>| span.map(|s| s.start);
    if let Some(array) = item.as_array_of_tables() {
        return array
            .iter()
            .map(|t| (t as &dyn toml_edit::TableLike, start(t.span())))
            .collect();
    }
    if let Some(array) = item.as_array() {
        return array
            .iter()
            .filter_map(|v| v.as_inline_table())
            .map(|t| (t as &dyn toml_edit::TableLike, start(t.span())))
            .collect();
    }
    let at = |t: &toml_edit::Table| start(t.span());
    (item.as_table_like().into_iter())
        .map(|t| (t, item.as_table().and_then(at)))
        .collect()
}

/// The span of `value` in `item`: direct strings/array string entries in `SpanMode::Direct`,
/// or values inside nested inline tables/subtables/arrays of tables in `SpanMode::Nested`.
fn value_span(item: &toml_edit::Item, value: &str, mode: SpanMode) -> Option<Range<usize>> {
    if let Some(item) = item.as_value() {
        return match mode {
            SpanMode::Direct => direct_value_span(item, value),
            SpanMode::Nested => nested_value_span(item, value),
        };
    }
    if !matches!(mode, SpanMode::Nested) {
        return None;
    }
    if let Some(tables) = item.as_array_of_tables() {
        return tables.iter().find_map(|t| table_value_span(t, value));
    }
    table_value_span(item.as_table()?, value)
}

fn table_value_span(table: &dyn toml_edit::TableLike, value: &str) -> Option<Range<usize>> {
    table.iter().find_map(|(_, item)| {
        value_span(item, value, SpanMode::Direct)
            .or_else(|| value_span(item, value, SpanMode::Nested))
    })
}

fn direct_value_span(item: &toml_edit::Value, value: &str) -> Option<Range<usize>> {
    if item.as_str() == Some(value) {
        return item.span();
    }
    item.as_array()?
        .iter()
        .find(|v| v.as_str() == Some(value))
        .and_then(toml_edit::Value::span)
}

fn nested_value_span(item: &toml_edit::Value, value: &str) -> Option<Range<usize>> {
    if let Some(array) = item.as_array() {
        return array.iter().find_map(|v| nested_value_span(v, value));
    }
    table_value_span(item.as_inline_table()?, value)
}

type FieldLines = std::collections::HashMap<(String, String), u32>;
type FieldGroups = std::collections::HashMap<String, Vec<String>>;
type TableIndex = std::collections::HashMap<(u32, u32), (FieldLines, FieldGroups)>;
type GroupEntries = std::collections::HashMap<String, (PathBuf, Vec<(String, u32)>)>;

/// Values inside specific table entries of a parsed configuration file, indexed in one pass by
/// `(field_path, value)` so callers never reparse the file per entry or confuse different fields.
pub struct TableLookup {
    tables: TableIndex,
}

impl TableLookup {
    /// Index string values (and their first 1-based line) inside each table entry starting at
    /// one of `wanted` (`(line, column)`, 1-based) in `path`.
    pub fn open(path: &Path, wanted: &[(u32, u32)]) -> Option<Self> {
        let text = std::fs::read_to_string(path).ok()?;
        let doc = toml_edit::Document::parse(&text).ok()?;
        let starts = LineStarts::of(&text);
        let wanted: std::collections::HashSet<(u32, u32)> = wanted.iter().copied().collect();
        let mut tables = TableIndex::new();
        index_tables(doc.as_table(), &starts, &text, &wanted, &mut tables);
        Some(Self { tables })
    }

    /// The first 1-based line of `value` at dotted `field` inside the table entry starting at
    /// `(line, column)`.
    pub fn line_of_value(&self, line: u32, column: u32, field: &str, value: &str) -> Option<u32> {
        self.tables
            .get(&(line, column))?
            .0
            .get(&(field.to_owned(), value.to_owned()))
            .copied()
    }

    /// Group names referenced by `@name` entries at dotted `field` inside the table entry starting
    /// at `(line, column)`.
    pub fn groups_at(&self, line: u32, column: u32, field: &str) -> &[String] {
        self.tables
            .get(&(line, column))
            .and_then(|(_, groups)| groups.get(field))
            .map_or(&[], Vec::as_slice)
    }
}

/// Find the defining file, group name, and 1-based line of `value` when reached through one of
/// `group_names` in `main` or its included files.
pub fn find_group_value(
    main: &Path,
    group_names: &[String],
    value: &str,
) -> Option<(PathBuf, String, u32)> {
    let groups = load_groups(main);
    let mut stack: Vec<String> = group_names.iter().rev().cloned().collect();
    let mut visited = std::collections::HashSet::new();
    while let Some(name) = stack.pop() {
        if !visited.insert(name.clone()) {
            continue;
        }
        let Some((path, entries)) = groups.get(&name) else {
            continue;
        };
        for (text, line) in entries {
            if text == value {
                return Some((path.clone(), name, *line));
            }
            if let Some(nested) = text.strip_prefix('@') {
                stack.push(nested.to_owned());
            }
        }
    }
    None
}

fn load_groups(main: &Path) -> GroupEntries {
    let mut out = GroupEntries::new();
    let included = crate::included_files(main);
    for (path, layout) in std::iter::once((main.to_path_buf(), ConfigLayout::of(main)))
        .chain(included.into_iter().map(|p| (p, ConfigLayout::TopLevel)))
    {
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        let Ok(doc) = toml_edit::Document::parse(&text) else {
            continue;
        };
        let Some(root) = settings_root(doc.as_table(), layout) else {
            continue;
        };
        let Some(groups) = root
            .get(crate::fold::GROUPS)
            .and_then(|g| g.as_table_like())
        else {
            continue;
        };
        let starts = LineStarts::of(&text);
        for (name, item) in groups.iter() {
            let list = item
                .as_array()
                .or_else(|| item.as_table_like()?.get("entries")?.as_array());
            let Some(list) = list else {
                continue;
            };
            let entries = list
                .iter()
                .filter_map(|v| {
                    let s = v.as_str()?;
                    let line = starts.line_column(&text, v.span()?.start).0;
                    Some((s.to_owned(), line))
                })
                .collect();
            out.insert(name.to_owned(), (path.clone(), entries));
        }
    }
    out
}

fn index_tables(
    table: &dyn toml_edit::TableLike,
    starts: &LineStarts,
    text: &str,
    wanted: &std::collections::HashSet<(u32, u32)>,
    out: &mut TableIndex,
) {
    for (_, item) in table.iter() {
        if let Some(v) = item.as_value() {
            index_value_tables(v, starts, text, wanted, out);
        } else if let Some(tables) = item.as_array_of_tables() {
            for t in tables {
                record_table(t, t.span(), starts, text, wanted, out);
                index_tables(t, starts, text, wanted, out);
            }
        } else if let Some(t) = item.as_table() {
            index_tables(t, starts, text, wanted, out);
        }
    }
}

fn index_value_tables(
    value: &toml_edit::Value,
    starts: &LineStarts,
    text: &str,
    wanted: &std::collections::HashSet<(u32, u32)>,
    out: &mut TableIndex,
) {
    if let Some(array) = value.as_array() {
        for v in array {
            index_value_tables(v, starts, text, wanted, out);
        }
    } else if let Some(table) = value.as_inline_table() {
        record_table(table, table.span(), starts, text, wanted, out);
        index_tables(table, starts, text, wanted, out);
    }
}

fn record_table(
    table: &dyn toml_edit::TableLike,
    span: Option<Range<usize>>,
    starts: &LineStarts,
    text: &str,
    wanted: &std::collections::HashSet<(u32, u32)>,
    out: &mut TableIndex,
) {
    if let Some(at) = span.map(|s| starts.line_column(text, s.start))
        && wanted.contains(&at)
    {
        let mut values = FieldLines::new();
        let mut groups = FieldGroups::new();
        collect_table_strings(table, "", starts, text, &mut values, &mut groups);
        out.insert(at, (values, groups));
    }
}

fn collect_table_strings(
    table: &dyn toml_edit::TableLike,
    prefix: &str,
    starts: &LineStarts,
    text: &str,
    out: &mut FieldLines,
    groups: &mut FieldGroups,
) {
    for (key, item) in table.iter() {
        let field = if prefix.is_empty() {
            key.to_owned()
        } else {
            format!("{prefix}.{key}")
        };
        if let Some(v) = item.as_value() {
            collect_value_strings(v, &field, starts, text, out, groups);
        } else if let Some(tables) = item.as_array_of_tables() {
            for t in tables {
                collect_table_strings(t, &field, starts, text, out, groups);
            }
        } else if let Some(t) = item.as_table() {
            collect_table_strings(t, &field, starts, text, out, groups);
        }
    }
}

fn collect_value_strings(
    value: &toml_edit::Value,
    field: &str,
    starts: &LineStarts,
    text: &str,
    out: &mut FieldLines,
    groups: &mut FieldGroups,
) {
    if let Some(s) = value.as_str() {
        if let Some(name) = s.strip_prefix('@') {
            groups
                .entry(field.to_owned())
                .or_default()
                .push(name.to_owned());
        }
        if let Some(span) = value.span() {
            let line = starts.line_column(text, span.start).0;
            out.entry((field.to_owned(), s.to_owned())).or_insert(line);
        }
    } else if let Some(array) = value.as_array() {
        for v in array {
            collect_value_strings(v, field, starts, text, out, groups);
        }
    } else if let Some(table) = value.as_inline_table() {
        collect_table_strings(table, field, starts, text, out, groups);
    }
}

/// Whether the setting `table` is an array of tables (`[[tool.heki.write-owners]]`): a contract
/// kind, `ecosystem`, `lambda-parameters`, and the allow tables of `lint.inline-suppressions`.
pub(crate) fn holds_tables(table: &str) -> bool {
    HekiConfig::CONTRACT_KEYS.contains(&table)
        || table == "ecosystem"
        || table == "lambda-parameters"
        || table == crate::inline_suppressions::ALLOW_TABLE
}

/// The name a configuration file writes `table` with: `[tool.heki.lint]` in a `pyproject.toml`,
/// `[lint]` in a `heki.toml`; `[tool.heki]` or "the top level" for the top level.
pub fn table_name(layout: ConfigLayout, table: &str) -> String {
    let (open, close) = if holds_tables(table) {
        ("[[", "]]")
    } else {
        ("[", "]")
    };
    match (layout.table_prefix(), table) {
        (Some(prefix), "") => format!("[{prefix}]"),
        (None, "") => "the top level".to_owned(),
        (Some(prefix), table) => format!("{open}{prefix}.{table}{close}"),
        (None, table) => format!("{open}{table}{close}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nearest_names_look_like_the_word() {
        let codes = ["MUT101", "MUT119", "EFF101", "OPT101"];
        assert_eq!(nearest("MUT999", codes), ["MUT119"]);
        assert_eq!(nearest("mut101", codes)[0], "MUT101");
        assert!(nearest("zzz", codes).is_empty());
        let keys = ["select", "extend-select", "ignore"];
        assert_eq!(nearest("selct", keys)[0], "select");
    }

    #[test]
    fn did_you_mean_offers_two() {
        assert_eq!(did_you_mean(&[]), None);
        let three = ["a", "b", "c"].map(str::to_owned);
        assert_eq!(
            did_you_mean(&three).as_deref(),
            Some("did you mean `a` or `b`?")
        );
    }

    #[test]
    fn line_columns_are_one_based() {
        assert_eq!(line_column("ab\ncd", 0), (1, 1));
        assert_eq!(line_column("ab\ncd", 4), (2, 2));
        assert_eq!(line_column("ab", 9), (1, 3));
        for text in ["ab\ncd", "ab\n", "\n\nx", ""] {
            let starts = LineStarts::of(text);
            for offset in 0..text.len() + 3 {
                assert_eq!(
                    starts.line_column(text, offset),
                    line_column(text, offset),
                    "{text:?} at {offset}"
                );
            }
        }
    }

    #[test]
    fn settings_are_found_in_their_tables() {
        let text = "[tool.heki.lint]\nselect = [\"EFF\", \"MUT999\"]\n\n[[tool.heki.write-owners]]\nname = \"a\"\ntargets = [\"x\"]\n\n[[tool.heki.write-owners]]\nname = \"b\"\ntargets = [\"x\"]\n";
        let at = |table: &str, entry: Option<&str>, key: Option<&str>, value: Option<&str>| {
            let setting = Setting {
                table: table.to_owned(),
                entry: entry.map(str::to_owned),
                key: key.map(str::to_owned),
                value: value.map(str::to_owned),
            };
            (locate_settings(text, ConfigLayout::PyProject, &setting).first())
                .map(|span| line_column(text, span.start))
        };
        assert_eq!(
            at("lint", None, Some("select"), Some("MUT999")),
            Some((2, 18))
        );
        assert_eq!(at("lint", None, Some("select"), None), Some((2, 1)));
        assert_eq!(
            at("write-owners", Some("b"), Some("targets"), Some("x")),
            Some((10, 12))
        );
        assert_eq!(at("write-owners", None, None, Some("x")), Some((6, 12)));
        assert_eq!(at("lint", None, Some("ignore"), None), None);
        assert_eq!(at("missing", None, None, None), None);
        let inline = "lint = { select = \"EFF\" }\necosystem = [{ symbol = \"m.f\" }]\n";
        let found = |setting: &Setting| {
            (locate_settings(inline, ConfigLayout::TopLevel, setting).first())
                .map(|span| line_column(inline, span.start))
        };
        assert_eq!(
            found(&Setting::of_context("lint.select", Some("EFF"))),
            Some((1, 19))
        );
        assert_eq!(
            found(&Setting::of_context("ecosystem.symbol", Some("m.f"))),
            Some((2, 25))
        );
        assert_eq!(
            found(&Setting::of_context("ecosystem", None)),
            Some((2, 16))
        );
        assert!(locate_settings("[", ConfigLayout::TopLevel, &Setting::default()).is_empty());
        assert!(
            locate_settings("x = 1\n", ConfigLayout::PyProject, &Setting::default()).is_empty()
        );
        let selector = "\
[[tool.heki.call-owners]]
targets = [\"pkg.m.Store.save\"]
allowed-callers = [
  { modules = [\"pkg.[bad\"], exclude = [
    \"pkg.m:run\"
  ] }
]

[[tool.heki.write-owners]]
targets = [\"pkg.m.Store.data\"]

[[tool.heki.write-owners.allowed-writers]]
modules = [\"pkg.[also-bad\"]

[[tool.heki.write-owners]]
name = \"dotted\"

[[tool.heki.write-owners.targets]]
classes.modules = [\"shop\"]
classes.exclude = [\"shop:run\"]
key = \"shop:run\"

[[tool.heki.effect-boundaries]]
scopes = [{ modules = [\"shop.core\"] }, \"shop.core\"]
";
        let in_selector = |context: &str, value: &str| {
            let setting = Setting::of_context(context, Some(value));
            (locate_settings(selector, ConfigLayout::PyProject, &setting).first())
                .map(|span| line_column(selector, span.start))
        };
        assert_eq!(
            in_selector("call-owners.allowed-callers", "pkg.[bad"),
            Some((4, 16))
        );
        assert_eq!(
            in_selector("call-owners.allowed-callers", "pkg.m:run"),
            Some((5, 5))
        );
        assert_eq!(
            in_selector("write-owners.allowed-writers", "pkg.[also-bad"),
            Some((13, 12))
        );
        assert_eq!(
            in_selector("write-owners.targets", "shop:run"),
            Some((20, 20))
        );
        assert_eq!(
            in_selector("effect-boundaries.scopes", "shop.core"),
            Some((24, 40))
        );
        let defaulted = "\
[import-boundaries-defaults]
exclude = [{ importer = \"app\", imported = \"pkg.parse\" }]

[[import-boundaries]]
name = \"no-parse-module\"
importers = [\"app\"]
forbid-imports = [\"pkg.lex\"]
";
        let setting = Setting {
            table: "import-boundaries.exclude".to_owned(),
            entry: None,
            key: Some("imported".to_owned()),
            value: Some("pkg.parse".to_owned()),
        };
        assert_eq!(
            locate_settings(defaulted, ConfigLayout::TopLevel, &setting)
                .first()
                .map(|span| line_column(defaulted, span.start)),
            Some((2, 43))
        );
    }

    #[test]
    fn table_lookup_finds_nested_entries_by_exact_start() {
        let dir = std::env::temp_dir().join(format!("heki_table_lookup_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let file = dir.join("pyproject.toml");
        std::fs::write(
            &file,
            "\
[[tool.heki.call-owners]]
targets = [\"pkg.m.Store.save\"]
allowed-callers = [
  { modules = [\"a\"] }, { modules = [\"pkg\"], exclude = [
    \"pkg.m:run\"
  ] }
]

[[tool.heki.write-owners]]
targets = [\"pkg.m.Store.data\"]

[[tool.heki.write-owners.allowed-writers]]
modules = [\"pkg\"]
exclude = [
  \"pkg.m:write\"
]

[[tool.heki.write-owners]]
name = \"dotted\"

[[tool.heki.write-owners.targets]]
classes.modules = [\"shop\"]
classes.exclude = [\"shop:run\"]
key = \"shop:run\"

[[tool.heki.write-owners]]
name = \"field-order\"

[[tool.heki.write-owners.targets]]
classes.names = [\"Store{,.*}\"]
attributes = \"*\"
exclude = [\"Store{,.*}\"]

[[tool.heki.call-owners]]
name = \"nested-aot\"

[[tool.heki.call-owners.allowed-callers]]
modules = [\"pkg\"]

[[tool.heki.call-owners.allowed-callers.exclude]]
modules = [\"pkg.x\"]
exclude = [
  \"pkg.x:run\"
]

[tool.heki.groups]
g = { reason = \"old\", entries = [
  { modules = [\"pkg\"], exclude = [
    \"pkg.m:grouped\"
  ] }
] }
",
        )
        .unwrap();
        let wanted = [(4, 24), (12, 1), (21, 1), (29, 1), (37, 1), (48, 3)];
        let lookup = TableLookup::open(&file, &wanted).unwrap();
        assert_eq!(lookup.line_of_value(4, 24, "exclude", "pkg.m:run"), Some(5));
        assert_eq!(
            lookup.line_of_value(12, 1, "exclude", "pkg.m:write"),
            Some(15)
        );
        assert_eq!(
            lookup.line_of_value(21, 1, "classes.exclude", "shop:run"),
            Some(23)
        );
        assert_eq!(
            lookup.line_of_value(29, 1, "exclude", "Store{,.*}"),
            Some(32)
        );
        assert_eq!(
            lookup.line_of_value(37, 1, "exclude.exclude", "pkg.x:run"),
            Some(43)
        );
        assert_eq!(
            lookup.line_of_value(48, 3, "exclude", "pkg.m:grouped"),
            Some(49)
        );
        assert_eq!(
            lookup.line_of_value(4, 24, "exclude", "pkg.m:missing"),
            None
        );
        assert_eq!(lookup.line_of_value(4, 3, "exclude", "pkg.m:run"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tables_are_named_as_the_file_writes_them() {
        assert_eq!(table_name(ConfigLayout::PyProject, ""), "[tool.heki]");
        assert_eq!(table_name(ConfigLayout::TopLevel, ""), "the top level");
        assert_eq!(
            table_name(ConfigLayout::PyProject, "lint"),
            "[tool.heki.lint]"
        );
        assert_eq!(
            table_name(ConfigLayout::TopLevel, "write-owners"),
            "[[write-owners]]"
        );
    }

    #[test]
    fn docs_name_the_section_of_each_key() {
        for (table, key, docs) in [
            ("", "target-version", Docs::TargetVersion),
            ("", "extend-exclude", Docs::CheckedFiles),
            ("", "baseline", Docs::Baselines),
            ("", "write-owners", Docs::WriteOwners),
            ("read-owners", "targets", Docs::ReadOwners),
            ("call-owners", "targets", Docs::CallOwners),
            ("effect-boundaries", "forbid", Docs::EffectBoundaries),
            ("readonly-returns", "deep", Docs::ReadonlyReturns),
            ("invalidation", "invalidators", Docs::Invalidation),
            ("import-boundaries", "reach", Docs::ImportBoundaries),
            ("imports", "cycle-edges", Docs::Imports),
            ("library-types", "python", Docs::LibraryTypes),
            ("lint.severity", "MUT101", Docs::Lint),
        ] {
            assert_eq!(Docs::of_key(table, key), docs, "{table}.{key}");
        }
        assert_eq!(Docs::of_key("", "src"), Docs::SourceRoots);
        assert_eq!(Docs::of_key("", "lint"), Docs::Lint);
        assert_eq!(Docs::of_key("", "nope"), Docs::TopLevel);
        assert_eq!(
            Docs::of_key("ecosystem.writes-in-order", "arg"),
            Docs::Ecosystem
        );
        assert_eq!(
            serde_json::to_value(Docs::Lint).unwrap(),
            "https://heki.koxudaxi.dev/configuration/#rule-selection-toolhekilint"
        );
        let problem = Problem::new("m").at(Path::new("a/b.toml"), 1, 2);
        let json = serde_json::to_value(&problem).unwrap();
        assert_eq!(
            (&json["path"], &json["line"]),
            (&"a/b.toml".into(), &1.into())
        );
        let file = serde_json::to_value(Problem::new("m").at_file(Path::new("b"))).unwrap();
        assert_eq!((&file["path"], file.get("line")), (&"b".into(), None));
    }
}
