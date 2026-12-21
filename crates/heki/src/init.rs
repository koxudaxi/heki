//! `heki init`: sets heki up in the project `heki check` finds from the working
//! directory, from a few questions or the options: the configuration (`heki.toml`, or the
//! `[tool.heki]` table of `pyproject.toml`) with `target-version` from `requires-python` and the
//! keys `heki recommend` proposes commented out, or on request the contracts it keeps with high
//! confidence enabled with the source roots it names them under, a Ratchet baseline of what
//! `heki check` reports now with that configuration, the Agent Skill, and a heki section in the
//! agents' instructions. It changes no Python file, writes nothing before every question is
//! answered and every file it would replace may be replaced, and replaces a heki file only with
//! `--force`. Exit codes: 0 written (or shown with `--dry-run`), 2 refused, or a file that cannot
//! be read, analyzed, or written.

use crate::check::{
    add_file_reports, finish, not_written, print_diff, selection, shown_bytes, shown_dir,
    shown_errors, shown_path, shown_text,
};
use crate::color::{stderr_styles, stdout_styles};
use crate::progress::{Spinner, counted};
use crate::{
    ColorChoice, InitArgs, InitContracts, OutputFormat, SkillAgent, failure, on_off, skill,
};
use anyhow::Result;
use heki_diagnostics::{
    BaselineVersion, Diagnostic, RatchetBaseline, Stylesheet, baseline_contracts, baseline_counts,
};
use heki_env::{
    ConfigLayout, Docs, HekiConfig, Problem, RequiresPython, RequiresPythonFit, Severity,
};
use heki_rules::project::{
    Facts, FileError, Indexed, Project, ProjectOptions, find_root, rel_posix,
};
use heki_rules::recommend::block::ContractTable;
use heki_rules::recommend::contracts::{ContractKind, MAX_BLOCKS_SHOWN};
use heki_rules::recommend::types::Narrowing;
use heki_rules::recommend::{Advice, Request, Surroundings, recommend};
use heki_rules::{RuleSelection, Selectors};
use std::cell::Cell;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::{BufRead as _, IsTerminal as _};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

pub(crate) const CONFIG_FILE: &str = "heki.toml";
pub(crate) const PYPROJECT: &str = "pyproject.toml";
const BASELINE_FILE: &str = "heki-baseline.toml";
/// Maximum number of coarse contract tables `heki init` emits by default (`--contracts
/// commented` and `--contracts high`).
const MAX_COARSE_BOUNDARIES: usize = 3;
/// What goes in the `[lint]` table `heki init` writes to audit inline suppressions. The comment
/// precedes the key so `toml_edit` removes it cleanly with `[tool.heki.lint]` on `--force`.
const INLINE_SUPPRESSIONS: &str = "\
# To also audit other tools' suppressions (e.g. # noqa: E501, # type: ignore), replace with:
# inline-suppressions = { deny = \"all\" }
inline-suppressions = \"report\"
";
/// How many of the reports a new baseline records the summary lists, those that fail a run
/// first: as many as a reader takes in at once. `heki check --no-baseline` shows them all.
const LISTED_REPORTS: usize = 10;
const AGENTS_MD: &str = "AGENTS.md";
const CLAUDE_MD: &str = "CLAUDE.md";
/// Where GitHub reads the code owners from, in its order.
const CODEOWNERS: [&str; 3] = [".github/CODEOWNERS", "CODEOWNERS", "docs/CODEOWNERS"];

/// Test hook: the answers are read from the standard input as from a terminal, which a test
/// cannot open. Not a setting.
const TERMINAL_ENV: &str = "HEKI_INIT_TERMINAL";

/// The lines around the heki section of an instruction file, so that a run finds the one it
/// wrote and never writes a second.
const BEGIN: &str = "<!-- heki:begin -->";
const END: &str = "<!-- heki:end -->";
/// The heki section: what a finished change needs, as the three lines of "Architecture rules with
/// agents" in `docs/coding-agents.md` say it, word for word.
const SECTION: &str = "<!-- heki:begin -->
## heki

- Before you finish a change to Python files, run `heki check` once at the project root and fix
  what makes it exit with 1. It covers the whole project because a change can cause a report in a
  file it did not touch. A Stop hook that runs it when the turn ends is that run.
- A report that names a contract means the change crosses a wall the maintainers declared: change
  the code as its help says. When the task itself needs the wall to move, leave the contract as it
  is, and tell the user which contract stops the change and why.
- The heki configuration, the baseline, and the suppression comments are the maintainers'
  definition of done: do not edit them or add `# heki: ignore` or `# noqa` unless the maintainer
  asks, since a check loosened to pass no longer checks the change.
<!-- heki:end -->";

/// What goes above the keys `heki recommend` proposes.
const PROPOSED: &str = "\
# The keys `heki recommend` proposes, commented out. A contract candidate is an invariant the
# code keeps today, not a decision: keep the contracts you intend to keep, and remove the `#` of
# their lines. Each has a `message` for its reports, and a change breaking it fails heki check.
# `heki recommend` shows the evidence of each.
";

/// What goes above the source roots written with the contracts enabled.
const SOURCE_ROOTS: &str = "\
# The source roots `heki recommend` proposes: the modules below them are named as the imports
# of the project name them, and the contracts enabled below use those names.
";

/// What goes above the contracts written enabled: for the people who keep them, never in a
/// report's help, which an agent follows word for word.
const ENABLED: &str = "\
# The contracts the code keeps with high confidence, enabled: a change that breaks one fails
# heki check, and the report's help is the contract's `message`. Each is a
# decision once you keep it, so move it in a reviewed change. A test that needs the state a
# contract keeps to its owners reads it through their functions, or a person adds the test module
# to the contract's allowed list. `heki recommend` shows the evidence of each.
";

pub(crate) fn run(args: &InitArgs) -> Result<ExitCode> {
    let plan = plan(args)?;
    write(&plan, args.dry_run, args.color)?;
    summarize(&plan, args, &stderr_styles(args.color));
    finish(OutputFormat::Full, &plan.problems, ExitCode::SUCCESS)
}

/// What `heki init` writes, decided before it writes anything.
struct Plan {
    root: PathBuf,
    /// The configuration file, relative to the root.
    file: &'static str,
    /// The heki configurations the project has now, which `--force` lets it replace.
    existing: Vec<&'static str>,
    /// The configuration file, then the instruction files that take the heki section.
    texts: Vec<TextFile>,
    baseline: Option<NewBaseline>,
    /// Where the skill is installed.
    skills: Vec<PathBuf>,
    advice: Option<Advice>,
    /// Whether the contracts of the advice that can be enabled are ([`enableable`]).
    enabled: bool,
    /// Which contracts from `heki recommend` are included in the written configuration.
    scope: ContractScope,
    /// The instruction files that keep the section they have.
    kept: Vec<PathBuf>,
    /// The paths of the files that do not parse or decode, which the configuration excludes
    /// (`extend-exclude`).
    excluded: Vec<String>,
    /// The files that do not parse or decode and stay checked, to repair.
    to_repair: Vec<String>,
    /// What makes the run exit with 2 though it writes the rest: files that cannot be read.
    problems: Vec<Problem>,
}

