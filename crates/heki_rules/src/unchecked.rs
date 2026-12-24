//! What a run does not check of the contracts the configuration declares, and which of their
//! entries it judges.

use crate::allowance_uses::Unchecked;
use crate::contracts::contract_table_of_rule;
use crate::gates::name_of;
use crate::{CORE_RULES, RuleSelection};
use heki_env::{
    ConfigSources, DefinedAt, HekiConfig, Severity, UnmatchedEntries, contract_label, modes,
};

/// The contract tables with an `unresolved` key whose strict mode adds reports of a rule of its
/// own, and that rule: while it is ignored the key changes nothing. With the modes, the default
/// first.
const UNRESOLVED_RULES: [(&str, &str, &[&str], UnresolvedKey); 4] = [
    (
        "write-owners",
        "MUT205",
        modes::UNRESOLVED_OWNERS,
        |config, i| config.write_owners.get(i)?.unresolved.as_deref(),
    ),
    (
        "read-owners",
        "MUT206",
        modes::UNRESOLVED_OWNERS,
        |config, i| config.read_owners.get(i)?.unresolved.as_deref(),
    ),
    (
        "call-owners",
        "MUT207",
        modes::UNRESOLVED_OWNERS,
        |config, i| config.call_owners.get(i)?.unresolved.as_deref(),
    ),
    (
        "import-boundaries",
        "IMP202",
        modes::UNRESOLVED,
        |config, i| config.import_boundaries.get(i)?.unresolved.as_deref(),
    ),
];

/// The value of the `unresolved` key of the contract at an index of one kind.
type UnresolvedKey = fn(&HekiConfig, usize) -> Option<&str>;

/// A declared contract the run does not check, or not as strictly as it says, since `ignore`
/// names a rule it reports through.
#[derive(Debug, Clone)]
pub struct ContractOff<'c> {
    /// Where the contract is written.
    pub at: Option<&'c DefinedAt>,
    pub message: String,
}

/// The rule every contract of `kind` reports through, whatever its keys.
fn main_rule(kind: &str) -> Option<&'static str> {
    (CORE_RULES.iter().map(|rule| rule.code)).find(|code| {
        contract_table_of_rule(code) == Some(kind)
            && !UNRESOLVED_RULES
                .iter()
                .any(|(_, strict, ..)| strict == code)
    })
}

/// The kinds of contract with the names of the contracts `config` declares of each, both in
/// configuration order.
fn declared(config: &HekiConfig) -> impl Iterator<Item = (&'static str, Vec<&str>)> {
    (HekiConfig::CONTRACT_KEYS.iter()).map(|kind| {
        (
            *kind,
            (0..).map_while(|i| name_of(config, kind, i)).collect(),
        )
    })
}

/// The rule of the reports that the `unresolved` mode of the contract `i` of `kind` adds, with the
/// mode when the contract sets it: none for a mode that adds no report.
fn strict_rule<'c>(
    config: &'c HekiConfig,
    kind: &str,
    i: usize,
) -> Option<(&'static str, Option<&'c str>)> {
    let (_, code, modes, key) = UNRESOLVED_RULES.iter().find(|(of, ..)| *of == kind)?;
    let set = key(config, i);
    (modes::value(set, modes) != "ignore").then_some((code, set))
}

/// The rules that the contract `i` of `kind` reports through, the second the same without a strict
/// mode ([`strict_rule`]).
fn rules_of(config: &HekiConfig, kind: &str, i: usize) -> [&'static str; 2] {
    let main = main_rule(kind).unwrap_or_default();
    let strict = strict_rule(config, kind, i).map_or(main, |(code, _)| code);
    [main, strict]
}

/// Whether `selection` runs a rule that the contract `i` of `kind` reports through: a contract
/// without one guards nothing, and its entries are not judged.
pub(crate) fn runs(config: &HekiConfig, kind: &str, i: usize, selection: &RuleSelection) -> bool {
    (rules_of(config, kind, i).iter()).any(|rule| selection.is_enabled(rule))
}

/// The contracts of `config`, as it is written, that `selection` does not check, or not in full:
/// `ignore` names each rule they report through, or one of the two that a contract with a strict
/// `unresolved` mode has.
pub fn contracts_off<'c>(
    config: &'c HekiConfig,
    selection: &RuleSelection,
) -> Vec<ContractOff<'c>> {
    let (config, mut off) = (config.as_written(), Vec::new());
    for (kind, names) in declared(config) {
        let main = main_rule(kind).unwrap_or_default();
        for (i, name) in names.into_iter().enumerate() {
            let contract = format!("the {kind} contract {}", contract_label(name));
            let strict = strict_rule(config, kind, i);
            let strict_by = strict.and_then(|(code, _)| selection.ignored_by(code));
            let (code, by, lost, instead) = match (selection.ignored_by(main), strict, strict_by) {
                (Some(by), Some((strict, _)), None) => {
                    let lost =
                        format!("{contract} reports only what heki cannot resolve (`{strict}`)");
                    (main, by, lost, "remove the contract")
                }
                (Some(by), ..) => {
                    let lost = format!("{contract} is not checked");
                    (main, by, lost, "remove the contract")
                }
                (None, Some((code, Some(mode))), Some(by)) => {
                    let lost = format!("`unresolved = \"{mode}\"` of {contract} reports nothing");
                    (code, by, lost, "set `unresolved = \"ignore\"`")
                }
                (None, ..) => continue,
            };
            let (selector, origin) = (&by.selector, by.origin);
            off.push(ContractOff {
                at: config.sources.contract(kind, i),
                message: format!(
                    "`{origin}` turns off `{code}`, so {lost}: take `{selector}` out of \
                     `{origin}`, or {instead}"
                ),
            });
        }
    }
    off
}

