//! `heki init`: sets heki up in the project `heki check` finds from the working
//! directory, from a few questions or the options: the configuration (`heki.toml`, or the
//! `[tool.heki]` table of `pyproject.toml`) with `target-version` from `requires-python` and the
//! keys `heki recommend` proposes commented out, or on request the contracts it keeps with high
//! confidence enabled with the source roots it names them under, a Ratchet baseline of what
//! `heki check` reports now with that configuration, the Agent Skill, a heki section in the
//! agents' instructions, a Stop hook, and a workflow. It changes no Python file, writes nothing
//! before every question is answered and every file it would replace may be replaced, and replaces
//! a heki file only with `--force`. Exit codes: 0 written (or shown with `--dry-run`), 2 refused,
//! or a file that cannot be read, analyzed, or written.

mod stop_hook;
mod workflow;

use crate::check::{
    add_file_reports, finish, not_written, print_diff, shown_bytes, shown_dir, shown_errors,
    shown_path, shown_text,
};
use crate::color::{stderr_styles, stdout_styles};
use crate::progress::{Spinner, counted};
use crate::{
    ColorChoice, InitArgs, InitContracts, OutputFormat, SkillAgent, failure, on_off, skill,
};
use anyhow::Result;
use clap::ValueEnum;
use heki_diagnostics::{
    BaselineVersion, Diagnostic, RatchetBaseline, Stylesheet, baseline_contracts, baseline_counts,
    path_text,
};
use heki_env::discovery::configurations;
use heki_env::{ConfigLayout, Docs, Problem, RequiresPython, RequiresPythonFit, Severity};
use heki_rules::project::{
    Facts, FileError, INLINE_SUPPRESSION, Indexed, Project, ProjectOptions,
    canonical_allowing_missing, find_root, rel_posix,
};
use heki_rules::recommend::contracts::{ContractKind, MAX_BLOCKS_SHOWN};
use heki_rules::recommend::import_walls::{self, ImportWalls, WallForm};
use heki_rules::recommend::{Advice, Discovery, Narrowing, Request, Surroundings, recommend};
use heki_rules::{RuleSelection, Selectors};
use std::cell::Cell;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::{BufRead as _, IsTerminal as _, Write as _};
use std::iter;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