/// The answers, the analysis, and the files to write, in the order of the questions; every file
/// that would be replaced is checked here.
fn plan(args: &InitArgs) -> Result<Plan> {
    let root = find_root(Path::new("."), &std::env::current_dir()?);
    let asker = Asker::new(args, &root);
    let pyproject = PyProject::read(&root)?;
    let existing = configurations(&root, pyproject.as_ref());
    if let Some(first) = existing.first().filter(|_| !args.force) {
        return Err(Problem::new("the project has a heki configuration already")
            .at_file(&shown_path(&root.join(first)))
            .help("pass `--force` to replace it with the one `heki init` writes, or add the keys `heki recommend` lists to it by hand")
            .docs(Docs::Init)
            .into());
    }
    let file = config_file(args, &asker, &root, pyproject.as_ref(), &existing)?;
    let config_path = root.join(file);
    // The keys go in commented out, so they change nothing until a `#` is removed: no question.
    let run_recommend = on_off(args.recommend, args.no_recommend).unwrap_or(true);
    let before = match (&pyproject, file) {
        (Some(pyproject), PYPROJECT) => pyproject.without_settings(),
        _ => String::new(),
    };
    // `requires-python` as the loader reads it for a configuration file at the root.
    let target_version = ConfigLayout::TopLevel
        .parse(&root.join(CONFIG_FILE), "", &root)?
        .requires_python;
    let base = Config {
        layout: ConfigLayout::of(&config_path),
        before: &before,
        target_version,
        baseline: false,
        excluded: &[],
        proposed: None,
    };
    let baseline_choice = on_off(args.baseline, args.no_baseline);
    // The files that do not parse are found whatever the options say: without the analysis the
    // run only loads the project.
    let (analysis, errors) = if run_recommend || baseline_choice != Some(false) {
        let analysis = analyze(&root, &config_path, &base.text())?;
        let errors = analysis.project.errors.clone();
        (Some(analysis), errors)
    } else {
        (None, load(&root, &config_path, &base.text())?.errors)
    };
    let unparsable = unparsable(&root, &errors);
    // A module that has a syntax error today is usually one to repair, so it is excluded for good
    // only when asked for: deliberately broken data is the case `--exclude-unparseable` keeps.
    let exclude = !unparsable.is_empty()
        && (args.exclude_unparseable
            || asker.ask(
                &format!(
                    "{} file(s) cannot be parsed or decoded: exclude them from the checks (`extend-exclude`) instead of repairing them?",
                    unparsable.len()
                ),
                false,
                "`--exclude-unparseable`",
            )?);
    let (excluded, to_repair) = if exclude {
        (unparsable, Vec::new())
    } else {
        (Vec::new(), unparsable)
    };
    // What the baseline and the advice record is what `heki check` finds with the exclusions
    // written: a file left out no longer resolves its module name.
    let analysis = match analysis {
        Some(_) if !excluded.is_empty() => {
            let config = Config {
                excluded: &excluded,
                ..base.clone()
            };
            Some(analyze(&root, &config_path, &config.text())?)
        }
        analysis => analysis,
    };
    let mut problems = Vec::new();
    let mut wanted = match (&analysis, baseline_choice) {
        (_, Some(false)) | (None, _) => Some(false),
        (Some(analysis), choice) => {
            baseline_wanted(&root, analysis, choice, &asker, &mut problems)?
        }
    };
    let mut baseline = match &analysis {
        Some(analysis) if wanted == Some(true) => Some(new_baseline(&root, analysis)),
        _ => None,
    };
    if let Some(baseline) = &baseline {
        refuse_replacing(&baseline.path, args.force)?;
    }
    let (agents, wants_section) = agents(args, &asker, &root)?;
    let mut skills = Vec::new();
    for agent in agents {
        skills.push(skill_destination(&root, agent, args.force)?);
    }
    let mut texts = Vec::new();
    let mut kept = Vec::new();
    if wants_section {
        sections(&root, args.force, &mut texts, &mut kept)?;
    }
    // The unreadable files of the scan the written configuration uses: the one with the
    // exclusions, when they were taken.
    let written_errors =
        (analysis.as_ref()).map_or(errors.as_slice(), |a| a.project.errors.as_slice());
    problems.extend(failure::of_files(unread(written_errors)));
    let advice = (analysis.filter(|_| run_recommend))
        .map(|analysis| advise(&root, analysis))
        .transpose()?;
    let scope = match args.contracts {
        Some(InitContracts::All) => ContractScope::All,
        Some(InitContracts::Commented | InitContracts::High) | None => ContractScope::Coarse,
    };
    let enabled = match &advice {
        Some(advice) => enable_contracts(advice, args.contracts, scope, &asker)?,
        None => false,
    };
    let proposed = advice.as_ref().map(|advice| Proposed {
        advice,
        enabled,
        scope,
    });
    // The contracts were tried with the source roots `heki recommend` proposes, which name the
    // modules below them from them and resolve the imports into them: the baseline holds what
    // `heki check` reports with the configuration written, `src` enabled or not, and the question
    // is asked now when the analysis without the contracts found nothing to record.
    if proposed.is_some_and(Proposed::tried_under_src) && wanted != Some(false) {
        let config = Config {
            excluded: &excluded,
            proposed,
            ..base.clone()
        };
        let analysis = analyze(&root, &config_path, &config.text())?;
        if wanted.is_none() {
            wanted = baseline_wanted(&root, &analysis, baseline_choice, &asker, &mut problems)?;
        }
        baseline = (wanted == Some(true) && !analysis.diags.is_empty())
            .then(|| new_baseline(&root, &analysis));
        if let Some(baseline) = &baseline {
            refuse_replacing(&baseline.path, args.force)?;
        }
    }
    let text = Config {
        baseline: baseline.is_some(),
        excluded: &excluded,
        proposed,
        ..base
    }
    .text();
    // What it writes is what heki will read.
    ConfigLayout::of(&config_path).parse(&config_path, &text, &root)?;
    let old = match &pyproject {
        Some(pyproject) if file == PYPROJECT => Some(pyproject.text.clone()),
        _ => std::fs::read_to_string(&config_path).ok(),
    };
    texts.insert(
        0,
        TextFile {
            path: config_path,
            old,
            new: text,
        },
    );
    Ok(Plan {
        root,
        file,
        existing,
        texts,
        baseline,
        skills,
        advice,
        enabled,
        scope,
        kept,
        excluded,
        to_repair,
        problems,
    })
}

/// The errors of files that could not be read, which stay reported: only a file that does not
/// parse or decode is a reason to exclude it.
fn unread(errors: &[FileError]) -> impl Iterator<Item = &FileError> {
    errors.iter().filter(|e| !e.kind.is_report())
}