/// Whether the contract `i` of `kind` passes accesses over that heki cannot tie to it and may be of
/// others (`unresolved = "unique"`), without a report of them.
pub(crate) fn passes_over(config: &HekiConfig, kind: &str, i: usize) -> bool {
    let of_kind = UNRESOLVED_RULES.iter().find(|(of, ..)| *of == kind);
    of_kind.is_some_and(|(_, _, modes, key)| modes::value(key(config, i), modes) == "unique")
}

/// The owner contract `i` of `kind`, which passed accesses over and judged none.
pub(crate) fn checks_nothing(config: &HekiConfig, kind: &str, i: usize) -> Unchecked {
    let name = name_of(config.as_written(), kind, config.sources.written(kind, i));
    let contract = contract_label(name.unwrap_or_default());
    let at = config.sources.contract(kind, i).map(|at| at.place.clone());
    let place = at.as_ref().map(|at| format!(" ({}:{})", at.file, at.line));
    let (place, access) = (place.unwrap_or_default(), kind.trim_end_matches("-owners"));
    let message = format!(
        "{kind} {contract}{place} checked no {access}: heki ties none to its `targets`, and passes \
         over {access}s of the same names on objects of unknown type; `heki inspect --contracts` \
         counts them, `unresolved = \"report\"` reports each"
    );
    (at, message)
}

/// How many of the declared contracts a run checks.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ContractsRun {
    pub(crate) declared: usize,
    /// Those for which `ignore` names every rule they report through.
    pub(crate) off: usize,
    /// Those for which it names one of two.
    pub(crate) in_part: usize,
    /// Whether `per-file-ignores` turns a rule of one of the others off in some files.
    pub(crate) except_files: bool,
}

impl ContractsRun {
    /// The contracts of `config`, as it is written, a run of the rules `selection` checks.
    pub fn of(config: &HekiConfig, selection: &RuleSelection) -> Self {
        let (config, mut run) = (config.as_written(), Self::default());
        for (kind, names) in declared(config) {
            run.declared += names.len();
            for i in 0..names.len() {
                let rules = rules_of(config, kind, i);
                match rules.map(|rule| selection.is_enabled(rule)) {
                    [true, true] => {}
                    [false, false] => run.off += 1,
                    _ => run.in_part += 1,
                }
                run.except_files |= (rules.iter()).any(|rule| selection.is_ignored_in_files(rule));
            }
        }
        run
    }

    /// The contracts in the line that says what a run checked: nothing when it checked none.
    pub(crate) fn words(&self) -> String {
        let Self { declared, off, .. } = *self;
        let checked = declared - off;
        let which = match (checked, off) {
            (0, _) => return String::new(),
            (_, 0) => "the declared contracts".to_owned(),
            _ => format!("{checked} of the {declared} declared contracts"),
        };
        let in_part = (self.in_part > 0).then(|| format!("{} in part", self.in_part));
        let except =
            (self.except_files).then(|| "except where `lint.per-file-ignores` says".to_owned());
        let limits: Vec<String> = in_part.into_iter().chain(except).collect();
        if limits.is_empty() {
            return format!(" and {which}");
        }
        format!(" and {which} ({})", limits.join(", "))
    }
}

/// Whether a run reports the contract entries that match nothing
/// (`lint.unmatched-contract-entries`): always when the key is set, and by default in a run over
/// the whole project only (`whole_project`), since an entry naming code in a file the paths leave
/// out would look unmatched. `heki check` and the language server decide with this.
pub fn judges_unmatched(cfg: &HekiConfig, whole_project: bool) -> bool {
    let configured = cfg.lint.unmatched_contract_entries;
    let reported = configured.unwrap_or_default() != UnmatchedEntries::Ignore;
    reported && (configured.is_some() || whole_project)
}

/// How a run reports a contract entry that matches nothing: as `lint.unmatched-contract-entries`
/// says, and without it as an error where `fails_by_default` says so
/// ([`crate::unmatched::UnmatchedEntry::fails_by_default`]).
pub fn unmatched_severity(cfg: &HekiConfig, fails_by_default: bool) -> Severity {
    match cfg.lint.unmatched_contract_entries {
        Some(UnmatchedEntries::Error) => Severity::Error,
        None if fails_by_default => Severity::Error,
        _ => Severity::Warning,
    }
}

/// The groups and the defaults tables of the configuration no contract uses: the file and line of
/// each, and the message `heki check` and the language server give for it.
pub fn unused_tables(sources: &ConfigSources) -> Vec<(&str, u32, String)> {
    let groups = sources.unused_groups.iter().map(|group| {
        let (name, file, line) = (&group.name, group.file.as_str(), group.line);
        let message = format!("the group `{name}` ({file}:{line}) is used by no contract");
        (file, line, message)
    });
    let defaults = sources.unused_defaults.iter().map(|defaults| {
        let (kind, file, line) = (defaults.kind, defaults.file.as_str(), defaults.line);
        let why = if defaults.included {
            "the defaults of an included file apply to the tables of that file".to_owned()
        } else {
            format!("no `{kind}` table leaves a key of it out")
        };
        let message = format!("`{kind}-defaults` ({file}:{line}) is taken by no table: {why}");
        (file, line, message)
    });
    groups.chain(defaults).collect()
}
