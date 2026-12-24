//! `--deny-wall-changes`: what a change does to the settings that check it, as notices that fail
//! the run. It names each edit and leaves to a person whether it loosens a wall: `exclude`, the
//! allowing keys and the reach of a contract act on each other, and an edit taken for a harmless
//! one by mistake would pass in silence.

use super::contracts::{added, by_contract, each, listed, named, paired};
use super::{ResolvedSince, SinceDiff, SinceRun};
use crate::check::{
    Analyzed, Notices, RunBaseline, log_line, output_base, shown_path_from, shown_text, tallies,
};
use crate::{CheckArgs, OutputFormat};
use anyhow::{Error, Result};
use heki_diagnostics::{
    BaselineKey, BaselineVersion, Diagnostic, KeyCounts, NoticeKind, RatchetBaseline,
    ReportContract, RunNotice, Tally,
};
use heki_effect::ProjectTree;
use heki_env::{DefinedAt, HekiConfig, Severity};
use heki_rules::SNAPSHOT_FILE;
use heki_rules::contract_view::allowing_nobody;
use heki_rules::project::{Facts, Indexed, ProjectSources};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

/// The name of the option as its notices carry it.
const OPTION: &str = "deny-wall-changes";

/// The keys that write contracts: what they say is compared as the contracts they make.
const FOLDED_KEYS: [&str; 2] = ["include", "groups"];

/// The keys whose lists mean the same in any order: what they name is taken together. The order of
/// any other list counts as part of what it says.
const UNORDERED_KEYS: &str = "allow-calls allow-imports allow-reads allow-writes allowed-callers \
    allowed-protocols allowed-readers allowed-writers attributes decorated-with ends-at \
    entry-packages exclude extend-exclude extend-select fail forbid forbid-calls forbid-imports \
    forbid-reads forbid-writes forbidden-callers forbidden-readers forbidden-writers ignore \
    importers independent invalidators mirrors module-distributions modules names per-file-ignores producers \
    relative-imports scopes select subclasses-of targets unfixable";

/// What a change does to the walls of the ref.
#[derive(Debug)]
pub(super) struct WallChanges {
    notices: Vec<RunNotice>,
    baseline: Option<BaselineEdit>,
}

impl WallChanges {
    pub(super) fn any(&self) -> bool {
        self.baseline.is_some() || !self.notices.is_empty()
    }
}

/// A baseline with entries that the one of the ref does not have or that hold more.
#[derive(Debug)]
struct BaselineEdit {
    path: PathBuf,
    new: RatchetBaseline,
    /// Those entries, each with what the ref allows under its key.
    grown: BTreeMap<BaselineKey, Tally>,
}

/// The edits of walls as notices, with the paths relative to `base`.
struct Edits {
    base: PathBuf,
    notices: Vec<RunNotice>,
}

impl Edits {
    fn of(format: OutputFormat) -> Self {
        let (base, notices) = (output_base(format), Vec::new());
        Self { base, notices }
    }

    /// Add one with the file and the line that have the edit, where there are any.
    fn add(&mut self, path: Option<&Path>, line: Option<u32>, message: String) {
        self.notices.push(RunNotice {
            kind: NoticeKind::Configuration(OPTION),
            level: Severity::Error,
            path: path.map(|path| shown_path_from(path, &self.base)),
            position: line.map(|line| (line, 1)),
            message,
        });
    }
}

/// A contract, the keys and values it has once its defaults and groups are folded in, and where
/// it is defined.
type Table<'c> = (ReportContract, Map<String, Value>, Option<&'c DefinedAt>);

/// The settings of `cfg` by key.
fn settings(cfg: &HekiConfig) -> Map<String, Value> {
    let settings = serde_json::to_value(cfg).expect("a configuration serializes");
    settings.as_object().expect("a table").clone()
}