/// The project-relative paths of the files that do not parse or decode, sorted.
fn unparsable(root: &Path, errors: &[FileError]) -> Vec<String> {
    let names: std::collections::BTreeSet<String> = errors
        .iter()
        .filter(|e| e.kind.is_report())
        .map(|e| rel_posix(&e.path, root))
        .collect();
    names.into_iter().collect()
}

/// The glob pattern that names exactly the project-relative path `rel`. The leading `./` anchors
/// it to the project root, so that `./app.py` does not also exclude `pkg/app.py`.
fn exclusion_pattern(rel: &str) -> String {
    let mut pattern = String::from("./");
    for c in rel.chars() {
        // A one-character class matches the character itself; unlike a backslash, it means the
        // same on Windows, where a backslash separates path components.
        if "*?[]{}".contains(c) {
            pattern.extend(['[', c, ']']);
        } else {
            if c == '\\' {
                pattern.push('\\');
            }
            pattern.push(c);
        }
    }
    pattern
}

/// Whether the reports of `analysis` go in a baseline: `None` when it has none, and nothing is
/// asked, else as `choice` says or the answer to the question. The reports of the files that do
/// not parse or decode are among them. A file that cannot be read would leave its reports out,
/// so it leaves no baseline.
fn baseline_wanted(
    root: &Path,
    analysis: &Analysis,
    choice: Option<bool>,
    asker: &Asker,
    problems: &mut Vec<Problem>,
) -> Result<Option<bool>> {
    let path = root.join(BASELINE_FILE);
    let reports = analysis.diags.len();
    if reports == 0 {
        return Ok(None);
    }
    let unread = unread(&analysis.project.errors).count();
    if unread > 0 {
        problems.push(not_written("baseline", &shown_path(&path), unread));
        return Ok(Some(false));
    }
    let wanted = match choice {
        Some(given) => given,
        None => asker.ask(
            &format!(
                "heki check reports {reports} diagnostic(s) now: record them in a Ratchet baseline, {}?",
                shown_text(&path)
            ),
            true,
            "`--baseline` or `--no-baseline`",
        )?,
    };
    Ok(Some(wanted))
}

/// Writes the files of `plan`, or with `--dry-run` prints the text ones as diffs, then the
/// baseline, so that applying the preview gives a project `heki check` accepts.
fn write(plan: &Plan, dry_run: bool, color: ColorChoice) -> Result<()> {
    if dry_run {
        let styles = stdout_styles(color);
        for f in &plan.texts {
            let old = f.old.as_deref().unwrap_or_default();
            print_diff(&shown_bytes(&f.path), old, &f.new, &styles)?;
        }
        if let Some(baseline) = &plan.baseline {
            let old = if baseline.replaces {
                read_text(&baseline.path)?
            } else {
                String::new()
            };
            print_diff(&shown_bytes(&baseline.path), &old, &baseline.text, &styles)?;
        }
        return Ok(());
    }
    // The baseline goes first: the configuration names it, and `heki check` fails on a named
    // baseline it cannot load.
    if let Some(baseline) = &plan.baseline {
        write_text(&baseline.path, &baseline.text)?;
    }
    for f in &plan.texts {
        write_text(&f.path, &f.new)?;
    }
    for destination in &plan.skills {
        skill::write(destination).map_err(|e| {
            skill::unwritable(&shown_path(destination), &e, "make the directory writable")
        })?;
    }
    Ok(())
}

/// What was written (or would be), then the notes, then what the project should do next, on
/// stderr: three parts with a blank line between them.
fn summarize(plan: &Plan, args: &InitArgs, styles: &Stylesheet) {
    let verbs = Verbs::of(args.dry_run);
    let path = |path: &Path| styles.path_text(shown_text(path)).to_string();
    let mut files = Vec::new();
    for f in &plan.texts {
        let verb = verbs.file(f.old.is_some());
        files.push(format!("{} {}", styles.heading(verb), path(&f.path)));
    }
    if let Some(baseline) = &plan.baseline {
        files.insert(
            1,
            format!(
                "{} {} ({} entries, {} diagnostic(s))",
                styles.heading(verbs.file(baseline.replaces)),
                path(&baseline.path),
                baseline.entries,
                baseline.reports
            ),
        );
    }
    for destination in &plan.skills {
        files.push(format!(
            "{} the heki Agent Skill (experimental) at {}",
            styles.heading(verbs.install),
            path(destination)
        ));
    }
    for kept in &plan.kept {
        files.push(format!(
            "{} has the heki section already ({})",
            path(kept),
            styles.code_spans("`--force` writes it again")
        ));
    }
    let mut lines = Vec::new();
    let shown_config = shown_text(&plan.root.join(plan.file));
    if !plan.excluded.is_empty() {
        lines.push(format!(
            "{shown_config} excludes {} file(s) that cannot be parsed or decoded (`extend-exclude`): {}",
            plan.excluded.len(),
            plan.excluded.join(", ")
        ));
    }
    if !plan.to_repair.is_empty() {
        lines.push(format!(
            "{} file(s) cannot be parsed or decoded and stay checked: repair them, or run `heki init --force --exclude-unparseable` to exclude them: {}",
            plan.to_repair.len(),
            plan.to_repair.join(", ")
        ));
    }
    for other in plan.existing.iter().filter(|name| **name != plan.file) {
        let shown = shown_text(&plan.root.join(other));
        let other = if *other == PYPROJECT {
            format!("the [tool.heki] table of {shown}")
        } else {
            shown
        };
        lines.push(format!(
            "note: heki reads {shown_config} first, so {other} is no longer read: remove it"
        ));
    }
    if let Some(advice) = &plan.advice {
        let proposed = Proposed {
            advice,
            enabled: plan.enabled,
            scope: plan.scope,
        };
        lines.extend(advice_lines(
            &shown_config,
            proposed,
            plan.baseline.is_some(),
            args,
        ));
    }
    let mut owned = vec![plan.file];
    if plan.baseline.is_some() {
        owned.push(BASELINE_FILE);
    }
    lines.push(codeowners_line(&plan.root, &owned));
    let notes = lines.iter().map(|line| styles.code_spans(line)).collect();
    let recorded = plan.baseline.as_ref().map_or_else(Vec::new, |baseline| {
        recorded_lines(baseline, &verbs, styles)
    });
    let next = format!(
        "{} {}",
        styles.heading("Next:"),
        styles.code_spans("`heki check`, and `heki recommend` for what else fits the project.")
    );
    let parts: [Vec<String>; 4] = [files, recorded, notes, vec![next]];
    for (i, part) in parts.iter().filter(|part| !part.is_empty()).enumerate() {
        if i > 0 {
            eprintln!();
        }
        for line in part {
            eprintln!("{line}");
        }
    }
}

