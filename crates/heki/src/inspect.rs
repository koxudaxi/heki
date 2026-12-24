//! `heki inspect <SYMBOL> [PATHS]...`: the report of one function, from the analysis `heki
//! check` runs for the same configuration and selection. With `-` for the symbol, the symbols
//! are read from standard input, one per line, and every function they name is reported on from
//! that one analysis, as an array. A file that does not parse or decode is named on stderr by its
//! `invalid-syntax` report, and the functions of the other files are inspected as without it.
//! Exit codes: 0 inspected, 2 when a symbol names no single function (a function of a file that
//! does not parse among them) or a file could not be read (the reports are still printed).

use crate::check::{
    baseline_path, judges_allowances, load_and_index, selectors, shown_errors, shown_text,
    warn_files_not_analyzed,
};
use crate::color::stdout_styles;
use crate::{InspectArgs, OutputFormat, ReportFormat};
use anyhow::{Context, Result};
use heki_diagnostics::{Diagnostic, path_text};
use heki_effect::{FixtureCallers, FuncKey, ProjectDecls, ProjectIndex};
use heki_env::{Docs, Problem};
use heki_rules::allowance_uses::AllowanceUses;
use heki_rules::contract_view::{Judged, contracts_report, render_contracts_text};
use heki_rules::import_view::{ImportsFailure, imports_report, render_imports_text};
use heki_rules::inspect::facts::file_facts;
use heki_rules::inspect::reaching_tests::{TestsReport, render_tests_text, tests_report};
use heki_rules::inspect::{
    Functions, GlobMatches, InspectInputs, InspectQuery, InspectReport, Inspector, MAX_CALLERS,
    MAX_CANDIDATES, Resolution, Symbol, render_text, resolve_line,
};
use heki_rules::project::{
    CommandPaths, Facts, FileError, Indexed, ParsedFile, canonical, rel_posix, unread_module,
};
use rustc_hash::{FxHashMap, FxHashSet};
use schemars::JsonSchema;
use serde::Serialize;
use std::cell::OnceCell;
use std::fs::File;
use std::io::{BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// The symbol that reads the symbols from standard input.
const FROM_STDIN: &str = "-";

/// Why the symbol names no single function, as the JSON error object says it.
struct Failure {
    kind: &'static str,
    message: String,
    /// The functions to choose from (`candidates`, `suggestions`, `methods`, `functions`).
    listed: Option<(&'static str, Vec<FuncKey>)>,
}

impl Failure {
    /// The failure as the command line reports it, with what to do about it.
    fn problem(&self) -> Problem {
        let problem = Problem::new(self.message.clone()).docs(Docs::Inspect);
        let names = || {
            self.listed
                .iter()
                .flat_map(|(_, keys)| keys)
                .map(FuncKey::fqn)
                .collect()
        };
        match self.kind {
            "invalid" => problem.help(SYMBOL_FORMS),
            "invalid_syntax" => problem.help(
                "fix the file as its `invalid-syntax` report says: heki inspects its functions once it parses",
            ),
            "outside_project" => problem.help(
                "name a Python file `heki check` checks, relative to the working directory, or pass its directory as a path",
            ),
            "unknown" => problem
                .did_you_mean(names())
                .help(SYMBOL_FORMS)
                .help("`heki inspect` takes a function of the checked files: add their directory to the paths if it is elsewhere"),
            _ => problem.help("inspect one of the functions listed below by its full name"),
        }
    }
}

const SYMBOL_FORMS: &str = "name a function as `module.function`, `module.Class.method`, `module:Class.method`, `path.py::NAME`, or `path.py:LINE`";

/// The functions a symbol names, each with how the text named it, or why it names none.
type Outcome = std::result::Result<Vec<(FuncKey, Option<&'static str>)>, Failure>;

/// One element of the JSON output: a report, or the error object of a symbol.
#[derive(Serialize, JsonSchema)]
#[serde(untagged)]
pub(crate) enum Entry {
    Report(Box<InspectReport>),
    Error(Box<InspectError>),
}

impl InspectArgs {
    /// The symbol, which every mode but `--project` requires.
    fn symbol(&self) -> &str {
        self.symbol
            .as_deref()
            .expect("clap requires a symbol without --project")
    }

    /// The paths to analyze: with `--project` or `--contracts`, the symbol is the first.
    pub(crate) fn analyzed(&self) -> CommandPaths {
        let symbol = self
            .symbol
            .iter()
            .filter(|_| self.project || self.contracts || self.walk.is_some())
            .map(PathBuf::from);
        let mut paths: Vec<PathBuf> = symbol.chain(self.paths.iter().cloned()).collect();
        if paths.is_empty() {
            paths.push(PathBuf::from("."));
        }
        CommandPaths::of(&paths)
    }

    fn json(&self) -> bool {
        self.output_format == Some(ReportFormat::Json)
    }
}

pub(crate) fn run(args: &InspectArgs) -> Result<ExitCode> {
    crate::check::recording_steps(args.walk_steps.as_deref(), || {
        if args.project {
            run_project(args)
        } else if args.contracts {
            run_contracts(args)
        } else if let Some(name) = &args.walk {
            run_walk(args, name)
        } else if args.imports {
            run_imports(args)
        } else {
            run_function(args)
        }
    })
}

/// `--project`: the facts of every scope of the project as JSON Lines
/// ([`heki_rules::inspect::facts`]), written file by file, each file's IR dropped once its
/// records are out. Exit codes as for a function: 2 when a file could not be read or parsed
/// (the records of the others are still written).
fn run_project(args: &InspectArgs) -> Result<ExitCode> {
    if args.output_format == Some(ReportFormat::Text) {
        let problem = Problem::new("`--project` writes JSON Lines, not text")
            .docs(Docs::InspectProject)
            .help("leave `--output-format` out, or give `json`");
        return Err(problem.into());
    }
    let paths = args.analyzed();
    let format = OutputFormat::Full;
    let mut indexed = load_and_index(
        &paths.analyzed,
        &args.analysis,
        &selectors(&args.analysis),
        format,
        None,
        Facts::Project,
    )?;
    warn_files_not_analyzed(&paths, &indexed.project, format);
    let problems = crate::failure::of_unanalyzed(&indexed.project.errors);
    // A file heki could not analyze has no records: a project test must not take the records
    // of the others for the whole project's.
    let code = if indexed.project.errors.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(2)
    };
    let mut out: Box<dyn Write> = match &args.output {
        Some(path) => {
            let file = File::create(path).map_err(|e| crate::failure::unwritable(path, &e))?;
            Box::new(BufWriter::new(file))
        }
        None => Box::new(BufWriter::new(std::io::stdout().lock())),
    };
    for file in std::mem::take(&mut indexed.project.files) {
        for record in file_facts(&indexed.index, &file.unit()) {
            serde_json::to_writer(&mut out, &record)?;
            out.write_all(b"\n")?;
        }
    }
    out.flush()?;
    crate::check::finish(format, &problems, code)
}

/// `--contracts`: the contracts of the configuration, from one analysis as `heki check` runs it,
/// which judges the allowances of every contract whose rule runs when it covers the whole
/// project ([`heki_rules::contract_view`]). Exit codes as for a function: 2 when a file could not
/// be read (the report is still printed).
fn run_contracts(args: &InspectArgs) -> Result<ExitCode> {
    let format = OutputFormat::Full;
    let paths = args.analyzed();
    let mut indexed = load_and_index(
        &paths.analyzed,
        &args.analysis,
        &selectors(&args.analysis),
        format,
        None,
        Facts::Contracts,
    )?;
    warn_files_not_analyzed(&paths, &indexed.project, format);
    let problems = crate::failure::of_unanalyzed(&indexed.project.errors);
    let project = &indexed.project;
    let env = &project.env;
    let whole_project = judges_allowances(project, format)?;
    // Only a run over the whole project judges which entries allowed an access, as `heki check`
    // judges `unused-allowances`, and it judges them all; only such a run counts the places each
    // contract checked.
    indexed.allowance_uses =
        whole_project.then(|| AllowanceUses::of_every_contract(&env.cfg, &indexed.selection));
    let sites = whole_project
        .then(|| indexed.contract_sites())
        .transpose()?;
    let env = &indexed.project.env;
    let judges_unmatched = whole_project || env.cfg.lint.unmatched_contract_entries.is_some();
    let unmatched = judges_unmatched
        .then(|| {
            let (index, decls) = (&indexed.index, &indexed.decls);
            heki_rules::unmatched_entries(env, index, decls, &indexed.selection)
        })
        .transpose()?;
    let baseline = match baseline_path(&args.analysis, env) {
        Some(path) => Some((shown_text(&path), heki_rules::load_baseline(&path)?)),
        None => None,
    };
    let judged = Judged {
        uses: indexed.allowance_uses.as_ref(),
        sites: sites.as_ref(),
        unmatched: unmatched.as_deref(),
        whole_project,
        baseline: baseline.as_ref().map(|(path, b)| (path.clone(), b)),
        config_file: (env.config_file.as_deref()).map(|f| rel_posix(f, &env.root)),
    };
    let decls = (&indexed.index, &*indexed.decls);
    let report = contracts_report(env, decls, &indexed.selection, &judged)?;
    if args.json() {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        print!(
            "{}",
            render_contracts_text(&report, &stdout_styles(args.color.color))
        );
    }
    if whole_project {
        for left in indexed.uncounted_importers()? {
            let left = left.message();
            log!(
                format,
                "warning: incomplete counts: in a run that counts places, {left}"
            );
        }
    }
    let unjudged = (report.contracts.iter())
        .filter(|c| whole_project && c.counts.allowing > 0 && c.counts.allow_nothing.is_none())
        .count();
    if unjudged > 0 {
        log!(
            format,
            "note: `unused-allowances` judged no entry of {unjudged} contract(s), whose rule does not run (`select`, `ignore`, `--select`, `--ignore`)"
        );
    }
    if let Some((path, b)) = &baseline
        && report.total.counts.baseline_sites.is_none()
    {
        log!(
            format,
            "note: `{path}` has version {}, whose entries name no contract: `heki baseline upgrade` rewrites it as version {}, which counts the baseline sites of each contract",
            b.version.number(),
            heki_diagnostics::BaselineVersion::default().number()
        );
    }
    crate::check::finish(format, &problems, ExitCode::SUCCESS)
}

/// One place `heki inspect --walk` lists, with the line of the code reaching it.
struct WalkPlace {
    /// The keys from the document's root, `*` for any key or item.
    place: String,
    /// The file, relative to the project root, and the line.
    at: String,
}

/// One filter `heki inspect --walk` lists: the place it tests, the test as the home writes it,
/// and the line of the home making it.
struct WalkFilter {
    place: WalkPlace,
    test: String,
}

/// What `heki inspect --walk` prints.
struct WalkListing {
    contract: String,
    home: Vec<String>,
    /// What the home's walk reaches is not known: heki compares nothing.
    open: bool,
    /// The places the contract compares, each with the line of the home that reaches it.
    places: Vec<WalkPlace>,
    /// The filters it compares.
    filters: Vec<WalkFilter>,
    mirrors: Vec<WalkMirror>,
}

struct WalkMirror {
    function: String,
    /// What the mirror reads is not known: heki reports nothing for it.
    open: bool,
    /// The places it does not read, each with the line of the home that reaches it.
    missing: Vec<WalkPlace>,
    /// The filters it does not apply.
    unfiltered: Vec<WalkFilter>,
}

/// `--walk NAME`: the places a `walk-mirrors` contract compares and those each mirror misses,
/// from one analysis as `heki check` runs it. Exit codes: 2 when no contract has the name, or a
/// file could not be read (the listing is still printed).
fn run_walk(args: &InspectArgs, name: &str) -> Result<ExitCode> {
    let format = OutputFormat::Full;
    let paths = args.analyzed();
    let indexed = load_and_index(
        &paths.analyzed,
        &args.analysis,
        &selectors(&args.analysis),
        format,
        None,
        Facts::Check,
    )?;
    warn_files_not_analyzed(&paths, &indexed.project, format);
    let problems = crate::failure::of_unanalyzed(&indexed.project.errors);
    let config = &indexed.project.env.cfg;
    let Some(compared) = heki_rules::walk_comparison(config, &indexed.index, &indexed.decls, name)
    else {
        let names: Vec<String> = (config.walk_mirrors.iter())
            .map(|r| format!("`{}`", r.name))
            .collect();
        let problem = Problem::new(format!("no `walk-mirrors` contract is named `{name}`"))
            .docs(Docs::InspectWalk)
            .help(match names.as_slice() {
                [] => "the configuration declares no `walk-mirrors` contract".to_owned(),
                names => format!("the contracts are named {}", names.join(", ")),
            });
        return Err(problem.into());
    };
    let compared = compared?;
    let files = Files::new(&indexed);
    // Each file's lines are indexed once: a contract may list thousands of places in one file.
    let mut lines: FxHashMap<&Path, heki_ast::LineIndex> = FxHashMap::default();
    let mut place = |place: &[heki_effect::walks::Step], site: &heki_effect::walks::WalkSite| {
        let file = files.of(&site.func);
        let at = file.map(|f| {
            let index = (lines.entry(f.path.as_path()))
                .or_insert_with(|| heki_ast::LineIndex::from_source(&f.source));
            format!("{}:{}", f.rel, index.line(site.span.start))
        });
        WalkPlace {
            place: heki_effect::walks::place_text(place),
            at: at.unwrap_or_default(),
        }
    };
    // A test as the source writes it, on one line.
    let test_text = |site: &heki_effect::walks::WalkSite| {
        let source = files.of(&site.func).map(|f| f.source.as_str());
        let text = source.and_then(|s| s.get(site.span.start as usize..site.span.end as usize));
        text.unwrap_or_default()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    };

    let listing = WalkListing {
        contract: name.to_owned(),
        home: compared.home.iter().map(FuncKey::fqn).collect(),
        open: compared.open,
        places: (compared.places.iter()).map(|(p, s)| place(p, s)).collect(),
        filters: (compared.filters.iter())
            .map(|((p, _), s)| WalkFilter {
                test: test_text(s),
                place: place(p, s),
            })
            .collect(),
        mirrors: (compared.mirrors.iter())
            .map(|m| WalkMirror {
                function: m.func.fqn(),
                open: m.open,
                missing: (m.missing.iter())
                    .map(|missing| place(&missing.place, &missing.home_at))
                    .collect(),
                unfiltered: (m.unfiltered.iter())
                    .map(|u| WalkFilter {
                        test: test_text(&u.home_at),
                        place: place(&u.tested, &u.home_at),
                    })
                    .collect(),
            })
            .collect(),
    };
    print!("{}", walk_text(&listing));
    crate::check::finish(format, &problems, ExitCode::SUCCESS)
}

/// The text of `heki inspect --walk`.
fn walk_text(listing: &WalkListing) -> String {
    use std::fmt::Write as _;
    let mut out = String::new();
    let home = match listing.home.as_slice() {
        [] => "names no function".to_owned(),
        homes => format!("home `{}`", homes.join("`, `")),
    };
    _ = writeln!(out, "walk-mirrors `{}`: {home}", listing.contract);
    if listing.open {
        _ = writeln!(
            out,
            "  the home's walk reaches code heki does not follow to the end: nothing is compared"
        );
    }
    _ = writeln!(out, "{} place(s) compared:", listing.places.len());
    let width = (listing.places.iter())
        .map(|p| p.place.len())
        .max()
        .unwrap_or(0);
    for p in &listing.places {
        _ = writeln!(out, "  {:width$}  {}", p.place, p.at);
    }
    if !listing.filters.is_empty() {
        _ = writeln!(out, "{} filter(s) compared:", listing.filters.len());
        filter_lines(&mut out, &listing.filters);
    }
    for m in &listing.mirrors {
        let state = if m.open {
            "reads code heki does not follow to the end: nothing is reported".to_owned()
        } else if m.unfiltered.is_empty() {
            format!("{} place(s) not read", m.missing.len())
        } else {
            format!(
                "{} place(s) not read, {} filter(s) not applied",
                m.missing.len(),
                m.unfiltered.len()
            )
        };
        _ = writeln!(out, "mirror `{}`: {state}", m.function);
        let width = (m.missing.iter()).map(|p| p.place.len()).max().unwrap_or(0);
        for p in &m.missing {
            _ = writeln!(out, "  {:width$}  {}", p.place, p.at);
        }
        filter_lines(&mut out, &m.unfiltered);
    }
    out
}

/// The lines of `filters`, their places and tests aligned.
fn filter_lines(out: &mut String, filters: &[WalkFilter]) {
    use std::fmt::Write as _;
    let width = (filters.iter())
        .map(|f| f.place.place.len())
        .max()
        .unwrap_or(0);
    let tests = (filters.iter()).map(|f| f.test.len()).max().unwrap_or(0);
    for f in filters {
        _ = writeln!(
            out,
            "  {:width$}  {:tests$}  {}",
            f.place.place, f.test, f.place.at
        );
    }
}

/// `--imports`: the import facts of the modules the symbol names, the module of a file that does
/// not parse among them (its imports unknown). Exit codes as for a function: 2 when it names no
/// module of the project, or a file could not be read.
fn run_imports(args: &InspectArgs) -> Result<ExitCode> {
    let json = args.json();
    let paths = args.analyzed();
    let indexed = load_and_index(
        &paths.analyzed,
        &args.analysis,
        &selectors(&args.analysis),
        OutputFormat::Full,
        None,
        Facts::Imports,
    )?;
    warn_files_not_analyzed(&paths, &indexed.project, OutputFormat::Full);
    let errors = shown_errors(&indexed.project.errors);
    let problems = crate::failure::of_unanalyzed(&indexed.project.errors);
    let report = match imports_report(&indexed, args.symbol()) {
        Ok(report) => report,
        Err(failure) => {
            let kind = match failure {
                ImportsFailure::Invalid(_) => "invalid",
                ImportsFailure::Unknown(_) => "unknown",
            };
            let failure = Failure {
                kind,
                message: failure.to_string(),
                listed: None,
            };
            if json {
                let error = error_object(args.symbol(), &failure, &[], &errors);
                println!("{}", serde_json::to_string_pretty(&error)?);
            }
            print_failure(&failure, &[]);
            return crate::check::finish(OutputFormat::Full, &problems, ExitCode::from(2));
        }
    };
    if json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        print!(
            "{}",
            render_imports_text(&report, &stdout_styles(args.color.color))
        );
    }
    crate::check::finish(OutputFormat::Full, &problems, ExitCode::SUCCESS)
}

fn run_function(args: &InspectArgs) -> Result<ExitCode> {
    let each = args.symbol() == FROM_STDIN;
    let queries = if each {
        symbols_from_stdin()?
    } else {
        vec![args.symbol().to_owned()]
    };
    let symbols: Vec<_> = queries.iter().map(|q| Symbol::parse(q)).collect();
    // A symbol that does not parse names nothing to analyze the project for.
    let indexed = symbols
        .iter()
        .any(std::result::Result::is_ok)
        .then(|| {
            let format = OutputFormat::Full;
            let paths = args.analyzed();
            let indexed = load_and_index(
                &paths.analyzed,
                &args.analysis,
                &selectors(&args.analysis),
                format,
                None,
                Facts::Inspect,
            )?;
            warn_files_not_analyzed(&paths, &indexed.project, format);
            Ok::<_, anyhow::Error>(indexed)
        })
        .transpose()?;
    let (errors, problems) = indexed.as_ref().map_or_else(Default::default, |i| {
        let errors = &i.project.errors;
        (shown_errors(errors), crate::failure::of_unanalyzed(errors))
    });
    let decls = indexed.as_ref().map(|i| i.index.project_decls());
    let files = indexed.as_ref().map(Files::new);
    let functions = indexed
        .as_ref()
        .zip(decls.as_ref())
        .map(|(i, decls)| Functions::new(&i.index, decls));
    let globs = if each {
        GlobMatches::Each
    } else {
        GlobMatches::One
    };
    let outcomes: Vec<Outcome> = queries
        .iter()
        .zip(symbols)
        .map(|(query, symbol)| {
            let symbol = symbol.map_err(|e| Failure {
                kind: "invalid",
                message: e.to_string(),
                listed: None,
            })?;
            let analyzed = files.as_ref().zip(functions.as_ref());
            let (files, functions) =
                analyzed.expect("the project is analyzed when a symbol parses");
            named(query, resolve(files, functions, &symbol, globs)?)
        })
        .collect();
    let asked: Vec<Asked<'_>> = queries
        .iter()
        .zip(&outcomes)
        .filter_map(|(query, outcome)| Some((query, outcome.as_ref().ok()?)))
        .flat_map(|(query, keys)| {
            keys.iter()
                .map(move |(key, from)| (query.as_str(), key, *from))
        })
        .collect();
    let reports = match (&indexed, &decls, &files) {
        (Some(indexed), Some(decls), Some(files)) if !asked.is_empty() && args.tests => {
            build_tests(indexed, decls, files, &asked)
        }
        (Some(indexed), Some(decls), Some(files)) if !asked.is_empty() => {
            (build(args, indexed, decls, files, &asked, &errors)?.into_iter())
                .map(|r| Shown::Function(Box::new(r)))
                .collect()
        }
        _ => Vec::new(),
    };
    let failed = print(
        args,
        each,
        &queries,
        &outcomes,
        reports,
        files.as_ref(),
        &errors,
    );
    let code = if failed? {
        ExitCode::from(2)
    } else {
        ExitCode::SUCCESS
    };
    crate::check::finish(OutputFormat::Full, &problems, code)
}

/// Print the report on each function the symbols name, in their order, and why each symbol
/// that names no single function does not: the JSON object (an array of them for `-`), or a
/// text section per function and the failures on stderr. Whether a symbol failed.
fn print(
    args: &InspectArgs,
    each: bool,
    queries: &[String],
    outcomes: &[Outcome],
    reports: Vec<Shown>,
    files: Option<&Files<'_>>,
    errors: &[String],
) -> Result<bool> {
    let json = args.json();
    let mut reports = reports.into_iter();
    let mut entries = Vec::new();
    let mut tests = Vec::new();
    let mut sections = false;
    let mut failed = false;
    let styles = stdout_styles(args.color.color);
    for (query, outcome) in queries.iter().zip(outcomes) {
        match outcome {
            Ok(keys) => {
                for report in reports.by_ref().take(keys.len()) {
                    if !json && std::mem::replace(&mut sections, true) {
                        println!();
                    }
                    match report {
                        Shown::Function(report) if json => entries.push(Entry::Report(report)),
                        Shown::Function(report) => print!("{}", render_text(&report, &styles)),
                        Shown::Tests(report) if json => tests.push(TestsEntry::Tests(report)),
                        Shown::Tests(report) => print!("{}", render_tests_text(&report, &styles)),
                    }
                }
            }
            Err(failure) => {
                failed = true;
                let listed = listed(files, failure);
                if json {
                    let error = Box::new(error_object(query, failure, &listed, errors));
                    match args.tests {
                        true => tests.push(TestsEntry::Error(error)),
                        false => entries.push(Entry::Error(error)),
                    }
                }
                print_failure(failure, &listed);
            }
        }
    }
    if json {
        let out = match (args.tests, each) {
            (true, true) => serde_json::to_string_pretty(&tests)?,
            (true, false) => serde_json::to_string_pretty(&tests[0])?,
            (false, true) => serde_json::to_string_pretty(&entries)?,
            (false, false) => serde_json::to_string_pretty(&entries[0])?,
        };
        println!("{out}");
    }
    Ok(failed)
}

/// A report on a function [`print`] shows: what `heki inspect` reports, or with `--tests` the
/// tests that reach it.
enum Shown {
    Function(Box<InspectReport>),
    Tests(Box<TestsReport>),
}

/// One element of the JSON output of `--tests`: the tests reaching a function, or the error
/// object of a symbol.
#[derive(Serialize)]
#[serde(untagged)]
enum TestsEntry {
    Tests(Box<TestsReport>),
    Error(Box<InspectError>),
}

/// `--tests`: the tests pytest collects that reach each function `asked` names, from the test
/// files of the project ([`heki_rules::inspect::reaching_tests`]).
fn build_tests(
    indexed: &Indexed,
    decls: &ProjectDecls,
    files: &Files<'_>,
    asked: &[Asked<'_>],
) -> Vec<Shown> {
    let index = &indexed.index;
    let env = &indexed.project.env;
    let inputs = files.files.iter().map(ParsedFile::input);
    let fixtures = FixtureCallers::new(decls, &env.kb, inputs);
    let rel_of = |p: &Path| files.at(p).map_or_else(|| path_text(p), |f| f.rel.clone());
    let by_path = &files.by_path;
    let text_of = |p: &Path| by_path.get(p).map(|f| f.source.clone());
    let texts = heki_rules::RunTexts::new(&text_of);
    (asked.iter())
        .map(|(_, key, _)| {
            let report = tests_report(index, &fixtures, key, &rel_of, &texts);
            Shown::Tests(Box::new(report))
        })
        .collect()
}

/// The symbols on standard input, one per line, blank lines left out.
fn symbols_from_stdin() -> Result<Vec<String>> {
    let mut text = String::new();
    std::io::stdin()
        .read_to_string(&mut text)
        .context("could not read the symbols from standard input")?;
    Ok(text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_owned)
        .collect())
}

/// The files of the project by path, and by canonical path once a symbol names a file.
struct Files<'p> {
    index: &'p ProjectIndex,
    files: &'p [ParsedFile],
    by_path: FxHashMap<&'p Path, &'p ParsedFile>,
    by_canonical: OnceCell<FxHashMap<PathBuf, &'p ParsedFile>>,
    /// The files that do not parse, decode or read, each with the module it would define.
    failed: Vec<(&'p FileError, String)>,
}

impl<'p> Files<'p> {
    fn new(indexed: &'p Indexed) -> Self {
        let project = &indexed.project;
        let files = &project.files;
        let (root, layout) = (&project.env.root, &project.env.layout);
        let failed = (project.errors.iter())
            .map(|e| (e, unread_module(&e.path, root, layout).module_name))
            .collect();
        Self {
            index: &indexed.index,
            files,
            by_path: files.iter().map(|f| (f.path.as_path(), f)).collect(),
            by_canonical: OnceCell::new(),
            failed,
        }
    }

    /// Why `path`, a file `heki check` would check, names no file of the project: it does not
    /// parse, or it is not one.
    fn not_named(&self, path: &Path) -> Failure {
        let wanted = canonical(path).ok();
        let is_wanted = |e: &FileError| canonical(&e.path).ok().is_some_and(|p| Some(p) == wanted);
        (self.failed.iter())
            .find(|(e, _)| e.kind.is_report() && is_wanted(e))
            .map_or_else(|| outside(path), |(e, _)| in_unparsed(e))
    }

    /// The file that does not parse or decode that `name`, a dotted name of no function of the
    /// project, is in: the module of that file is the longest module the name starts with. A
    /// module that cannot be read owns its names too, so none of them is a name of the package
    /// above it: `None`, and the read error fails the run.
    fn unparsed_of(&self, name: &str) -> Option<&'p FileError> {
        let length = |module: &str| {
            let rest = name.strip_prefix(module)?;
            (rest.is_empty() || rest.starts_with('.')).then_some(module.len())
        };
        let parsed = self
            .files
            .iter()
            .filter_map(|f| length(&f.module_name))
            .max();
        let (_, owner) = (self.failed.iter())
            .filter_map(|(e, module)| Some((length(module)?, *e)))
            .filter(|(len, _)| parsed.is_none_or(|p| *len > p))
            .max_by_key(|(len, _)| *len)?;
        owner.kind.is_report().then_some(owner)
    }

    /// The file of the project `path` names (as given, relative to the working directory).
    fn named(&self, path: &Path) -> Option<&'p ParsedFile> {
        let wanted = canonical(path).ok()?;
        let by_canonical = self.by_canonical.get_or_init(|| {
            let mut out = FxHashMap::default();
            for f in self.files {
                if let Ok(p) = canonical(&f.path) {
                    out.entry(p).or_insert(f);
                }
            }
            out
        });
        by_canonical.get(&wanted).copied()
    }

    /// The file of the project at `path`.
    fn at(&self, path: &Path) -> Option<&'p ParsedFile> {
        self.by_path.get(path).copied()
    }

    /// The file that defines `key`.
    fn of(&self, key: &FuncKey) -> Option<&'p ParsedFile> {
        self.at(self.index.file_of(key)?)
    }
}