pub(crate) const CONFIG_FILE: &str = "heki.toml";
pub(crate) const PYPROJECT: &str = "pyproject.toml";
const BASELINE_FILE: &str = "heki-baseline.toml";
/// What goes in the `[lint]` table `heki init` writes to audit inline suppressions, or with
/// `denies` to fail on those of every tool. The comment precedes the key so `toml_edit` removes it
/// cleanly with `[tool.heki.lint]` on `--force`.
fn inline_suppressions(denies: bool) -> String {
    if denies {
        format!(
            "\
# A suppression comment of any tool fails heki check, unless the baseline records it.
# To allow one kind, add it to `allow`: {}
inline-suppressions = {{ deny = \"all\" }}
",
            Docs::InlineSuppressions.url()
        )
    } else {
        "\
# To also audit other tools' suppressions (e.g. # noqa: E501, # type: ignore), replace with:
# inline-suppressions = { deny = \"all\" }
inline-suppressions = \"report\"
"
        .to_owned()
    }
}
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
  definition of done: do not edit them or add `# heki: ignore`, `# noqa`, or `# type: ignore`
  unless the maintainer asks, since a check loosened to pass no longer checks the change.
<!-- heki:end -->";

/// What goes above the keys `heki recommend` proposes.
const PROPOSED: &str = "\
# The keys `heki recommend` proposes, commented out. A contract candidate is an invariant the
# code keeps today, not a decision: keep the contracts you intend to keep, and remove the `#` of
# their lines. Each has a `message` for its reports, and a change breaking it fails heki check.
# `heki recommend --all` shows the evidence of each.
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
# to the contract's allowed list. `heki recommend --all` shows the evidence of each.
";

pub(crate) fn run(args: &InitArgs) -> Result<ExitCode> {
    // The contracts `--agent` stands for are for a new configuration, and ask for none.
    let (keeps_configuration, args) = (only_adds(args), &with_agent(args));
    let plan = plan(args, keeps_configuration)?;
    write(&plan, args.dry_run, args.color)?;
    summarize(&plan, args, &stderr_styles(args.color));
    finish(OutputFormat::Full, &plan.problems, ExitCode::SUCCESS)
}

/// `args` with the options `--agent` stands for. One that is given beside it is kept.
fn with_agent(args: &InitArgs) -> InitArgs {
    let mut args = args.clone();
    if let Some(agent) = args.agent {
        args.yes = true;
        args.contracts = args.contracts.or(Some(InitContracts::High));
        args.agents_md = true;
        args.skill.push(agent);
        args.ci = Some("github".to_owned());
        let hook = (agent == SkillAgent::ClaudeCode).then(|| "claude-code".to_owned());
        args.hook = args.hook.or(hook);
    }
    args
}

/// Whether the options name files that go beside a configuration, and nothing about the
/// configuration itself: one that is there stays then, also with `--force`.
fn only_adds(args: &InitArgs) -> bool {
    let asks_for_one = args.recommend || args.baseline || args.exclude_unparseable;
    let asks_for_one = asks_for_one || args.config.is_some() || args.contracts.is_some();
    (args.agent.is_some() || args.ci.is_some() || args.hook.is_some()) && !asks_for_one
}

/// What `heki init` writes, decided before it writes anything.
#[derive(Default)]
struct Plan {
    root: PathBuf,
    /// The configuration file, relative to the root.
    file: &'static str,
    /// The heki configurations the project has now, which `--force` lets it replace.
    existing: Vec<&'static str>,
    /// The configuration file, then the other files, each with its text.
    texts: Vec<TextFile>,
    /// The script of the Stop hook, which has to be executable.
    script: Option<PathBuf>,
    baseline: Option<NewBaseline>,
    /// The files that decide a check, which a maintainer should own.
    owned: Vec<PathBuf>,
    /// Where the skill is installed.
    skills: Vec<PathBuf>,
    advice: Option<Advice>,
    /// Whether the contracts of the advice that can be enabled are ([`enableable`]).
    enabled: bool,
    /// Which contracts from `heki recommend` are included in the written configuration.
    scope: ContractScope,
    /// The files that stay as they are, with why.
    kept: Vec<(PathBuf, &'static str)>,
    /// What else the summary says of the files.
    notes: Vec<String>,
    /// The paths of the files that do not parse or decode, which the configuration excludes
    /// (`extend-exclude`).
    excluded: Vec<String>,
    /// Whether the configuration fails a new suppression comment of any tool.
    denies_comments: bool,
    /// The files that do not parse or decode and stay checked, to repair.
    to_repair: Vec<String>,
    /// What makes the run exit with 2 though it writes the rest: files that cannot be read.
    problems: Vec<Problem>,
}

impl Plan {
    /// Adds what `args` name beside the configuration, which `has_baseline` or not.
    fn add_files(&mut self, args: &InitArgs, has_baseline: bool) -> Result<()> {
        let agents = [SkillAgent::ClaudeCode, SkillAgent::Codex];
        for agent in agents.into_iter().filter(|a| args.skill.contains(a)) {
            let is_kept = !args.force && skill::is_current(&skill::below(&self.root, agent));
            let destination = skill_destination(&self.root, agent, args.force || is_kept)?;
            if is_kept {
                self.kept.push((destination, "is up to date"));
            } else {
                self.skills.push(destination);
            }
        }
        if args.agents_md {
            add_sections(self, args.force)?;
        }
        if args.hook.is_some() {
            stop_hook::add(self, args.force)?;
        }
        if args.ci.is_some() {
            workflow::add(self, has_baseline, args.force)?;
        }
        Ok(())
    }

    /// The path of `rel` below `top`, a file that decides a check. No part of it may be a link, which
    /// is found by the path alone: Git records no file behind one, and it may lead anywhere.
    fn place(&mut self, top: &Path, rel: &str) -> Result<PathBuf> {
        let path = top.join(rel);
        let mut below_top = path.ancestors().take_while(|at| *at != top);
        if let Some(link) = below_top.find(|at| at.is_symlink()) {
            // As it is written: `shown_path` may name the place it leads to.
            let link = link.strip_prefix(std::env::current_dir()?).unwrap_or(link);
            return Err(Problem::new(format!(
                "cannot write {rel}: {} is a link, and Git records no file behind it",
                path_text(link)
            ))
            .help("put a real file or folder there, or add the file or its entry by hand")
            .docs(Docs::Init)
            .into());
        }
        self.owned.push(path.clone());
        Ok(path)
    }

    /// Adds the file at `path` with the text `new`. One there with another text is replaced only
    /// with `force`.
    fn add_file(&mut self, path: PathBuf, new: String, force: bool) -> Result<()> {
        let old = path.exists().then(|| read_text(&path)).transpose()?;
        let is_script = self.script.as_ref() == Some(&path);
        // Git may check a file out with other line endings, with which a script does not run.
        let same = |old: &String| *old == new || !is_script && old.replace("\r\n", "\n") == new;
        if !old.as_ref().is_some_and(same) {
            refuse_replacing(&path, force)?;
        } else if !is_script || heki_ast::may_run(&path) {
            self.kept.push((path, "is up to date"));
            return Ok(());
        }
        self.texts.push(TextFile { path, old, new });
        Ok(())
    }
}

/// The files `args` add to the project at `root`, whose configuration `file` stays.
fn additions(args: &InitArgs, root: PathBuf, file: &'static str) -> Result<Plan> {
    let path = root.join(file);
    let config = heki_env::HekiConfig::load_from_file(&path, &root)?;
    let has_baseline = config.baseline.is_some();
    let baseline = (config.baseline).map(|file| canonical_allowing_missing(&root.join(file)));
    let mut plan = Plan {
        root,
        file,
        owned: iter::once(path.clone())
            .chain(baseline.and_then(Result::ok))
            .collect(),
        kept: vec![(path, "stays as it is")],
        ..Plan::default()
    };
    plan.add_files(args, has_baseline)?;
    Ok(plan)
}

/// The answers, the analysis, and the files to write, in the order of the questions; every file
/// that would be replaced is checked here. A configuration that is there stays when
/// `keeps_configuration` ([`additions`]).
fn plan(args: &InitArgs, keeps_configuration: bool) -> Result<Plan> {
    let root = find_root(Path::new("."), &std::env::current_dir()?);
    let asker = Asker::new(args, &root);
    let pyproject = PyProject::read(&root)?;
    let mut existing = configurations(&root);
    // An empty table, or one of another type, is replaced as well, with the comments in it.
    if !existing.contains(&PYPROJECT) && pyproject.as_ref().is_some_and(PyProject::has_settings) {
        existing.push(PYPROJECT);
    }
    if let Some(first) = existing.first().filter(|_| keeps_configuration) {
        return additions(args, root, first);
    }
    if let Some(first) = existing.first().filter(|_| !args.force) {
        return Err(Problem::new("the project has a heki configuration already")
            .at_file(&shown_path(&root.join(first)))
            .help("pass `--force` to replace it with the one `heki init` writes, or add the keys `heki recommend` lists to it by hand")
            .help("`heki init --ci github` and `heki init --hook claude-code` alone leave it as it is")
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
    // An agent told to finish with `heki check`, or a contract to keep, is worth little when a
    // `# type: ignore` or a `# noqa` passes it.
    let asked_to_deny = args.agents_md
        || !args.skill.is_empty()
        || args.hook.is_some()
        || matches!(
            args.contracts,
            Some(InitContracts::High | InitContracts::All)
        );
    let base = Config {
        layout: ConfigLayout::of(&config_path),
        before: &before,
        target_version,
        baseline: false,
        denies_comments: asked_to_deny,
        excluded: &[],
        proposed: None,
    };
    let baseline_choice = on_off(args.baseline, args.no_baseline);
    // The files that do not parse are found whatever the options say, before any analysis.
    let mut project = load(&root, &config_path, &base.text())?;
    let unparsable = unparsable(&root, &project.errors);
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
    let analyzes = run_recommend || baseline_choice != Some(false);
    // What the baseline and the advice record is what `heki check` finds with the exclusions
    // written: a file left out no longer resolves its module name.
    if analyzes && !excluded.is_empty() {
        let config = Config {
            excluded: &excluded,
            ..base.clone()
        };
        project = load(&root, &config_path, &config.text())?;
    }
    let errors = project.errors.clone();
    let analysis = (analyzes.then(|| Analysis::of(project, run_recommend))).transpose()?;
    let records = baseline_choice != Some(false);
    let mut baseline =
        (analysis.as_ref().filter(|_| records)).and_then(|analysis| new_baseline(&root, analysis));
    let args = &mut args.clone();
    ask_about_files(args, &asker, &root)?;
    let advice = match analysis {
        Some(Analysis {
            found: Found::Discovery(discovery),
            selection,
            ..
        }) => Some(advise(&root, *discovery, selection)?),
        _ => None,
    };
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
    // `heki check` reports with the configuration written, `src` enabled or not. An answer that
    // denies the suppression comments of every tool adds them to those reports. So the baseline
    // is the last question, and says how many reports it records.
    let denies_comments = asked_to_deny || gives_agents(args) || enabled;
    let reports_change =
        proposed.is_some_and(Proposed::changes_reports) || denies_comments != asked_to_deny;
    if reports_change && records {
        let config = Config {
            denies_comments,
            excluded: &excluded,
            proposed,
            ..base.clone()
        };
        let analysis = Analysis::of(load(&root, &config_path, &config.text())?, false)?;
        baseline = new_baseline(&root, &analysis);
    }
    let mut added = Plan {
        root: root.clone(),
        ..Plan::default()
    };
    let unread = unread(&errors);
    if let Some(found) = baseline.take() {
        if unread.is_empty() {
            baseline = recorded(found, baseline_choice, args.force, &asker)?;
        } else {
            let path = shown_path(&found.path);
            (added.problems).push(not_written("baseline", &path, unread.len()));
        }
    }
    added.problems.extend(failure::of_files(unread));
    let owned = baseline.iter().map(|it| &it.path);
    added.owned = iter::once(&config_path).chain(owned).cloned().collect();
    added.add_files(args, baseline.is_some())?;
    let text = Config {
        baseline: baseline.is_some(),
        denies_comments,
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
    added.texts.insert(
        0,
        TextFile {
            path: config_path,
            old,
            new: text,
        },
    );
    Ok(Plan {
        file,
        existing,
        baseline,
        advice,
        enabled,
        scope,
        excluded,
        denies_comments,
        to_repair,
        ..added
    })
}

/// The errors of files that could not be read, which stay reported: only a file that does not
/// parse or decode is a reason to exclude it.
fn unread(errors: &[FileError]) -> Vec<&FileError> {
    errors.iter().filter(|e| !e.kind.is_report()).collect()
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

/// `baseline` when its reports are to be recorded, as `choice` says or the answer to the question.
fn recorded(
    baseline: NewBaseline,
    choice: Option<bool>,
    force: bool,
    asker: &Asker,
) -> Result<Option<NewBaseline>> {
    let wanted = match choice {
        Some(given) => given,
        None => {
            let comments = match baseline.comments {
                0 => String::new(),
                n => format!(", {n} of them suppression comment(s)"),
            };
            asker.ask(
                &format!(
                    "heki check reports {} diagnostic(s) now{comments}: record them in {}, so that only new ones fail?",
                    baseline.reports,
                    shown_text(&baseline.path)
                ),
                true,
                "`--baseline` or `--no-baseline`",
            )?
        }
    };
    if wanted {
        refuse_replacing(&baseline.path, force)?;
    }
    Ok(wanted.then_some(baseline))
}

/// Writes the files of `plan`, or with `--dry-run` prints the text ones as diffs, then the
/// baseline, so that applying the preview gives a project `heki check` accepts.
fn write(plan: &Plan, dry_run: bool, color: ColorChoice) -> Result<()> {
    if dry_run {
        let styles = stdout_styles(color);
        let is_script = |f: &&TextFile| plan.script.as_ref() == Some(&f.path);
        for f in plan.texts.iter().filter(|f| !is_script(f)) {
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
        // Last: Git reads the header of a plain diff after a change of a mode as a part of that.
        if let Some(script) = plan.texts.iter().find(is_script) {
            crate::streams::stdout().write_all(&stop_hook::script_diff(script, &styles))?;
        }
        return Ok(());
    }
    // The baseline goes first: the configuration names it, and `heki check` fails on a named
    // baseline it cannot load.
    if let Some(baseline) = &plan.baseline {
        write_text(&baseline.path, &baseline.text, false)?;
    }
    for f in &plan.texts {
        write_text(&f.path, &f.new, plan.script.as_ref() == Some(&f.path))?;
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
    for (kept, why) in &plan.kept {
        files.push(format!("{} {}", path(kept), styles.code_spans(why)));
    }
    let mut lines = plan.notes.clone();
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
    let (top, _) = workflow::repository(&plan.root);
    lines.extend(codeowners_line(&top, &plan.owned));
    let notes = lines.iter().map(|line| styles.code_spans(line)).collect();
    let recorded = plan.baseline.as_ref().map_or_else(Vec::new, |baseline| {
        recorded_lines(baseline, plan.denies_comments, &verbs, styles)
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
/// would not see them otherwise. The suppression comments, which outnumber the reports of the code
/// in most projects, are only counted. Then the command that shows them.
fn recorded_lines(
    baseline: &NewBaseline,
    denies_comments: bool,
    verbs: &Verbs,
    styles: &Stylesheet,
) -> Vec<String> {
    let mut lines = vec![format!(
        "{} {} {} report(s), which heki check {}{}",
        shown_text(&baseline.path),
        verbs.record,
        baseline.reports,
        verbs.no_longer_shows,
        if baseline.listed.is_empty() { "." } else { ":" }
    )];
    let listed = heki_diagnostics::render(
        &baseline.listed,
        &[],
        heki_diagnostics::OutputFormat::Concise,
        styles,
        &heki_diagnostics::FileLines::default(),
    );
    lines.extend(listed.lines().map(str::to_owned));
    let more = baseline.reports - baseline.comments - baseline.listed.len();
    if more > 0 {
        lines.push(format!("and {more} more."));
    }
    if baseline.comments > 0 {
        let some = !baseline.listed.is_empty();
        let which = match (some, denies_comments) {
            (true, true) => format!("and {} suppression comment(s)", baseline.comments),
            (true, false) => format!(
                "and {} comment(s) that suppress heki rules",
                baseline.comments
            ),
            (false, true) => "All are suppression comments".to_owned(),
            (false, false) => "All are comments that suppress heki rules".to_owned(),
        };
        lines.push(format!("{which}: a new one fails heki check."));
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

fn write_text(path: &Path, text: &str, is_script: bool) -> Result<()> {
    std::fs::create_dir_all(path.parent().unwrap_or(path))
        .and_then(|()| heki_ast::save(path, text.as_bytes(), is_script))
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

/// The options of the run as they were given, so that the commands its help names keep them.
fn given_options(args: &InitArgs) -> Vec<String> {
    let InitArgs {
        // A run that asks a question was given neither.
        yes: _,
        agent: _,
        config,
        recommend,
        no_recommend,
        contracts,
        baseline,
        no_baseline,
        exclude_unparseable,
        skill,
        agents_md,
        ci,
        hook,
        dry_run,
        force,
        color,
    } = args;
    let flag = |name: &str, given: &bool| given.then(|| name.to_owned());
    let mut options = vec![
        config.as_ref().map(|file| format!("--config {file}")),
        flag("--recommend", recommend),
        flag("--no-recommend", no_recommend),
        contracts.map(|which| format!("--contracts {}", value_name(&which))),
        flag("--baseline", baseline),
        flag("--no-baseline", no_baseline),
        flag("--exclude-unparseable", exclude_unparseable),
    ];
    options.extend((skill.iter()).map(|agent| Some(format!("--skill {}", value_name(agent)))));
    options.extend([
        flag("--agents-md", agents_md),
        ci.as_ref().map(|service| format!("--ci {service}")),
        hook.as_ref().map(|agent| format!("--hook {agent}")),
        flag("--dry-run", dry_run),
        flag("--force", force),
        (*color != ColorChoice::Auto).then(|| format!("--color {}", value_name(color))),
    ]);
    options.into_iter().flatten().collect()
}

/// The value of an option as the command line writes it.
fn value_name(value: &impl ValueEnum) -> String {
    let value = value.to_possible_value().expect("no value is skipped");
    value.get_name().to_owned()
}

/// Asks the questions the options leave open: on stderr, the answers read from stdin, or with
/// `--yes` the default answers.
struct Asker {
    yes: bool,
    terminal: bool,
    /// Whether `--skill`, `--agents-md` or `--hook` says how the coding agents are set up.
    agents_given: bool,
    /// `heki init` with the options of the run.
    command: String,
    /// What the first question is preceded by, until it is asked.
    intro: Cell<Option<String>>,
}

impl Asker {
    fn new(args: &InitArgs, root: &Path) -> Self {
        Self {
            yes: args.yes,
            terminal: std::io::stdin().is_terminal() || std::env::var_os(TERMINAL_ENV).is_some(),
            agents_given: gives_agents(args),
            command: [vec!["heki init".to_owned()], given_options(args)]
                .concat()
                .join(" "),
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
                "run `{} --yes` to take the default answers, or answer this question with {options}",
                self.command
            ));
            if !self.agents_given {
                problem = problem.help(format!(
                    "in a coding agent's shell, run `{} --agent claude-code` (`--agent codex` for Codex): the default answers set up no agent",
                    self.command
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
            let unanswered = |why: &str| {
                Problem::new(format!("{why}: nothing was written"))
                    .help("answer each question, or pass `--yes` to take the default answers")
                    .docs(Docs::Init)
            };
            if crate::streams::unseen() {
                return Err(unanswered("the question cannot be shown").into());
            }
            let mut line = String::new();
            if std::io::stdin().lock().read_line(&mut line)? == 0 {
                return Err(unanswered("the input ended before an answer").into());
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
    /// Whether a suppression comment of any tool fails `heki check`, not only heki's own.
    denies_comments: bool,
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
                let above: String = table.above.iter().map(|line| format!("{line}\n")).collect();
                parts.push(commented(&(above + table.toml)));
            }
            let _ = write!(out, "\n{PROPOSED}{}", parts.join("\n"));
        }
        let _ = write!(out, "\n{lint_header}\n");
        if !proposed_lint.is_empty() {
            let _ = write!(out, "{}", commented(&proposed_lint));
        }
        out.push_str(&inline_suppressions(self.denies_comments));
        if !enabled.is_empty() {
            let tables: Vec<&str> = enabled.iter().map(|(table, _)| table.toml).collect();
            let _ = write!(out, "\n{ENABLED}{}", tables.join("\n"));
        }
        out
    }
}

/// Which contract kinds `heki init` emits from `heki recommend`.
#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum ContractScope {
    /// The import walls, the one state field, and commented out the first [`MAX_BLOCKS_SHOWN`]
    /// `effect-boundaries` a person can review ([`MAX_BOUNDARY_SCOPES`]).
    #[default]
    Coarse,
    /// All contract kinds: every ready contract enabled under `--contracts all`, and the first
    /// [`MAX_BLOCKS_SHOWN`] of each kind commented out for the rest.
    All,
}

/// A contract table `heki init` may write.
struct Table<'a> {
    /// The key of its kind.
    kind: &'static str,
    toml: &'a str,
    /// An import wall, the state field, or a short boundary: what [`ContractScope::Coarse`]
    /// writes.
    is_coarse: bool,
    /// Whether it can be enabled: the wall is ready ([`import_walls::ImportWall::is_ready`]), or the
    /// trial kept the contract with high confidence. A boundary never is: heki sees not every call
    /// it is about.
    ready: bool,
    needs_src: bool,
    /// The candidates it stands for.
    candidates: usize,
    /// What the comment above the table says of a wall that is not ready.
    above: Vec<String>,
    /// Whether the team declared it in another tool: every one of those is written.
    is_converted: bool,
}

/// The most scopes of an `effect-boundaries` table [`ContractScope::Coarse`] writes: a longer list
/// is of the modules that happen to keep out of the effect, not of a wall.
const MAX_BOUNDARY_SCOPES: usize = 3;

/// The contract tables of `advice`: the import walls, then the others in the block's order.
fn tables(advice: &Advice) -> Vec<Table<'_>> {
    let walls = advice.report.import_walls.iter().flat_map(|w| &w.walls);
    let walls = walls.map(|wall| Table {
        kind: import_walls::KIND,
        toml: &wall.toml,
        is_coarse: true,
        ready: wall.is_ready(),
        needs_src: wall.needs_src,
        candidates: 1,
        above: wall.held_back(),
        is_converted: wall.form == WallForm::Converted,
    });
    // The block writes the tables of the report's contracts first, in their order.
    let others = advice.report.contracts.iter().zip(&advice.block.contracts);
    let others = others.map(|(contract, table)| {
        let is_boundary = contract.kind == ContractKind::EffectBoundaries;
        let scopes = (contract.entry.get("scopes")).and_then(|scopes| scopes.as_array());
        let is_short = scopes.is_some_and(|scopes| scopes.len() <= MAX_BOUNDARY_SCOPES);
        Table {
            kind: contract.kind.key(),
            toml: &table.toml,
            is_coarse: table.is_wall || is_boundary && is_short,
            ready: table.ready && !is_boundary,
            needs_src: table.needs_src,
            candidates: contract.candidates,
            above: Vec::new(),
            is_converted: false,
        }
    });
    walls.chain(others).collect()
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

    /// Whether `heki check` may report otherwise with the contracts enabled than without them:
    /// they set the source roots the block proposes ([`Self::sets_src`]), or ownership contracts
    /// were tried under those, which the configuration leaves out. An import wall that does not
    /// need them judges the same imports without them.
    fn changes_reports(self) -> bool {
        let ownership = |t: &Table<'_>| t.kind != import_walls::KIND;
        let under_src = proposed_src(self.advice).is_some()
            && enableable(self.advice, self.scope).iter().any(ownership);
        self.sets_src() || self.enabled && under_src
    }

    /// The contract tables written, each with whether it is enabled: the first
    /// [`MAX_BLOCKS_SHOWN`] of each kind of the scope, and every one enabled or converted.
    fn contracts(self) -> Vec<(Table<'a>, bool)> {
        let mut of_kind: BTreeMap<&str, usize> = BTreeMap::new();
        let in_scope = |t: &Table<'_>| self.scope == ContractScope::All || t.is_coarse;
        (tables(self.advice).into_iter().filter(in_scope))
            .filter_map(|table| {
                let enabled = self.enabled && table.ready;
                if table.is_converted {
                    return Some((table, enabled));
                }
                let shown = of_kind.entry(table.kind).or_default();
                *shown += 1;
                (enabled || *shown <= MAX_BLOCKS_SHOWN).then_some((table, enabled))
            })
            .collect()
    }
}

/// The contract tables that can be enabled for `scope`.
fn enableable(advice: &Advice, scope: ContractScope) -> Vec<Table<'_>> {
    let mut ready = tables(advice);
    ready.retain(|t| t.ready && (scope == ContractScope::All || t.is_coarse));
    ready
}

/// How many candidates `heki recommend` found that [`ContractScope::Coarse`] writes no table for.
fn fine_grained_candidates(advice: &Advice) -> usize {
    (tables(advice).iter())
        .filter(|table| !table.is_coarse)
        .map(|table| table.candidates)
        .sum()
}

/// How many of `tables` there are of each kind, in their order: `2 write-owners, 1 call-owners`.
fn by_kind(tables: &[Table<'_>]) -> String {
    let mut counts: Vec<(&str, usize)> = Vec::new();
    for Table { kind, .. } in tables {
        match counts.iter_mut().find(|(k, _)| k == kind) {
            Some((_, n)) => *n += 1,
            None => counts.push((kind, 1)),
        }
    }
    let counts: Vec<String> = (counts.iter())
        .map(|(kind, n)| format!("{n} {kind}"))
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
        .any(|table| table.needs_src);
    proposed_src(advice).filter(|_| needed)
}

/// `toml` with each line commented out.
fn commented(toml: &str) -> String {
    toml.lines()
        .map(|line| format!("{}\n", format!("# {line}").trim_end()))
        .collect()
}

/// The rule selection and the reports of `heki check` on a loaded project.
struct Analysis {
    found: Found,
    selection: RuleSelection,
    diags: Vec<Diagnostic>,
}

/// The analyzed project, with the discovery run the advice goes on from when it is asked for.
enum Found {
    Project(Box<Project>),
    Discovery(Box<Discovery>),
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

impl Analysis {
    /// What `heki check` reports on `project`: the reports of the discovery run that `heki check`
    /// prints when `advises`, else those of its own analysis.
    fn of(mut project: Project, advises: bool) -> Result<Self> {
        let spinner = Spinner::start(format!(
            "Analyzing {}",
            counted(project.files.len(), "file")
        ));
        project.note_left_out();
        let selection = project.env.select(&Selectors::default())?;
        let (found, selection, mut diags) = if advises {
            let discovery = Discovery::discover(project, &selection, None)?;
            let diags = discovery.check_reports(&selection);
            (Found::Discovery(Box::new(discovery)), selection, diags)
        } else {
            let indexed = Indexed::build(project, selection, None, Facts::Check)?;
            let rules = heki_ir::walk::phase("rules");
            let (diags, _) = indexed.diagnose()?;
            drop(rules);
            (
                Found::Project(Box::new(indexed.project)),
                indexed.selection,
                diags,
            )
        };
        drop(spinner);
        let mut analysis = Self {
            found,
            selection,
            diags: Vec::new(),
        };
        add_file_reports(&mut diags, &analysis.project().errors);
        analysis.diags = diags;
        Ok(analysis)
    }

    fn project(&self) -> &Project {
        match &self.found {
            Found::Project(project) => project,
            Found::Discovery(discovery) => discovery.project(),
        }
    }
}

/// A Ratchet baseline of every report, as `heki check --update-baseline` writes a new one. The
/// reports of the files that do not parse or decode are among them.
struct NewBaseline {
    path: PathBuf,
    /// Whether a file is there now, which `--force` replaces.
    replaces: bool,
    text: String,
    entries: usize,
    reports: usize,
    /// How many of the reports are of suppression comments.
    comments: usize,
    /// The first [`LISTED_REPORTS`] of the other reports, those that fail a run at the default
    /// `fail-on` first, each at its path as the summary shows it.
    listed: Vec<Diagnostic>,
}

fn is_comment(d: &Diagnostic) -> bool {
    d.rule_code == INLINE_SUPPRESSION
}

/// The baseline of the reports of `analysis`, `None` without any.
fn new_baseline(root: &Path, analysis: &Analysis) -> Option<NewBaseline> {
    let path = root.join(BASELINE_FILE);
    let (diags, project) = (&analysis.diags, analysis.project());
    if diags.is_empty() {
        return None;
    }
    let key_path = project.baseline_key();
    let written = BaselineVersion::default();
    let counts = baseline_counts(diags, &key_path, written);
    let contracts_of = heki_rules::entry_contracts(&project.env.cfg);
    let contracts = baseline_contracts(diags, &key_path, &contracts_of, written);
    let baseline = RatchetBaseline::from_counts(counts, contracts);
    let mut listed: Vec<&Diagnostic> = diags.iter().filter(|d| !is_comment(d)).collect();
    listed.sort_by_key(|d| !d.fails_run(Severity::Error));
    let listed = (listed.into_iter().take(LISTED_REPORTS))
        .map(|d| Diagnostic {
            path: shown_path(&d.path),
            ..d.clone()
        })
        .collect();
    Some(NewBaseline {
        replaces: path.exists(),
        path,
        text: baseline.to_toml_string(),
        entries: baseline.counts.len(),
        reports: diags.len(),
        comments: diags.iter().filter(|d| is_comment(d)).count(),
        listed,
    })
}

/// Whether the options say how the coding agents are set up.
fn gives_agents(args: &InitArgs) -> bool {
    !args.skill.is_empty() || args.agents_md || args.hook.is_some()
}

/// Puts the answers into `args`: on the workflow in a repository that has `.github`, and on the
/// coding agents when no option says how they are set up.
fn ask_about_files(args: &mut InitArgs, asker: &Asker, root: &Path) -> Result<()> {
    // Only a terminal is asked: options that answered every question before go on doing so.
    let (top, _) = workflow::repository(root);
    let is_open = args.ci.is_none() && asker.terminal && top.join(".github").is_dir();
    let question = "Check pull requests with a workflow (.github/workflows/heki.yml)?";
    if is_open && !top.join(workflow::FILE).exists() && asker.ask(question, false, "`--ci`")? {
        args.ci = Some("github".to_owned());
    }
    if gives_agents(args) {
        return Ok(());
    }
    let options = "`--skill` and `--agents-md`";
    if !asker.ask(
        "Set up coding agents (the Agent Skill, AGENTS.md)?",
        false,
        options,
    )? {
        return Ok(());
    }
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
            args.skill.push(agent);
        }
    }
    let files: Vec<&str> = (instruction_files(root)?.into_iter())
        .map(|(name, _)| name)
        .collect();
    let question = match files.as_slice() {
        [] => format!("Create {AGENTS_MD} with a heki section?"),
        files => format!("Add a heki section to {}?", files.join(" and ")),
    };
    args.agents_md = asker.ask(&question, !files.is_empty(), options)?;
    let question =
        "Run heki check when Claude Code ends its turn (a Stop hook in .claude/settings.json)?";
    if args.skill.contains(&SkillAgent::ClaudeCode) && asker.ask(question, true, "`--hook`")? {
        args.hook = Some("claude-code".to_owned());
    }
    Ok(())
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

/// The instruction files with the heki section, into `plan`; a file that has it already is
/// left as it is unless `force`. Without such files, a new `AGENTS.md`.
fn add_sections(plan: &mut Plan, force: bool) -> Result<()> {
    let why_kept = "has the heki section already (`--force` writes it again)";
    let found = instruction_files(&plan.root)?;
    let files: Vec<(&str, Option<String>)> = if found.is_empty() {
        vec![(AGENTS_MD, None)]
    } else {
        found
            .into_iter()
            .map(|(name, text)| (name, Some(text)))
            .collect()
    };
    for (name, old) in files {
        let path = plan.root.join(name);
        let shown = shown_path(&path);
        let text = old.as_deref().unwrap_or_default();
        match with_section(text, force, &shown)? {
            Some(new) if new != text => plan.texts.push(TextFile { path, old, new }),
            _ => plan.kept.push((path, why_kept)),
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

/// `heki recommend` on the project `discovery` analyzed, as it runs with the configuration
/// `heki init` writes.
fn advise(root: &Path, discovery: Discovery, current: RuleSelection) -> Result<Advice> {
    let paths = [root.to_path_buf()];
    let project = discovery.project();
    let errors = shown_errors(&project.errors);
    let surroundings = Surroundings::read(project, &shown_text)?;
    for line in surroundings.left_to_other_tools() {
        eprintln!("{line}");
    }
    let spinner = Spinner::start(format!(
        "Analyzing {} for heki recommend",
        counted(project.files.len(), "file")
    ));
    recommend(Request {
        discovery,
        root: shown_dir(root),
        current,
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
        tries_unseen: false,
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
             (`heki recommend --all` shows the evidence of each) and remove the `#` of those you keep."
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
    let high = args.contracts == Some(InitContracts::High);
    let walls = advice.report.import_walls.iter();
    if let Some(none) = walls.clone().find_map(ImportWalls::none_and_docs) {
        let done = if high { "enabled" } else { "proposed" };
        lines.push(format!("No wall is {done}: {none}"));
    } else if high && ready.is_empty() {
        lines.push("No wall is enabled: the code keeps none heki recommend found.".to_owned());
    }
    for wall in walls
        .clone()
        .flat_map(|w| &w.walls)
        .filter(|w| w.form != WallForm::Converted && !w.crossings.is_empty())
    {
        lines.extend(wall.keeping());
    }
    let converted = walls.clone();
    lines.extend(converted.flat_map(|w| w.converted_lines(shown_config, proposed.enabled)));
    let rejected = walls.flat_map(|w| &w.rejected);
    lines.extend(rejected.map(|wall| format!("heki recommend rejected a wall: {wall}")));
    if proposed.scope == ContractScope::Coarse && fine_grained > 0 {
        if has_baseline && proposed_src(advice).is_some() && !proposed.sets_src() {
            lines.push(format!(
                "heki recommend found {fine_grained} fine-grained contract candidate(s) before \
                 writing {BASELINE_FILE}: run `heki recommend --all` to inspect them (if \
                 {BASELINE_FILE} blocks the proposed `src`, comment out the `baseline` line in \
                 {shown_config} temporarily to inspect; enabling `src` may require reconciling \
                 {BASELINE_FILE})."
            ));
        } else {
            lines.push(format!(
                "heki recommend found {fine_grained} fine-grained contract candidate(s): run \
                 `heki recommend --all` to inspect them."
            ));
        }
    }
    if let Some(by_path) = &advice.report.blind_spots.imports_by_path {
        lines.push(format!("{}.", by_path.line("")));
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

/// The hint which of the files `owned` should have an owner: those no line of the code owners file
/// at `top` gives one by their path or by a folder they are in. A pattern may cover one it names.
fn codeowners_line(top: &Path, owned: &[PathBuf]) -> Option<String> {
    let mut places = CODEOWNERS.iter().map(|name| top.join(name));
    let there = places.find(|path| path.is_file());
    let text: String = there.iter().flat_map(std::fs::read_to_string).collect();
    // The last line on a file decides, also one that names no owner.
    let has_owner = |file: &&Path| {
        let mut lines = text.lines().rev().map(str::split_whitespace);
        lines.find_map(|mut words| {
            let pattern = words.next()?;
            // A bare name is a file or a folder at any depth.
            let is_on_it = file.starts_with(pattern.trim_start_matches('/'))
                || file.iter().any(|at| at == pattern.trim_end_matches('/'));
            is_on_it.then(|| words.next().is_some_and(|owner| !owner.starts_with('#')))
        }) == Some(true)
    };
    let files = owned.iter().filter_map(|file| file.strip_prefix(top).ok());
    let files = files.filter(|file| !has_owner(file)).map(path_text);
    let files: Vec<String> = files.collect();
    let place = shown_text(&there.unwrap_or_else(|| top.join(CODEOWNERS[0])));
    (!files.is_empty()).then(|| format!("Files that should have an owner in {place}, so that a maintainer reviews every change: {}", files.join(", ")))
}