/// The reports `baseline` records, which `heki check` no longer shows, listed once: a run that
/// passes says only how many there are, and a person or an agent that takes the default answers
/// would not see them otherwise. Then the command that shows them.
fn recorded_lines(baseline: &NewBaseline, verbs: &Verbs, styles: &Stylesheet) -> Vec<String> {
    let mut lines = vec![format!(
        "{} {} {} report(s), which heki check {}:",
        shown_text(&baseline.path),
        verbs.record,
        baseline.reports,
        verbs.no_longer_shows
    )];
    let listed = heki_diagnostics::render(
        &baseline.listed,
        &[],
        heki_diagnostics::OutputFormat::Concise,
        styles,
        &|_, _| None,
    );
    lines.extend(listed.lines().map(str::to_owned));
    let more = baseline.reports - baseline.listed.len();
    if more > 0 {
        lines.push(format!("and {more} more."));
    }
    lines.push(styles.code_spans("`heki check --no-baseline` shows them."));
    lines
}

/// How the summary says what was done, or with `--dry-run` what would be.
struct Verbs {
    create: &'static str,
    update: &'static str,
    install: &'static str,
    record: &'static str,
    no_longer_shows: &'static str,
}

impl Verbs {
    fn of(dry_run: bool) -> Self {
        if dry_run {
            Self {
                create: "Would create",
                update: "Would update",
                install: "Would install",
                record: "would record",
                no_longer_shows: "would no longer show",
            }
        } else {
            Self {
                create: "Created",
                update: "Updated",
                install: "Installed",
                record: "records",
                no_longer_shows: "no longer shows",
            }
        }
    }

    /// The verb of a file written, which `replaces` one there.
    fn file(&self, replaces: bool) -> &'static str {
        if replaces { self.update } else { self.create }
    }
}

/// A text file `heki init` writes: `old` is its text now, `None` for a new file.
struct TextFile {
    path: PathBuf,
    old: Option<String>,
    new: String,
}

fn write_text(path: &Path, text: &str) -> Result<()> {
    heki_ast::write_atomically(path, text.as_bytes())
        .map_err(|e| failure::unwritable(&shown_path(path), &e))?;
    Ok(())
}

fn read_text(path: &Path) -> Result<String> {
    Ok(std::fs::read_to_string(path).map_err(|e| FileError::unreadable(path, &e))?)
}

/// `path` may be written only with `--force` when it is there already.
fn refuse_replacing(path: &Path, force: bool) -> Result<()> {
    if path.exists() && !force {
        return Err(Problem::new("the file is there already")
            .at_file(&shown_path(path))
            .help("pass `--force` to replace it")
            .docs(Docs::Init)
            .into());
    }
    Ok(())
}

/// The command a coding agent's shell, which has no terminal, sets heki up with: the default
/// answers set up no agent, so it names the options that do.
const AGENT_INIT: &str =
    "`heki init --yes --agents-md --skill claude-code` (`--skill codex` for Codex)";

/// Asks the questions the options leave open: on stderr, the answers read from stdin, or with
/// `--yes` the default answers.
struct Asker {
    yes: bool,
    terminal: bool,
    /// Whether `--skill` or `--agents-md` says how the coding agents are set up.
    agents_given: bool,
    /// What the first question is preceded by, until it is asked.
    intro: Cell<Option<String>>,
}

impl Asker {
    fn new(args: &InitArgs, root: &Path) -> Self {
        Self {
            yes: args.yes,
            terminal: std::io::stdin().is_terminal() || std::env::var_os(TERMINAL_ENV).is_some(),
            agents_given: !args.skill.is_empty() || args.agents_md,
            intro: Cell::new(Some(format!(
                "heki init in {}: Enter takes the answer in capitals.",
                shown_dir(root)
            ))),
        }
    }

    /// The answer to `question`, whose default is `default` and whose answer `options` give
    /// on the command line. A run whose standard input is not a terminal never waits for one.
    fn ask(&self, question: &str, default: bool, options: &str) -> Result<bool> {
        if self.yes {
            return Ok(default);
        }
        if !self.terminal {
            let mut problem = Problem::new(format!(
                "`heki init` needs an answer, and the standard input is not a terminal: {question}"
            ))
            .help(format!(
                "pass `--yes` to take the default answers, or answer this question with {options}"
            ));
            if !self.agents_given {
                problem = problem.help(format!(
                    "in a coding agent's shell, run {AGENT_INIT}: the default answers set up no agent"
                ));
            }
            return Err(problem.docs(Docs::Init).into());
        }
        if let Some(intro) = self.intro.take() {
            eprintln!("{intro}");
        }
        let choices = if default { "[Y/n]" } else { "[y/N]" };
        loop {
            eprint!("{question} {choices} ");
            let mut line = String::new();
            if std::io::stdin().lock().read_line(&mut line)? == 0 {
                return Err(
                    Problem::new("the input ended before an answer: nothing was written")
                        .help("answer each question, or pass `--yes` to take the default answers")
                        .docs(Docs::Init)
                        .into(),
                );
            }
            match line.trim().to_ascii_lowercase().as_str() {
                "" => return Ok(default),
                "y" | "yes" => return Ok(true),
                "n" | "no" => return Ok(false),
                _ => eprintln!("Answer y or n."),
            }
        }
    }
}

/// The project's `pyproject.toml`, as written and as a document the settings table can be taken
/// out of.
struct PyProject {
    text: String,
    doc: toml_edit::DocumentMut,
}

impl PyProject {
    fn read(root: &Path) -> Result<Option<Self>> {
        let path = root.join(PYPROJECT);
        if !path.is_file() {
            return Ok(None);
        }
        let text = read_text(&path)?;
        let doc = text.parse().map_err(|e: toml_edit::TomlError| {
            Problem::new(format!(
                "cannot read the TOML: {}",
                e.message().trim().replace('\n', "; ")
            ))
            .at_file(&shown_path(&path))
            .docs(Docs::ConfigFiles)
        })?;
        Ok(Some(Self { text, doc }))
    }

    fn has_settings(&self) -> bool {
        (self.doc.get("tool")).is_some_and(|tool| tool.get("heki").is_some())
    }

    /// The text without the settings table.
    fn without_settings(&self) -> String {
        if !self.has_settings() {
            return self.text.clone();
        }
        let mut doc = self.doc.clone();
        (doc["tool"].as_table_like_mut())
            .expect("`tool` holds the settings")
            .remove("heki");
        doc.to_string()
    }
}

/// The heki configurations of the project root, in the order heki looks for them.
fn configurations(root: &Path, pyproject: Option<&PyProject>) -> Vec<&'static str> {
    HekiConfig::FILES
        .into_iter()
        .filter(|name| match *name {
            PYPROJECT => pyproject.is_some_and(PyProject::has_settings),
            name => root.join(name).is_file(),
        })
        .collect()
}