/// `value` of the key `key` with its lists in one order, where theirs says nothing.
fn unordered(key: &str, value: &Value) -> Value {
    let is_unordered = UNORDERED_KEYS.split(' ').any(|unordered| unordered == key);
    match value {
        Value::Object(keys) => {
            // The names in such a table are the project's: its key says what their lists mean.
            let of = |(name, value): (&String, &Value)| {
                let key = if is_unordered { key } else { name };
                (name.clone(), unordered(key, value))
            };
            Value::Object(keys.iter().map(of).collect())
        }
        Value::Array(entries) => {
            let mut entries: Vec<Value> = entries.iter().map(|of| unordered("", of)).collect();
            if is_unordered {
                entries.sort_by_cached_key(Value::to_string);
                entries.dedup();
            }
            Value::Array(entries)
        }
        _ => value.clone(),
    }
}

/// The keys whose values differ between `old` and `new`.
fn edited_keys(old: &Map<String, Value>, new: &Map<String, Value>) -> Vec<String> {
    let differs = |key: &&String| {
        let [old, new] = [old, new].map(|table| table.get(*key).map(|v| unordered(key, v)));
        old != new
    };
    let keys: BTreeSet<&String> = old.keys().chain(new.keys()).collect();
    keys.into_iter().filter(differs).cloned().collect()
}

/// The contracts of `cfg` as tables.
fn tables(cfg: &HekiConfig) -> Vec<Table<'_>> {
    let settings = settings(cfg);
    let contracts = heki_rules::contract_names(cfg).map(|(kind, index, name)| {
        let keys = settings[kind][index].as_object();
        let mut keys = keys.cloned().unwrap_or_default();
        keys.remove("name");
        let name = name.to_owned();
        let contract = ReportContract { kind, name };
        (contract, keys, cfg.sources.contract(kind, index))
    });
    contracts.collect()
}

/// Add to `edits` the contracts of `old`, the configuration of `git_ref`, that `new` lacks or has
/// otherwise.
fn add_contract_edits(edits: &mut Edits, old: &HekiConfig, new: &HekiConfig, git_ref: &str) {
    let pairs = paired(&named(old), &named(new), &str::to_owned);
    let mut left: BTreeMap<_, Vec<_>> = BTreeMap::new();
    for (contract, keys, place) in tables(new) {
        left.entry(contract).or_default().push((keys, place));
    }
    for (contract, keys, _) in tables(old) {
        let ReportContract { kind, name } = &contract;
        // Two contracts of a kind may have one name: the nearest one is the edited one.
        let same = pairs.get(&contract).and_then(|now| {
            let left = left.get_mut(now)?;
            let edited = left.iter().map(|(now, _)| edited_keys(&keys, now));
            let (at, edited) = (edited.enumerate()).min_by_key(|(_, edited)| edited.len())?;
            Some((edited, left.swap_remove(at).1))
        });
        let Some((edited, place)) = same else {
            let message = format!(
                "this change removes the {kind} contract `{name}`, which `{git_ref}` checks"
            );
            edits.add(None, None, message);
            continue;
        };
        if !edited.is_empty() {
            let (path, line) = place.map(|at| (&*at.path, at.place.line)).unzip();
            let keys = listed(&edited);
            let message = format!(
                "this change edits the {kind} contract `{name}` ({keys}), which `{git_ref}` checks"
            );
            edits.add(path, line, message);
        }
    }
}

