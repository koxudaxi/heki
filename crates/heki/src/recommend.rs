//! `heki recommend [PATHS]...` (experimental): advice on the configuration of a project, from the
//! analysis `heki check` runs on it ([`heki_rules::recommend`]). A file that does not parse or
//! decode is named on stderr by its `invalid-syntax` report, and the advice is on the other files.
//! Exit codes: 0 the report was printed, 2 configuration or I/O errors (the report of the other
//! files is still printed). It changes no file of the project; a run over unchanged files prints
//! the report kept in the cache ([`crate::cache`]).

use crate::cache::{Cache, Command, Keeps, Key, Printed};
use crate::check::{
    ReadBaseline, baseline_path, finish, read, selectors, shown_dir, shown_errors, shown_text,
    warn_files_not_analyzed,
};
use crate::color::stdout_styles;
use crate::progress::{Spinner, counted};
use crate::{
    AnalysisArgs, EnvironmentArgs, OutputFormat, RecommendArgs, RecommendFocus, ReportFormat,
};
use anyhow::Result;
use heki_diagnostics::{RatchetBaseline, Stylesheet, unified_diff};
use heki_rules::SummarySnapshot;
use heki_rules::project::{CommandPaths, Project};
use heki_rules::recommend::{
    Advice, Discovery, Focus, Narrowing, Request, Surroundings, recommend,
};
use heki_rules::selection::RuleSelection;
use std::io::Write;
use std::process::ExitCode;

pub(crate) fn run(args: &RecommendArgs) -> Result<ExitCode> {
    if args.output_format_json_schema {
        let schema = heki_rules::recommend::json_schema();
        println!("{}", serde_json::to_string_pretty(&schema)?);
        return Ok(ExitCode::SUCCESS);
    }
    // Only the text report is colored: a patch tool reads `--diff`, a program the JSON.
    let styles = match (args.diff, args.output_format) {
        (false, ReportFormat::Text) => stdout_styles(args.color),
        _ => Stylesheet::plain(),
    };
    let paths = CommandPaths::of(&args.paths);
    let (mut sources, current, snapshot) = read(
        &paths.analyzed,
        &args.analysis,
        &selectors(&args.analysis),
        OutputFormat::Full,
        None,
    )?;
    warn_files_not_analyzed(&paths, &sources, OutputFormat::Full);
    // The advice runs every rule, whatever the configuration selects.
    let env = &mut sources.env;
    env.cfg.read_uv_lock(&env.root);
    sources.note_left_out();
    let path = baseline_path(&args.analysis, &sources.env);
    let read = path.as_deref().map(ReadBaseline::of).transpose()?;
    let (baseline, digest) = read.map(|read| (read.entries, read.digest)).unzip();
    let surroundings = Surroundings::read(&sources, &shown_text)?;
    for line in surroundings.left_to_other_tools() {
        eprintln!("{line}");
    }
    let cache = Cache::of(&args.cache, &sources.env).map(|cache| {
        let varies = varies(args, &styles, baseline.as_ref(), &surroundings);
        let key = Key::of(
            &sources,
            &current,
            snapshot.as_ref(),
            path.as_deref().map(|path| (digest, path)),
            &Command::Recommend { varies },
            &args.analysis,
            &selectors(&args.analysis),
        );
        (cache, key)
    });
    let cached = (cache.as_ref()).and_then(|(cache, key)| cache.read::<Printed>(key));
    let (printed, problems) = match cached {
        Some(pack) => {
            let printed = pack.restore(&mut sources);
            (printed, crate::failure::of_unanalyzed(&sources.errors))
        }
        None => {
            let project = sources.parse()?;
            let errors = project.errors.clone();
            let environment = project.env.kb.environment.clone();
            let analysis = Analysis {
                project,
                current,
                snapshot,
                baseline,
                surroundings,
            };
            let printed = advise(args, &paths, analysis, &styles)?;
            if let Some((cache, key)) = &cache {
                cache.write(
                    key,
                    &errors,
                    crate::cache::library_reads(environment.as_deref()),
                    (&printed, Keeps::Own(None)),
                    OutputFormat::Full,
                );
            }
            (printed, crate::failure::of_unanalyzed(&errors))
        }
    };
    crate::streams::stdout().write_all(&printed.stdout)?;
    eprint!("{}", printed.stderr);
    finish(OutputFormat::Full, &problems, ExitCode::SUCCESS)
}

/// What the advice is on: the loaded project, and what the run reads besides it.
struct Analysis {
    project: Project,
    current: RuleSelection,
    snapshot: Option<SummarySnapshot>,
    baseline: Option<RatchetBaseline>,
    surroundings: Surroundings,
}