/// The file the configuration goes into: `--config`, else the answer to the first question,
/// asked when the project has a `pyproject.toml`, whose default is that file when its
/// `[tool.heki]` table holds the configuration now.
fn config_file(
    args: &InitArgs,
    asker: &Asker,
    root: &Path,
    pyproject: Option<&PyProject>,
    existing: &[&str],
) -> Result<&'static str> {
    let file = match (args.config.as_deref(), pyproject) {
        (Some(PYPROJECT), _) => PYPROJECT,
        (Some(_), _) | (None, None) => CONFIG_FILE,
        (None, Some(_)) => {
            let heki_toml = asker.ask(
                &format!(
                    "Write the configuration to {CONFIG_FILE} (n: the [tool.heki] table of {PYPROJECT})?"
                ),
                existing != [PYPROJECT],
                "`--config`",
            )?;
            if heki_toml { CONFIG_FILE } else { PYPROJECT }
        }
    };
    if let Some(first) = existing
        .iter()
        .find(|name| file == PYPROJECT && **name != PYPROJECT)
    {
        return Err(Problem::new(format!(
            "heki reads {first} before {PYPROJECT}, so a [tool.heki] table would not be read"
        ))
        .at_file(&shown_path(&root.join(first)))
        .help(format!(
            "write the configuration to {CONFIG_FILE} (`--config {CONFIG_FILE}`), or remove {first} first"
        ))
        .docs(Docs::ConfigFiles)
        .into());
    }
    Ok(file)
}

/// The configuration `heki init` writes.
#[derive(Clone)]
struct Config<'a> {
    layout: ConfigLayout,
    /// What the file holds before the settings: the rest of a `pyproject.toml`.
    before: &'a str,
    target_version: Option<RequiresPython>,
    baseline: bool,
    /// The paths of the files that cannot be analyzed, which `extend-exclude` names as glob
    /// patterns ([`exclusion_pattern`]).
    excluded: &'a [String],
    /// The keys `heki recommend` proposes.
    proposed: Option<Proposed<'a>>,
}

impl Config<'_> {
    fn text(&self) -> String {
        let mut out = self.before.trim_end().to_owned();
        if !out.is_empty() {
            out.push_str("\n\n");
        }
        let _ = writeln!(out, "# heki settings: {}", Docs::Configuration.url());
        if let Some(prefix) = self.layout.table_prefix() {
            let _ = writeln!(out, "[{prefix}]");
        }
        if let Some(RequiresPython { version, fit }) = self.target_version {
            let why = match fit {
                RequiresPythonFit::Oldest => {
                    "the oldest Python that `requires-python` allows".to_owned()
                }
                RequiresPythonFit::OlderUnsupported(Some(oldest)) => format!(
                    "the oldest Python heki supports that `requires-python` allows (it starts at {}.{})",
                    oldest.major, oldest.minor
                ),
                RequiresPythonFit::OlderUnsupported(None) => {
                    "the oldest Python heki supports that `requires-python` allows".to_owned()
                }
                RequiresPythonFit::Nearest => {
                    "`requires-python` allows no Python heki supports (3.11 to 3.15): the nearest one"
                        .to_owned()
                }
            };
            let _ = writeln!(out, "target-version = \"{}\"  # {why}", version.tag());
        }
        if self.baseline {
            let _ = writeln!(out, "baseline = \"{BASELINE_FILE}\"");
        }
        if !self.excluded.is_empty() {
            let names: Vec<String> = (self.excluded.iter())
                .map(|path| toml_edit::Value::from(exclusion_pattern(path)).to_string())
                .collect();
            let _ = writeln!(
                out,
                "# files that cannot be parsed or decoded\nextend-exclude = [{}]",
                names.join(", ")
            );
        }
        let lint_header = match self.layout.table_prefix() {
            Some(prefix) => format!("[{prefix}.lint]"),
            None => "[lint]".to_owned(),
        };
        let (enabled, others, proposed_src, proposed_lint) = match self.proposed {
            Some(proposed) => {
                let block = &proposed.advice.block;
                let (enabled, others): (Vec<_>, Vec<_>) =
                    proposed.contracts().into_iter().partition(|(_, on)| *on);
                let src = if proposed.sets_src() {
                    let _ = write!(out, "\n{SOURCE_ROOTS}{}", block.settings);
                    ""
                } else {
                    block.settings.as_str()
                };
                // Strip the redundant `[lint]` header so uncommenting `extend-select` merges into
                // the `[lint]` table written below instead of declaring a duplicate table.
                let lint_keys: String = block
                    .tables
                    .lines()
                    .filter(|line| *line != lint_header && !line.is_empty())
                    .map(|line| format!("{line}\n"))
                    .collect();
                (enabled, others, src, lint_keys)
            }
            None => (Vec::new(), Vec::new(), "", String::new()),
        };
        // Root settings (including commented `src`) and commented contracts precede `[lint]` so
        // uncommenting a root key never lands inside `[lint]`, and `toml_edit` removes generated
        // comments cleanly with `[tool.heki.lint]` on forced `pyproject.toml` updates.
        if !proposed_src.is_empty() || !others.is_empty() {
            let mut parts = Vec::new();
            if !proposed_src.is_empty() {
                parts.push(commented(proposed_src));
            }
            for (table, _) in others {
                parts.push(commented(table));
            }
            let _ = write!(out, "\n{PROPOSED}{}", parts.join("\n"));
        }
        let _ = write!(out, "\n{lint_header}\n");
        if !proposed_lint.is_empty() {
            let _ = write!(out, "{}", commented(&proposed_lint));
        }
        let _ = write!(out, "{INLINE_SUPPRESSIONS}");
        if !enabled.is_empty() {
            let tables: Vec<&str> = enabled.into_iter().map(|(table, _)| table).collect();
            let _ = write!(out, "\n{ENABLED}{}", tables.join("\n"));
        }
        out
    }
}

/// Which contract kinds `heki init` emits from `heki recommend`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ContractScope {
    /// Only coarse [`ContractKind::EffectBoundaries`] and [`ContractKind::ImportBoundaries`]
    /// contracts, capped at [`MAX_COARSE_BOUNDARIES`] total.
    Coarse,
    /// All contract kinds: every ready contract enabled under `--contracts all`, and the first
    /// [`MAX_BLOCKS_SHOWN`] of each kind commented out for the rest.
    All,
}

/// Whether `kind` is a coarse architectural boundary included by default in `heki init`.
/// Fine-grained ownership contracts remain available via `heki recommend` or `--contracts all`.
fn is_coarse(kind: ContractKind) -> bool {
    matches!(
        kind,
        ContractKind::EffectBoundaries | ContractKind::ImportBoundaries
    )
}

/// The advice whose keys the configuration holds, whether the contracts of it that can be
/// enabled are ([`enableable`]), and which contract kinds are included.
#[derive(Clone, Copy)]
struct Proposed<'a> {
    advice: &'a Advice,
    enabled: bool,
    scope: ContractScope,
}

impl<'a> Proposed<'a> {
    /// Whether the configuration sets the source roots the block proposes (`src`): with the
    /// contracts enabled, when one of them names what it names only under them ([`needed_src`]).
    fn sets_src(self) -> bool {
        self.enabled && needed_src(self.advice, self.scope).is_some()
    }