/// The places each contract of `sources` checks and those heki cannot tie to it, of a kind that has
/// both. Nobody is allowed one: a place in allowed code counts in the second number too.
fn places(
    sources: ProjectSources,
    (_, selection, snapshot): SinceRun<'_>,
) -> Result<BTreeMap<ReportContract, [u64; 2]>> {
    let (selection, snapshot) = (selection.clone(), snapshot.cloned());
    let mut indexed = Indexed::build(sources.parse()?, selection, snapshot, Facts::Contracts)?;
    indexed.project.env.cfg = allowing_nobody(&indexed.project.env.cfg);
    let sites = indexed.contract_sites()?;
    // Two contracts of a kind may have one name.
    let mut counts: BTreeMap<_, [u64; 2]> = BTreeMap::new();
    for (kind, table, name) in heki_rules::contract_names(&indexed.project.env.cfg) {
        let (places, name) = (sites.of((kind, table)), name.to_owned());
        if let (Some(checked), Some(open)) = (places.checked, places.unresolved) {
            let counted = counts.entry(ReportContract { kind, name }).or_default();
            *counted = [counted[0] + checked, counted[1] + open];
        }
    }
    Ok(counts)
}

/// The settings besides contracts that differ between `old` and `new`.
fn edited_settings(old: &HekiConfig, new: &HekiConfig) -> Vec<String> {
    let of = |cfg: &HekiConfig| {
        let mut settings = settings(cfg);
        let of_contracts = |key: &str| {
            let kind = key.strip_suffix("-defaults").unwrap_or(key);
            HekiConfig::CONTRACT_KEYS.contains(&kind) || FOLDED_KEYS.contains(&key)
        };
        settings.retain(|key, _| !of_contracts(key));
        let lint = settings.remove("lint").unwrap_or_default();
        let lint = lint.as_object().into_iter().flatten();
        settings.extend(lint.map(|(key, value)| (format!("lint.{key}"), unordered(key, value))));
        settings
    };
    let mut edited = edited_keys(&of(old), &of(new));
    let python = |cfg: &HekiConfig| cfg.runtime_profile().python_version;
    if old.target_version == new.target_version && python(old) != python(new) {
        edited.push("project.requires-python".to_owned());
    }
    if old.project_name != new.project_name {
        edited.push("project.name".to_owned());
    }
    edited
}

/// What the build settings heki reads for `cfg` say about the files a build ships.
fn shipped(cfg: &HekiConfig) -> impl PartialEq {
    let build = cfg.build.clone().filter(|build| build.declares);
    let of = cfg.declared.clone().unwrap_or_default();
    (build, of.packages, of.packages_find, of.py_modules)
}

/// The pattern by which the ignore file with the text `now` may leave out a file that it does not
/// with `then`: one that is added or comes later, or one that keeps files (`!`) and is gone.
fn edited_pattern<'t>(then: &'t str, now: &'t str) -> Option<&'t str> {
    let patterns = |text: &'t str| {
        let lines = text.lines().map(str::trim_end);
        lines.filter(|line| !line.is_empty() && !line.starts_with('#'))
    };
    let mut left = patterns(then);
    for pattern in patterns(now) {
        let next = left.find(|old| *old == pattern || old.starts_with('!'));
        if next != Some(pattern) {
            let gone = next.filter(|_| patterns(then).any(|old| old == pattern));
            return gone.or(Some(pattern));
        }
    }
    left.find(|old| old.starts_with('!'))
}

