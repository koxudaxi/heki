//! The Python environment library types are read from: `--python`, `--discover-python` and
//! `--no-discover-python` over `[tool.heki.library-types]`, and `heki library-types show`.

use crate::check::warn_each;
use crate::{EnvironmentArgs, LibraryTypesShowArgs, OutputFormat};
use anyhow::{Result, anyhow};
use heki_env::environment::{self, Choices, Environment, Process, Selection, Step};
use heki_rules::project::{Project, ProjectEnv, ProjectOptions};
use std::path::Path;
use std::process::ExitCode;

impl EnvironmentArgs {
    fn choices(&self) -> Choices<'_> {
        Choices {
            python: self.python.as_deref(),
            discover: crate::on_off(self.discover_python, self.no_discover_python),
        }
    }
}

/// The environment of the project `env` with the options `args`; a path `--python` or `python`
/// gives that is no environment is an error.
fn select<C>(env: &ProjectEnv<C>, args: &EnvironmentArgs) -> Result<Selection> {
    environment::select(
        &env.root,
        &env.cfg.library_types,
        args.choices(),
        &Process::current(),
    )
    .map_err(|e| anyhow!("the Python environment of `[tool.heki.library-types]`: {e}"))
}

/// The environment a run of the project `env` takes, with the warnings of its selection printed
/// in `format`.
pub(crate) fn for_run<C>(
    env: &ProjectEnv<C>,
    args: &EnvironmentArgs,
    format: OutputFormat,
) -> Result<Selection> {
    let selection = select(env, args)?;
    warn_each(format, selection.warnings());
    Ok(selection)
}

/// `heki library-types show`: the environment taken and the step that chose it, the directories
/// modules are found in, the `.pyi` declarations they hold, and, for each file among PATHS,
/// whether it takes the environment.
pub(crate) fn show(args: &LibraryTypesShowArgs) -> Result<ExitCode> {
    let project = Project::read(&ProjectOptions {
        paths: &args.paths,
        config: args.config.as_deref(),
        ..ProjectOptions::default()
    })?;
    let selection = for_run(&project.env, &args.environment, OutputFormat::Full)?;
    let mut out = String::new();
    match &selection {
        Selection::Off { .. } => out.push_str(
            "No environment: the project reads no library types from a Python environment. Set \
             `python` or `discover-python = true` in `[tool.heki.library-types]`, or pass \
             `--discover-python`.\n",
        ),
        Selection::Missing { notes } => {
            out.push_str("No environment found. Tried, in order:\n");
            for step in environment::DISCOVERY {
                out.push_str(&format!("  {step}\n"));
            }
            notes_section(&mut out, notes);
        }
        Selection::Found(found) => describe(&mut out, found, &args.paths),
    }
    print!("{out}");
    Ok(ExitCode::SUCCESS)
}

fn describe(out: &mut String, env: &Environment, paths: &[std::path::PathBuf]) {
    let kind = if env.virtual_env {
        "virtual environment"
    } else {
        "prefix"
    };
    let version = (env.version.as_deref()).map_or(String::new(), |v| format!(", Python {v}"));
    out.push_str(&format!(
        "Environment: {} ({kind}{version})\n",
        env.dir.display()
    ));
    out.push_str(&format!("Chosen by: {}\n", env.step));
    out.push_str("Module roots, in search order:\n");
    for root in &env.roots {
        match &root.pth {
            Some(pth) => out.push_str(&format!(
                "  {} (from {})\n",
                root.path.display(),
                pth.display()
            )),
            None => out.push_str(&format!("  {}\n", root.path.display())),
        }
    }
    let found = environment::declarations(&env.roots);
    if !found.is_empty() {
        out.push_str("Declarations (.pyi), by top-level name:\n");
        for d in &found {
            let kind = match (d.stub_package, d.path.is_file()) {
                (true, _) => "stub package",
                (false, true) => "module",
                (false, false) => "package",
            };
            out.push_str(&format!("  {}: {} ({kind})\n", d.name, d.path.display()));
        }
    }
    notes_section(out, &env.notes);
    for path in paths.iter().filter(|p| p.is_file()) {
        out.push_str(&file_line(env, path));
    }
}

fn notes_section(out: &mut String, notes: &[String]) {
    if !notes.is_empty() {
        out.push_str("Notes:\n");
        for note in notes {
            out.push_str(&format!("  {note}\n"));
        }
    }
}

fn file_line(env: &Environment, path: &Path) -> String {
    let source = std::fs::read_to_string(path).unwrap_or_default();
    if env.takes(&source) {
        format!("{}: takes this environment\n", path.display())
    } else {
        debug_assert_eq!(env.step, Step::ProjectVenv);
        format!(
            "{}: has inline script metadata (`# /// script`), so the project's `.venv` is not its \
             environment\n",
            path.display()
        )
    }
}