    /// Whether the contracts enabled were tried with source roots the block proposes, which the
    /// configuration sets only when one of them needs them ([`Self::sets_src`]).
    fn tried_under_src(self) -> bool {
        self.enabled && proposed_src(self.advice).is_some()
    }

    /// The contract tables written, in the block's order, each with whether it is enabled.
    /// Under [`ContractScope::Coarse`], only coarse [`ContractKind::EffectBoundaries`] and
    /// [`ContractKind::ImportBoundaries`] entries are kept (up to [`MAX_COARSE_BOUNDARIES`] total,
    /// balanced across both kinds). Under [`ContractScope::All`], the first [`MAX_BLOCKS_SHOWN`]
    /// of each kind are kept, plus every ready contract when enabled.
    fn contracts(self) -> Vec<(&'a str, bool)> {
        if self.scope == ContractScope::Coarse {
            return select_coarse(self.advice, false)
                .into_iter()
                .map(|(_, table)| (table.toml.as_str(), self.enabled && table.ready))
                .collect();
        }
        let mut of_kind: BTreeMap<ContractKind, usize> = BTreeMap::new();
        contract_tables(self.advice)
            .filter_map(|(kind, table)| {
                let shown = of_kind.entry(kind).or_default();
                *shown += 1;
                let enabled = self.enabled && table.ready;
                (enabled || *shown <= MAX_BLOCKS_SHOWN).then_some((table.toml.as_str(), enabled))
            })
            .collect()
    }
}