impl SinceDiff {
    /// Find what the change does to the walls of the base, for the report of the run
    /// ([`ResolvedSince::add_wall_changes`]). `snapshot` says whether the run compares a summary
    /// snapshot.
    pub(super) fn find_wall_changes<C>(
        &self,
        args: &CheckArgs,
        project: &ProjectSources<C>,
        snapshot: bool,
        baseline: &RunBaseline,
    ) -> Result<()> {
        let (git_ref, root) = (&self.git_ref, &project.env.root);
        let mut edits = Edits::of(args.output_format);
        let mut now = project.env.cfg.as_written().clone();
        now.lint.inline_suppressions = self.inline_suppressions.get().cloned().flatten();
        match self.base.configuration.get() {
            Some(Ok(old)) => {
                add_contract_edits(&mut edits, old, &now, git_ref);
                for key in edited_settings(old, &now) {
                    let message = format!("this change edits the setting `{key}` of `{git_ref}`");
                    edits.add(None, None, message);
                }
                for (differs, what, does) in [
                    (old.test_files != now.test_files, "files the pytest settings", "name as tests"),
                    (old.workspaces != now.workspaces, "directories the workspace", "takes in"),
                    (shipped(old) != shipped(&now), "files a build", "ships"),
                ] {
                    if differs {
                        let message = format!("this change edits which {what} of `{git_ref}` {does}");
                        edits.add(None, None, message);
                    }
                }
            }
            Some(Err(cause)) => edits.add(None, None, format!(
                "heki could not read the configuration of `{git_ref}` ({cause}), so it cannot tell what this change edits; if the change repairs that configuration, check it without `--deny-wall-changes`"
            )),
            None => {}
        }
        let mut of_baseline = None;
        if let (Some(path), Some(new)) = (&baseline.path, &baseline.recorded)
            && let Some(then) = self.text_then(path)
        {
            let text = match then {
                Err(e) if e.kind() == ErrorKind::NotFound => Ok(String::new()),
                then => then.map_err(Error::from),
            };
            match text.and_then(|text| Ok(heki_rules::parse_baseline(&text, path)?)) {
                Ok(old) => {
                    // Without a group, heki writes a version 4 file as version 3.
                    let (now, then) = (new.version, old.version);
                    if now < then && (now, then) != (BaselineVersion::V3, BaselineVersion::V4) {
                        edits.add(Some(path), None, format!(
                            "this change takes the baseline back from version {} to version {}, whose entries may allow more",
                            then.number(), now.number()
                        ));
                    }
                    of_baseline = self.edit_of(path, old, new, root)?;
                }
                Err(cause) => edits.add(Some(path), None, format!(
                    "heki could not read the baseline of `{git_ref}` ({cause}), so it cannot tell what this change adds to it"
                )),
            }
        }
        let path = (args.analysis.snapshot.clone()).unwrap_or_else(|| root.join(SNAPSHOT_FILE));
        if snapshot && self.edits(&path) && self.text_then(&path).is_some_and(|then| then.is_ok()) {
            let shown = shown_text(&path);
            let message = format!(
                "this change edits the summary snapshot `{shown}`, which `{git_ref}` compares with"
            );
            edits.add(Some(&path), None, message);
        }
        for path in self.edited_ignore_files()? {
            let then = self.text_then(&path).and_then(Result::ok);
            let now = std::fs::read(&path).unwrap_or_default();
            let now = String::from_utf8_lossy(&now);
            if let Some(pattern) = edited_pattern(&then.unwrap_or_default(), &now) {
                let shown = shown_text(&path);
                let message = format!(
                    "this change edits what the ignore file `{shown}` leaves out (`{pattern}`)"
                );
                edits.add(Some(&path), None, message);
            }
        }
        let (notices, baseline) = (edits.notices, of_baseline);
        _ = self.wall_changes.set(WallChanges { notices, baseline });
        Ok(())
    }

    /// The entries of `new`, the baseline at `path`, that `old`, the one of the base, does not
    /// hold. Where files are renamed, the entries only `old` has may be some of them, which the
    /// analysis of the base tells ([`super::base::BaseReports::recorded`]).
    fn edit_of(
        &self,
        path: &Path,
        mut old: RatchetBaseline,
        new: &RatchetBaseline,
        root: &Path,
    ) -> Result<Option<BaselineEdit>> {
        let entries = KeyCounts::of(&old.counts);
        let grown: BTreeMap<BaselineKey, Tally> = (new.counts.iter())
            .map(|(key, sites)| (key, *sites, entries.allowed(key)))
            .filter(|(_, sites, allowed)| allowed.exceeded_by(*sites))
            .map(|(key, _, allowed)| (key.clone(), allowed))
            .collect();
        if grown.is_empty() {
            return Ok(None);
        }
        if !self.base.renamed_files(root)?.is_empty() {
            old.counts.retain(|key, _| !new.counts.contains_key(key));
            _ = self.base.recorded.set(old.counts);
        }
        let (path, new) = (path.to_path_buf(), new.clone());
        Ok(Some(BaselineEdit { path, new, grown }))
    }
}