/// A symbol in a file that does not parse or decode: heki sees none of its functions. The
/// file's `invalid-syntax` report says why.
fn in_unparsed(error: &FileError) -> Failure {
    let path = path_text(&crate::check::shown_path(&error.path));
    Failure {
        kind: "invalid_syntax",
        message: format!("`{path}` does not parse: heki sees none of its functions"),
        listed: None,
    }
}

fn outside(path: &Path) -> Failure {
    Failure {
        kind: "outside_project",
        message: format!(
            "`{}` is not a Python file of the project (outside it, excluded, or not found)",
            path_text(path)
        ),
        listed: None,
    }
}

fn resolve(
    files: &Files<'_>,
    functions: &Functions<'_>,
    symbol: &Symbol,
    globs: GlobMatches,
) -> std::result::Result<Resolution, Failure> {
    Ok(match symbol {
        // The module of a file that does not parse is known by its name alone: it owns the names
        // under it, so a name that matches no function, or only the end of other names, is its.
        Symbol::Name(text) => {
            let found = functions.resolve_name(text, None, globs);
            let owned = matches!(found, Resolution::Unknown(_) | Resolution::Module(..))
                || found.is_suffix_match();
            let owner = owned.then(|| files.unparsed_of(text)).flatten();
            owner.map_or(Ok(found), |e| Err(in_unparsed(e)))?
        }
        Symbol::InFile { path, name } => {
            let file = files.named(path).ok_or_else(|| files.not_named(path))?;
            functions.resolve_name(name, Some(&file.module_name), globs)
        }
        Symbol::Line { path, line } => {
            let file = files.named(path).ok_or_else(|| files.not_named(path))?;
            Resolution::Function {
                key: resolve_line(&file.unit(), *line),
                from: Some("line"),
            }
        }
    })
}