/// The advice on `analysis` as `args` print it.
fn advise(
    args: &RecommendArgs,
    paths: &CommandPaths,
    analysis: Analysis,
    styles: &Stylesheet,
) -> Result<Printed> {
    let Analysis {
        project,
        current,
        snapshot,
        baseline,
        surroundings,
    } = analysis;
    let errors = shown_errors(&project.errors);
    let root = shown_dir(&project.env.root);
    let spinner = Spinner::start(format!(
        "Analyzing {}",
        counted(project.files.len(), "file")
    ));
    let request = Request {
        root,
        discovery: Discovery::discover(project, &current, snapshot)?,
        current,
        baseline,
        paths: &args.paths,
        analyzed_paths: &paths.analyzed,
        check_options: check_options(&args.analysis),
        shown: &shown_text,
        errors,
        all: args.all,
        focus: args.focus.map(|RecommendFocus::Types| Focus::Types),
        tries_unseen: args.all || matches!(args.output_format, ReportFormat::Json),
        diff: args.diff,
        narrowing: Narrowing {
            paths: args.only_path.clone(),
            private_only: args.only_private,
        },
        surroundings,
        phase: &|phase| spinner.phase(phase),
    };
    let Advice {
        report,
        edited,
        text,
        ..
    } = recommend(request)?;
    drop(spinner);
    if args.diff {
        // A patch tool reads stdout: no color, and the summary on stderr.
        let stdout = (edited.iter())
            .flat_map(|f| unified_diff(&f.path, &f.text, &f.edited, &Stylesheet::plain()))
            .collect();
        let (exact, heuristic) = report.suggestions.totals();
        let left_out = match heuristic {
            0 => String::new(),
            n => format!(
                "; the {n} heuristic one(s) are not in it ({} --focus types --all lists them)",
                heki_rules::recommend::recommend_command(&report.analyzed)
            ),
        };
        let narrowed = match report.suggestions.narrowed_out.exact {
            0 => String::new(),
            n => format!("; --only-path and --only-private leave out {n} more"),
        };
        let stderr = format!(
            "The diff holds {exact} exact suggestion group(s) in {} file(s){narrowed}{left_out}.\n",
            edited.len()
        );
        return Ok(Printed { stdout, stderr });
    }
    let stdout = match args.output_format {
        ReportFormat::Json => serde_json::to_string_pretty(&report)? + "\n",
        ReportFormat::Text if styles.is_plain() => report.content,
        ReportFormat::Text => heki_rules::recommend::render_text(&report, text, styles),
    };
    Ok(Printed {
        stdout: stdout.into_bytes(),
        stderr: String::new(),
    })
}

/// What changes the report of `args` besides the analysis of the project: the options, the
/// baseline, and the surroundings.
fn varies(
    args: &RecommendArgs,
    styles: &Stylesheet,
    baseline: Option<&RatchetBaseline>,
    surroundings: &Surroundings,
) -> String {
    // Every option by name: one added to the command decides here whether it changes the report.
    let RecommendArgs {
        paths,
        output_format,
        output_format_json_schema: _,
        all,
        focus,
        diff,
        only_path,
        only_private,
        analysis,
        cache: _,
        // The styles it decides, which the environment and the terminal decide too.
        color: _,
    } = args;
    let only_path: Vec<String> = (only_path.iter())
        .flat_map(|glob| glob.globs().map(|g| g.glob().to_owned()))
        .collect();
    format!(
        "{paths:?}|{output_format:?}|{all}|{focus:?}|{diff}|{only_path:?}|{only_private}|\
         {analysis:?}|{baseline:?}|{surroundings:?}|{}",
        styles.is_plain()
    )
}

/// The glob of `--only-path`, compiled as a configured pattern is.
pub(crate) fn only_path(pattern: &str) -> Result<heki_env::glob::AnyGlob, String> {
    heki_env::glob::AnyGlob::new(pattern).map_err(|e| e.to_string())
}

/// The options of `heki check` that make it analyze and select as this run did, as the words of
/// a command line: what the command naming the counted reports has to carry.
fn check_options(args: &AnalysisArgs) -> Vec<String> {
    // Every option by name: one added to the analysis is one the command has to carry.
    let AnalysisArgs {
        select,
        extend_select,
        ignore,
        modes,
        config,
        target_version,
        baseline,
        snapshot,
        environment:
            EnvironmentArgs {
                python,
                discover_python,
                no_discover_python,
            },
    } = args;
    let mut words = Vec::new();
    let mut option = |name: &str, value: String| {
        words.push(name.to_owned());
        words.push(value);
    };
    for (name, codes) in [
        ("--select", select),
        ("--extend-select", extend_select),
        ("--ignore", ignore),
    ] {
        if !codes.is_empty() {
            option(name, codes.join(","));
        }
    }
    for (name, path) in [
        ("--config", config),
        ("--baseline", baseline),
        ("--snapshot", snapshot),
        ("--python", python),
    ] {
        if let Some(path) = path {
            option(name, path.to_string_lossy().into_owned());
        }
    }
    if let Some(version) = target_version {
        option("--target-version", version.clone());
    }
    words.extend(modes.words());
    for (given, name) in [
        (*discover_python, "--discover-python"),
        (*no_discover_python, "--no-discover-python"),
    ] {
        words.extend(given.then(|| name.to_owned()));
    }
    words
}