impl ResolvedSince {
    /// Add what the change does to the walls to the notices of the run, when it is asked for.
    /// `reports` are those of the run, with the ones it withholds.
    pub(crate) fn add_wall_changes(
        &self,
        notices: &mut Notices,
        reports: [&[Diagnostic]; 2],
        analyzed: &Analyzed,
        args: &CheckArgs,
    ) {
        let (format, walls, run) = (args.output_format, self.wall_changes.get(), analyzed.run());
        let mut edits = Edits::of(format);
        let (whole, cfg) = (analyzed.whole_project, &run.0.env.cfg);
        let counts = args.deny_wall_changes && whole && cfg.declares_contracts();
        if counts && let Err(cause) = self.add_code_out_of_walls(run, &mut edits) {
            let message = format!(
                "heki could not count what the contracts of `{}` check ({cause:#}), so it cannot tell what code this change takes out of them",
                self.git_ref
            );
            edits.add(None, None, message);
        }
        if let Some(edit) = walls.and_then(|walls| walls.baseline.as_ref()) {
            self.add_baseline_edits(edit, reports, run, &mut edits);
        }
        let found = walls.map_or(&[][..], |walls| &walls.notices);
        for notice in found.iter().cloned().chain(edits.notices) {
            log_line(format, &notice.line());
            notices.found.push(notice);
        }
    }

    /// Add to `edits` the contracts that check fewer places than at the ref while more cannot be
    /// tied to them: where a type is gone, code leaves a wall without an edit of a setting.
    fn add_code_out_of_walls(&self, run: SinceRun<'_>, edits: &mut Edits) -> Result<()> {
        let (cfg, git_ref) = (run.0.env.cfg.as_written(), &self.git_ref);
        let then = self.base.sources(run)?;
        let now = ProjectSources::read_in(ProjectTree::disk(), run.0, cfg.clone())?;
        let [old, new] = [&then, &now].map(|of| of.files.iter().map(|f| (&f.rel, &f.source)));
        if old.eq(new) {
            return Ok(());
        }
        let pairs = paired(&named(&then.env.cfg), &named(cfg), &str::to_owned);
        let [then, now] = [places(then, run)?, places(now, run)?];
        for (old, contract) in &pairs {
            if let (Some([had, left]), Some([has, leaves])) = (then.get(old), now.get(contract))
                && has < had
                && leaves > left
            {
                let ReportContract { kind, name } = contract;
                let imports = *kind == "import-boundaries";
                let fix = if imports {
                    "name the modules"
                } else {
                    "annotate the objects"
                };
                let message = format!(
                    "this change takes code out of the {kind} contract `{name}`: it checked {had} place(s) at `{git_ref}` and checks {has} now, and heki cannot tie {leaves} to it, {left} at `{git_ref}`; {fix}, or merge without `--deny-wall-changes` after a look"
                );
                edits.add(None, None, message);
            }
        }
        Ok(())
    }