/// The functions `query` names, or why it names no single function.
fn named(query: &str, resolution: Resolution) -> Outcome {
    Err(match resolution {
        Resolution::Function { key, from } => return Ok(vec![(key, from)]),
        Resolution::Functions { keys, from } => {
            return Ok(keys.into_iter().map(|k| (k, Some(from))).collect());
        }
        Resolution::Ambiguous { keys, .. } => Failure {
            kind: "ambiguous",
            message: format!("ambiguous symbol `{query}`: {} functions match", keys.len()),
            listed: Some(("candidates", keys)),
        },
        Resolution::Class(class, methods) => Failure {
            kind: "class",
            message: format!("`{class}` is a class: inspect one of its methods"),
            listed: Some(("methods", methods)),
        },
        Resolution::Module(module, functions) => Failure {
            kind: "module",
            message: format!("`{module}` is a module: inspect one of its functions"),
            listed: Some(("functions", functions)),
        },
        Resolution::Unknown(suggestions) => Failure {
            kind: "unknown",
            message: format!("no function of the project is named `{query}`"),
            listed: Some(("suggestions", suggestions)),
        },
    })
}

/// The functions a failure lists, as many as it shows.
fn listed(files: Option<&Files<'_>>, failure: &Failure) -> Vec<Candidate> {
    failure
        .listed
        .iter()
        .flat_map(|(_, keys)| keys.iter().take(MAX_CANDIDATES))
        .map(|k| candidate(files, k))
        .collect()
}