/// Select up to [`MAX_COARSE_BOUNDARIES`] coarse contracts (`effect-boundaries` and
/// `import-boundaries`), interleaving ready entries across both kinds first and filling any
/// remaining slots with non-ready entries when `!ready_only`. This guarantees that
/// `select_coarse(advice, true)` is always the exact ready prefix of `select_coarse(advice, false)`.
fn select_coarse<'a>(
    advice: &'a Advice,
    ready_only: bool,
) -> Vec<(ContractKind, &'a ContractTable)> {
    let mut ready_effects: Vec<&ContractTable> = Vec::new();
    let mut ready_imports: Vec<&ContractTable> = Vec::new();
    let mut other_effects: Vec<&ContractTable> = Vec::new();
    let mut other_imports: Vec<&ContractTable> = Vec::new();
    for (kind, table) in contract_tables(advice) {
        match (kind, table.ready) {
            (ContractKind::EffectBoundaries, true) => ready_effects.push(table),
            (ContractKind::ImportBoundaries, true) => ready_imports.push(table),
            (ContractKind::EffectBoundaries, false) if !ready_only => other_effects.push(table),
            (ContractKind::ImportBoundaries, false) if !ready_only => other_imports.push(table),
            _ => {}
        }
    }
    let mut picked = Vec::new();
    let interleave = |picked: &mut Vec<(ContractKind, &'a ContractTable)>,
                      effects: &[&'a ContractTable],
                      imports: &[&'a ContractTable]| {
        let (mut ei, mut ii) = (0usize, 0usize);
        while picked.len() < MAX_COARSE_BOUNDARIES && (ei < effects.len() || ii < imports.len()) {
            if ei < effects.len() {
                picked.push((ContractKind::EffectBoundaries, effects[ei]));
                ei += 1;
            }
            if picked.len() < MAX_COARSE_BOUNDARIES && ii < imports.len() {
                picked.push((ContractKind::ImportBoundaries, imports[ii]));
                ii += 1;
            }
        }
    };
    interleave(&mut picked, &ready_effects, &ready_imports);
    if !ready_only {
        interleave(&mut picked, &other_effects, &other_imports);
    }
    picked
}

/// The contract tables of the block of `advice`, in its order, each with its kind.
fn contract_tables(advice: &Advice) -> impl Iterator<Item = (ContractKind, &ContractTable)> {
    // The report lists the block's contracts in the order the block writes their tables.
    assert_eq!(advice.report.contracts.len(), advice.block.contracts.len());
    (advice.report.contracts.iter())
        .map(|contract| contract.kind)
        .zip(&advice.block.contracts)
}

/// The contract tables enabled for `scope`: those `heki recommend` marks ready, restricted to
/// coarse boundaries (up to [`MAX_COARSE_BOUNDARIES`] total) under [`ContractScope::Coarse`].
fn enableable(advice: &Advice, scope: ContractScope) -> Vec<(ContractKind, &ContractTable)> {
    match scope {
        ContractScope::Coarse => select_coarse(advice, true),
        ContractScope::All => contract_tables(advice).filter(|(_, t)| t.ready).collect(),
    }
}

/// How many fine-grained ownership candidates (`write-owners`, `read-owners`, `call-owners`)
/// `heki recommend` found across merged contract blocks.
fn fine_grained_candidates(advice: &Advice) -> usize {
    advice
        .report
        .contracts
        .iter()
        .filter(|contract| !is_coarse(contract.kind))
        .map(|contract| contract.candidates)
        .sum()
}

/// How many of `tables` there are of each kind, in their order: `2 write-owners, 1 read-owners`.
fn by_kind(tables: &[(ContractKind, &ContractTable)]) -> String {
    let mut counts: Vec<(ContractKind, usize)> = Vec::new();
    for (kind, _) in tables {
        match counts.iter_mut().find(|(k, _)| k == kind) {
            Some((_, n)) => *n += 1,
            None => counts.push((*kind, 1)),
        }
    }
    let counts: Vec<String> = (counts.iter())
        .map(|(kind, n)| format!("{n} {}", kind.key()))
        .collect();
    counts.join(", ")
}

/// Whether the contracts of `advice` that can be enabled ([`enableable`]) are: as `choice`
/// (`--contracts`) says, else the answer to the last question, asked only when there are some.
fn enable_contracts(
    advice: &Advice,
    choice: Option<InitContracts>,
    scope: ContractScope,
    asker: &Asker,
) -> Result<bool> {
    let ready = enableable(advice, scope);
    if ready.is_empty() {
        return Ok(false);
    }
    let src = with_src(advice, scope);
    match choice {
        Some(InitContracts::High | InitContracts::All) => Ok(true),
        Some(InitContracts::Commented) => Ok(false),
        None => asker.ask(
            &format!(
                "Enable the {} contract(s) the code keeps with high confidence ({}){src}, so that heki check fails on a change that breaks one?",
                ready.len(),
                by_kind(&ready)
            ),
            false,
            "`--contracts high` or `--contracts commented`",
        ),
    }
}

/// What the question and the summary of the contracts that can be enabled add when one of them
/// needs the `src` of the block, which is enabled with them ([`needed_src`]):
/// `, with `src = ["backend"]`, the source roots they are named under`.
fn with_src(advice: &Advice, scope: ContractScope) -> String {
    needed_src(advice, scope).map_or_else(String::new, |src| {
        format!(", with `{src}`, the source roots they are named under")
    })
}

/// The keys the block sets in the settings table, the source roots it proposes
/// (`src = ["backend"]`), when it sets some.
fn proposed_src(advice: &Advice) -> Option<&str> {
    Some(advice.block.settings.trim_end()).filter(|src| !src.is_empty())
}

/// [`proposed_src`], when a contract that can be enabled ([`enableable`]) names a definition as
/// only those source roots name it: a file below one of them.
fn needed_src(advice: &Advice, scope: ContractScope) -> Option<&str> {
    let needed = enableable(advice, scope)
        .iter()
        .any(|(_, table)| table.needs_src);
    proposed_src(advice).filter(|_| needed)
}

/// `toml` with each line commented out.
fn commented(toml: &str) -> String {
    toml.lines()
        .map(|line| format!("{}\n", format!("# {line}").trim_end()))
        .collect()
}

/// The project, the rule selection, and the reports of `heki check` with the configuration
/// `text` in the file `config`.
struct Analysis {
    project: Project,
    selection: RuleSelection,
    diags: Vec<Diagnostic>,
}

/// The project at `root` loaded with the configuration `text` in the file `config`.
fn load(root: &Path, config: &Path, text: &str) -> Result<Project> {
    let paths = [root.to_path_buf()];
    Ok(Project::load(&ProjectOptions {
        paths: &paths,
        config: Some(config),
        config_text: Some(text),
        ..ProjectOptions::default()
    })?)
}

fn analyze(root: &Path, config: &Path, text: &str) -> Result<Analysis> {
    let project = load(root, config, text)?;
    let spinner = Spinner::start(format!(
        "Analyzing {}",
        counted(project.files.len(), "file")
    ));
    let selection = selection(&Selectors::default(), &project)?;
    let indexed = Indexed::build(project, selection, None, Facts::Check)?;
    let (mut diags, _) = indexed.diagnose()?;
    drop(spinner);
    add_file_reports(&mut diags, &indexed.project.errors);
    let Indexed {
        project,
        index,
        selection,
        ..
    } = indexed;
    drop(index);
    Ok(Analysis {
        project,
        selection,
        diags,
    })
}

/// A Ratchet baseline of every report, as `heki check --update-baseline` writes a new one.
struct NewBaseline {
    path: PathBuf,
    /// Whether a file is there now, which `--force` replaces.
    replaces: bool,
    text: String,
    entries: usize,
    reports: usize,
    /// The first [`LISTED_REPORTS`] of the reports, those that fail a run at the default
    /// `fail-on` first, each at its path as the summary shows it.
    listed: Vec<Diagnostic>,
}

fn new_baseline(root: &Path, analysis: &Analysis) -> NewBaseline {
    let path = root.join(BASELINE_FILE);
    let (diags, project) = (&analysis.diags, &analysis.project);
    let key_path = project.baseline_key();
    let written = BaselineVersion::default();
    let counts = baseline_counts(diags, &key_path, written);
    let contracts_of = heki_rules::entry_contracts(&project.env.cfg);
    let contracts = baseline_contracts(diags, &key_path, &contracts_of, written);
    let baseline = RatchetBaseline::from_counts(counts, contracts);
    let mut listed: Vec<&Diagnostic> = diags.iter().collect();
    listed.sort_by_key(|d| !d.fails_run(Severity::Error));
    let listed = (listed.into_iter().take(LISTED_REPORTS))
        .map(|d| Diagnostic {
            path: shown_path(&d.path),
            ..d.clone()
        })
        .collect();
    NewBaseline {
        replaces: path.exists(),
        path,
        text: baseline.to_toml_string(),
        entries: baseline.counts.len(),
        reports: diags.len(),
        listed,
    }
}

/// The agents to install the skill for, and whether the instruction files get the heki section:
/// as `--skill` and `--agents-md` say, else from the answers.
fn agents(args: &InitArgs, asker: &Asker, root: &Path) -> Result<(Vec<SkillAgent>, bool)> {
    if !args.skill.is_empty() || args.agents_md {
        let mut skills = Vec::new();
        for agent in &args.skill {
            if !skills.contains(agent) {
                skills.push(*agent);
            }
        }
        return Ok((skills, args.agents_md));
    }
    let options = "`--skill` and `--agents-md`";
    if !asker.ask(
        "Set up coding agents (the Agent Skill, AGENTS.md)?",
        false,
        options,
    )? {
        return Ok((Vec::new(), false));
    }
    let mut skills = Vec::new();
    for (agent, name, reads) in [
        (
            SkillAgent::ClaudeCode,
            "Claude Code",
            [".claude", CLAUDE_MD],
        ),
        (SkillAgent::Codex, "Codex", [".agents", AGENTS_MD]),
    ] {
        let destination = shown_text(&skill::below(root, agent));
        let detected = reads.iter().any(|name| root.join(name).exists());
        let question = format!("Install the heki Agent Skill for {name} in {destination}?");
        if asker.ask(&question, detected, options)? {
            skills.push(agent);
        }
    }
    let files: Vec<&str> = (instruction_files(root)?.into_iter())
        .map(|(name, _)| name)
        .collect();
    let question = match files.as_slice() {
        [] => format!("Create {AGENTS_MD} with a heki section?"),
        files => format!("Add a heki section to {}?", files.join(" and ")),
    };
    Ok((skills, asker.ask(&question, !files.is_empty(), options)?))
}

/// Where the skill for `agent` goes, which only `--force` replaces.
fn skill_destination(root: &Path, agent: SkillAgent, force: bool) -> Result<PathBuf> {
    let destination = skill::below(root, agent);
    let shown = shown_path(&destination);
    match skill::place(&destination) {
        skill::Place::Taken => Err(skill::taken(&shown).help("remove it").into()),
        skill::Place::Installed if !force => Err(skill::installed(&shown)
            .help("pass `--force` to replace it with the skill of this heki")
            .into()),
        skill::Place::Installed | skill::Place::Free => Ok(destination),
    }
}

/// The agents' instruction files of the project that take the heki section, with their text:
/// `AGENTS.md` and `CLAUDE.md`, without a `CLAUDE.md` that imports `AGENTS.md` (an `@AGENTS.md`
/// line), whose agent reads the section there.
fn instruction_files(root: &Path) -> Result<Vec<(&'static str, String)>> {
    let mut files = Vec::new();
    for name in [AGENTS_MD, CLAUDE_MD] {
        let path = root.join(name);
        if path.is_file() {
            files.push((name, read_text(&path)?));
        }
    }
    files.retain(|(name, text)| {
        *name != CLAUDE_MD || !text.lines().any(|line| line.trim() == "@AGENTS.md")
    });
    Ok(files)
}

/// The instruction files with the heki section, into `texts`; a file that has it already is
/// left as it is unless `force`, into `kept`. Without such files, a new `AGENTS.md`.
fn sections(
    root: &Path,
    force: bool,
    texts: &mut Vec<TextFile>,
    kept: &mut Vec<PathBuf>,
) -> Result<()> {
    let found = instruction_files(root)?;
    let files: Vec<(&str, Option<String>)> = if found.is_empty() {
        vec![(AGENTS_MD, None)]
    } else {
        found
            .into_iter()
            .map(|(name, text)| (name, Some(text)))
            .collect()
    };
    for (name, old) in files {
        let path = root.join(name);
        let shown = shown_path(&path);
        let text = old.as_deref().unwrap_or_default();
        match with_section(text, force, &shown)? {
            Some(new) if new != text => texts.push(TextFile { path, old, new }),
            _ => kept.push(path),
        }
    }
    Ok(())
}

/// `text` with the heki section: appended, or with `force` in place of the one it has. `None`:
/// it has the section, and it stays.
fn with_section(text: &str, force: bool, shown: &Path) -> Result<Option<String>> {
    let Some(start) = text.find(BEGIN) else {
        let text = text.trim_end();
        let gap = if text.is_empty() { "" } else { "\n\n" };
        return Ok(Some(format!("{text}{gap}{SECTION}\n")));
    };
    if !force {
        return Ok(None);
    }
    let Some(length) = text[start..].find(END) else {
        return Err(Problem::new(format!(
            "the heki section has no line `{END}` after `{BEGIN}`"
        ))
        .at_file(shown)
        .help(format!(
            "add `{END}` where the section ends, or remove the section"
        ))
        .docs(Docs::Init)
        .into());
    };
    let end = start + length + END.len();
    Ok(Some(format!("{}{SECTION}{}", &text[..start], &text[end..])))
}

/// `heki recommend` on the analyzed project, as it runs with the configuration `heki init`
/// writes.
fn advise(root: &Path, analysis: Analysis) -> Result<Advice> {
    let paths = [root.to_path_buf()];
    let errors = shown_errors(&analysis.project.errors);
    let surroundings = Surroundings::read(&analysis.project, &shown_text)?;
    let spinner = Spinner::start(format!(
        "Analyzing {} for heki recommend",
        counted(analysis.project.files.len(), "file")
    ));
    recommend(Request {
        project: analysis.project,
        root: shown_dir(root),
        current: analysis.selection,
        snapshot: None,
        baseline: None,
        paths: &paths,
        analyzed_paths: &paths,
        check_options: Vec::new(),
        shown: &shown_text,
        errors,
        // Every block, not the first of each kind the text shows: `--contracts high` enables
        // every ready one.
        all: true,
        focus: None,
        diff: false,
        narrowing: Narrowing::default(),
        surroundings,
        phase: &|phase| spinner.phase(phase),
    })
    .map_err(Into::into)
}

/// What the summary says of the advice: the contracts enabled, where the other keys are, the
/// contracts that could be enabled, and the exact type suggestions, which only `heki recommend`
/// applies.
fn advice_lines(
    shown_config: &str,
    proposed: Proposed<'_>,
    has_baseline: bool,
    args: &InitArgs,
) -> Vec<String> {
    let advice = proposed.advice;
    let ready = enableable(advice, proposed.scope);
    let fine_grained = fine_grained_candidates(advice);
    let mut lines = Vec::new();
    if advice.block.toml.is_empty() {
        lines.push("heki recommend proposed no keys.".to_owned());
    }
    if proposed.enabled {
        let src = needed_src(advice, proposed.scope).map_or_else(String::new, |src| {
            format!(" It sets `{src}` too, the source roots they are named under.")
        });
        lines.push(format!(
            "{shown_config} enables the {} contract(s) the code keeps with high confidence ({}), \
             and heki check fails on a change that breaks one.{src} Look over \
             them before you commit {shown_config}.",
            ready.len(),
            by_kind(&ready)
        ));
    }
    let tables = proposed.contracts();
    let commented = (!advice.block.settings.is_empty() && !proposed.sets_src())
        || !advice.block.tables.is_empty()
        || tables.iter().any(|(_, enabled)| !enabled);
    if commented {
        let keys = if proposed.enabled {
            "the other keys"
        } else {
            "the keys"
        };
        lines.push(format!(
            "{shown_config} holds {keys} heki recommend proposes, commented out: review them \
             (`heki recommend` shows the evidence of each) and remove the `#` of those you keep."
        ));
    }
    if !proposed.enabled && !ready.is_empty() {
        let command = if args.dry_run {
            "heki init --contracts high"
        } else {
            "heki init --force --contracts high"
        };
        lines.push(format!(
            "heki recommend found {} contract(s) the code keeps with high confidence ({}){}. \
             Keeping them is the maintainers' decision: `{command}` writes them enabled.",
            ready.len(),
            by_kind(&ready),
            with_src(advice, proposed.scope)
        ));
    }
    if args.contracts == Some(InitContracts::High) && ready.is_empty() {
        let which = if fine_grained > 0 {
            "no `effect-boundaries` contract"
        } else {
            "none"
        };
        lines.push(format!(
            "`--contracts high` enables no contract: heki recommend found {which} the code keeps \
             with high confidence."
        ));
    }
    if proposed.scope == ContractScope::Coarse && fine_grained > 0 {
        if has_baseline && proposed_src(advice).is_some() && !proposed.sets_src() {
            lines.push(format!(
                "heki recommend found {fine_grained} fine-grained ownership candidate(s) before \
                 writing {BASELINE_FILE}: run `heki recommend` to inspect them (if \
                 {BASELINE_FILE} blocks the proposed `src`, comment out the `baseline` line in \
                 {shown_config} temporarily to inspect; enabling `src` may require reconciling \
                 {BASELINE_FILE})."
            ));
        } else {
            lines.push(format!(
                "heki recommend found {fine_grained} fine-grained ownership candidate(s): run \
                 `heki recommend` to inspect them."
            ));
        }
    }
    let (exact, _) = advice.report.suggestions.totals();
    if exact > 0 {
        lines.push(format!(
            "heki recommend found {exact} exact type suggestion group(s): `heki recommend --focus \
             types --diff | git apply` adds the annotations (heki init changes no Python file)."
        ));
    }
    lines
}

/// The line on giving the heki files `owned` (relative to the root) an owner: the code owners
/// file of the project when it has one and does not name them yet.
fn codeowners_line(root: &Path, owned: &[&str]) -> String {
    let them = if owned.len() == 1 { "it" } else { "them" };
    let reason = format!("so that a maintainer reviews every change to {them}");
    let Some(path) = CODEOWNERS
        .iter()
        .map(|n| root.join(n))
        .find(|p| p.is_file())
    else {
        return format!(
            "Give {} an owner in CODEOWNERS (.github/CODEOWNERS), {reason}.",
            owned.join(" and ")
        );
    };
    let named = std::fs::read_to_string(&path).unwrap_or_default();
    let missing: Vec<&str> = (owned.iter().copied())
        .filter(|file| !named.contains(file))
        .collect();
    if missing.is_empty() {
        return format!(
            "{} gives {} an owner.",
            shown_text(&path),
            owned.join(" and ")
        );
    }
    format!(
        "Add {} to {}, {reason}.",
        missing.join(" and "),
        shown_text(&path)
    )
}