    /// Add the entries of `edit` to `edits`, but for the sites of `reports` that contracts the
    /// change adds find and no other does. What an entry says its contracts are is the word of the
    /// change.
    fn add_baseline_edits(
        &self,
        edit: &BaselineEdit,
        reports: [&[Diagnostic]; 2],
        run: SinceRun<'_>,
        edits: &mut Edits,
    ) {
        let (cfg, key_path) = (&run.0.env.cfg, run.0.baseline_key());
        let then = (self.base.configuration.get()).and_then(|then| then.as_ref().ok());
        let new = then.map(|then| added(then, cfg)).unwrap_or_default();
        let same_place =
            |a: &Diagnostic, b: &Diagnostic| a.path == b.path && a.span.start == b.span.start;
        let contracts = each(cfg);
        let mut of_added: BTreeMap<BaselineKey, Tally> = BTreeMap::new();
        for place in (reports.into_iter()).flat_map(|reports| reports.chunk_by(same_place)) {
            // The sites the contracts of the ref find under each key, and those of added ones. Two
            // may find different sites, so theirs are added up. One that both find counts twice:
            // that may refuse an entry, and lets none of theirs pass.
            let mut sum: BTreeMap<BaselineKey, [Tally; 2]> = BTreeMap::new();
            let diags = place.iter().enumerate();
            for (of, (counts, _)) in by_contract(&contracts, diags, |_| &edit.new, &key_path) {
                let is_added = of.is_some_and(|of| new.contains(&of.table));
                for (key, found) in counts {
                    let sum = &mut sum.entry(key).or_default()[usize::from(is_added)];
                    *sum = *sum + found;
                }
            }
            for (key, sites) in edit.new.counts_of(place, &key_path) {
                let [others, added] = sum.get(&key).copied().unwrap_or_default();
                if added.count > 0 {
                    let own = of_added.entry(key).or_default();
                    *own = *own + sites.beyond(others);
                }
            }
        }
        let base = (self.base.recorded.get()).and_then(|_| self.base.reports(run));
        let base = base.map(|base| KeyCounts::of(&base.recorded));
        for (key, there) in &edit.grown {
            let found = edit.new.counts[key];
            let moved = (base.as_ref()).map_or_else(Tally::default, |base| base.allowed(key));
            let allowed = *there + moved;
            if !(allowed + of_added.get(key).copied().unwrap_or_default()).exceeded_by(found) {
                continue;
            }
            let message = if allowed.count == 0 {
                format!("this change adds the baseline entry {key}")
            } else {
                let (found, allowed) = tallies(found, allowed, edit.new.version.unit().noun());
                format!(
                    "this change lets the baseline entry {key} allow {found}, where `{}` allows {allowed}",
                    self.git_ref
                )
            };
            edits.add(Some(&edit.path), None, message);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The keys whose lists count in their order. Contracts are compared one by one.
    const ORDERED_KEYS: &str = "allow at call-owners classes codes cycle-edges deny ecosystem \
        effect-boundaries effects entries import-boundaries include invalidation \
        lambda-parameters layers read-owners readonly-returns src tools walk-mirrors write-owners";

    /// Add the keys below `schema` that take a list to `keys`.
    fn add_list_keys(schema: &Value, keys: &mut BTreeSet<String>) {
        let takes_list = |of: &Value| {
            let forms = [&of["anyOf"], &of["oneOf"]].into_iter();
            let forms = forms.filter_map(Value::as_array).flatten();
            let forms = forms.chain([of, &of["additionalProperties"]]);
            forms.into_iter().any(|form| form["type"] == "array")
        };
        for (key, of) in schema["properties"].as_object().into_iter().flatten() {
            if takes_list(of) {
                keys.insert(key.clone());
            }
        }
        match schema {
            Value::Object(parts) => parts.values().for_each(|part| add_list_keys(part, keys)),
            Value::Array(parts) => parts.iter().for_each(|part| add_list_keys(part, keys)),
            _ => {}
        }
    }

    /// Whoever adds a key that takes a list says here or in [`UNORDERED_KEYS`] what its order is.
    #[test]
    fn the_order_of_every_list_is_decided() {
        let mut keys = BTreeSet::new();
        add_list_keys(&heki_env::config_schema("config", "config"), &mut keys);
        let mut decided: Vec<&str> = [ORDERED_KEYS, UNORDERED_KEYS]
            .into_iter()
            .flat_map(|keys| keys.split(' '))
            .collect();
        decided.sort_unstable();
        assert_eq!(decided, keys.iter().map(String::as_str).collect::<Vec<_>>());
    }
}