/// The object `heki inspect --output-format json` prints for a symbol that names no single
/// function (an array of reports and these objects for `-`).
#[derive(Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub(crate) struct InspectError {
    // The fields of a JSON object are written in alphabetical order, as they always were.
    /// Why the symbol names no function.
    error: ErrorBody,
    /// The symbol, as it was given.
    query: String,
    /// The version of this object: 1.
    #[schemars(extend("const" = 1))]
    version: u32,
}

/// What a symbol that names no single function got instead.
#[derive(Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
struct ErrorBody {
    /// With `kind` `ambiguous`: the functions the symbol may name.
    #[serde(skip_serializing_if = "Option::is_none")]
    candidates: Option<Vec<Candidate>>,
    /// The page of the documentation that explains it.
    docs: Option<heki_env::Docs>,
    /// With `kind` `unknown` or `invalid_syntax`: the files heki could not analyze.
    #[serde(skip_serializing_if = "Option::is_none")]
    errors: Option<Vec<String>>,
    /// With `kind` `module`: the top-level functions of the module.
    #[serde(skip_serializing_if = "Option::is_none")]
    functions: Option<Vec<Candidate>>,
    /// What to do about it, one step per entry.
    help: Vec<String>,
    /// `invalid` (the symbol does not parse), `outside_project` (it names a file heki did not
    /// check), `invalid_syntax` (it names a function or module of a file that does not parse or
    /// decode), `unknown`, `ambiguous`, `class`, or `module`.
    #[schemars(extend("enum" = ["invalid", "outside_project", "invalid_syntax", "unknown", "ambiguous", "class", "module"]))]
    kind: &'static str,
    /// What is wrong with the symbol.
    message: String,
    /// With `kind` `class`: the methods of the class.
    #[serde(skip_serializing_if = "Option::is_none")]
    methods: Option<Vec<Candidate>>,
    /// With `kind` `unknown`: the functions with similar names.
    #[serde(skip_serializing_if = "Option::is_none")]
    suggestions: Option<Vec<Candidate>>,
    /// Whether the list the failure carries is cut short.
    #[serde(skip_serializing_if = "Option::is_none")]
    truncated: Option<bool>,
}

/// The JSON object of a symbol that names no single function.
fn error_object(
    query: &str,
    failure: &Failure,
    listed: &[Candidate],
    errors: &[String],
) -> InspectError {
    let problem = failure.problem();
    let mut error = ErrorBody {
        candidates: None,
        docs: problem.docs,
        errors: matches!(failure.kind, "unknown" | "invalid_syntax").then(|| errors.to_vec()),
        functions: None,
        help: problem.help,
        kind: failure.kind,
        message: failure.message.clone(),
        methods: None,
        suggestions: None,
        truncated: None,
    };
    if let Some((name, keys)) = &failure.listed {
        let list = Some(listed.to_vec());
        match *name {
            "candidates" => error.candidates = list,
            "functions" => error.functions = list,
            "methods" => error.methods = list,
            _ => error.suggestions = list,
        }
        error.truncated = Some(keys.len() > MAX_CANDIDATES);
    }
    InspectError {
        error,
        query: query.to_owned(),
        version: heki_rules::inspect::INSPECT_VERSION,
    }
}

/// Print why a symbol names no single function, and the functions to choose from.
fn print_failure(failure: &Failure, listed: &[Candidate]) {
    crate::failure::print(OutputFormat::Full, &failure.problem());
    for c in listed {
        eprintln!(
            "  {}  {}:{}",
            c.fqn,
            c.path.as_deref().unwrap_or_default(),
            c.line
                .map_or_else(|| "null".to_owned(), |line| line.to_string())
        );
    }
}

/// A function to choose from: its name, where it is defined, and its kind.
#[derive(Clone, Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
struct Candidate {
    /// The fully qualified name.
    fqn: String,
    /// The kind of function: `method` (the name has a class) or `function`.
    #[schemars(extend("enum" = ["method", "function"]))]
    kind: &'static str,
    /// The line of its definition; none when heki could not find it.
    line: Option<u32>,
    /// The file, relative to the project root; none when no file of the project defines it.
    path: Option<String>,
}

fn candidate(files: Option<&Files<'_>>, key: &FuncKey) -> Candidate {
    let file = files.and_then(|files| files.of(key));
    let line = file.and_then(|f| {
        let lines = heki_ast::LineIndex::from_source(&f.source);
        f.ir.functions
            .iter()
            .find(|g| heki_effect::func_qualname(g) == key.qualname)
            .map(|g| lines.line(g.span.start))
    });
    let kind = if key.qualname.contains('.') {
        "method"
    } else {
        "function"
    };
    Candidate {
        fqn: key.fqn(),
        kind,
        line,
        path: file.map(|f| f.rel.clone()),
    }
}

/// A function to report on: the text naming it, the function, and how the text named it.
type Asked<'q> = (&'q str, &'q FuncKey, Option<&'static str>);

/// The reports on the functions `asked`, from one diagnosis of their files (and with
/// `--callers`, of their callers' files) with their baseline status, and one compilation of the
/// contracts.
fn build<'p>(
    args: &InspectArgs,
    indexed: &'p Indexed,
    decls: &ProjectDecls,
    files: &Files<'p>,
    asked: &[Asked<'_>],
    errors: &[String],
) -> Result<Vec<InspectReport>> {
    let index = &indexed.index;
    let env = &indexed.project.env;
    let depth = if args.callers {
        usize::from(args.depth)
    } else {
        1
    };
    let mut checked: Vec<&ParsedFile> = Vec::new();
    let mut seen: FxHashSet<&Path> = FxHashSet::default();
    let mut add = |f: &'p ParsedFile| {
        if seen.insert(f.path.as_path()) {
            checked.push(f);
        }
    };
    let mut calls = index.calls_by_caller();
    let inputs = files.files.iter().map(ParsedFile::input);
    let fixtures = FixtureCallers::new(decls, &env.kb, inputs);
    for (_, key, _) in asked {
        files.of(key).into_iter().for_each(&mut add);
        if args.callers {
            let found = index.callers_within(&mut calls, key, depth, MAX_CALLERS, Some(&fixtures));
            found
                .sites
                .iter()
                .filter_map(|c| files.at(c.path))
                .for_each(&mut add);
        }
    }
    let units: Vec<_> = checked.iter().map(|f| f.unit()).collect();
    let (diags, _) = indexed.diagnose_units(&units, false)?;
    let reports = with_baseline(args, indexed, diags)?;
    let (cfg, kb, soundness) = (&env.cfg, &env.kb, &env.soundness_kb);
    let contracts =
        heki_rules::contract_roles(cfg, kb, soundness, index, decls, &indexed.selection)?;
    let rel_of = |p: &Path| files.at(p).map_or_else(|| path_text(p), |f| f.rel.clone());
    let by_path = &files.by_path;
    let text_of = |p: &Path| by_path.get(p).map(|f| f.source.clone());
    let texts = heki_rules::RunTexts::new(&text_of);
    let root = canonical(&env.root).unwrap_or_else(|_| env.root.clone());
    let inputs = InspectInputs {
        index,
        decls,
        kb: &env.kb,
        soundness: Some(&env.soundness_kb),
        root: &root,
        ownership: heki_rules::declares_ownership(&env.cfg),
        units: &units,
        rel_of: &rel_of,
        texts: &texts,
        reports,
        contracts: &contracts,
        errors: errors.to_vec(),
        fixtures: Some(&fixtures),
    };
    let inspector = Inspector::new(&inputs);
    Ok(asked
        .iter()
        .map(|(text, key, from)| {
            let query = InspectQuery {
                text,
                resolved_from: *from,
                callers: args.callers,
                depth,
            };
            inspector.report(key, &query)
        })
        .collect())
}

/// Each diagnostic with its status in the baseline `heki check` uses (`None` without one): a
/// report the baseline allows, or a regression.
fn with_baseline(
    args: &InspectArgs,
    indexed: &Indexed,
    diags: Vec<Diagnostic>,
) -> Result<Vec<(Diagnostic, Option<&'static str>)>> {
    let Some(path) = baseline_path(&args.analysis, &indexed.project.env) else {
        return Ok(diags.into_iter().map(|d| (d, None)).collect());
    };
    let baseline = heki_rules::load_baseline(&path)?;
    let regressed = baseline.regressed(&diags, &indexed.project.baseline_key());
    Ok(diags
        .into_iter()
        .zip(regressed)
        .map(|(d, regressed)| {
            let status = if regressed { "regression" } else { "allowed" };
            (d, Some(status))
        })
        .collect())
}
