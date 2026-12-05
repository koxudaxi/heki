//! The Python environment library types are read from: `--python`, `--discover-python` and
//! `--no-discover-python` over `[tool.heki.library-types]`, and `heki library-types show`.

use crate::check::warn_each;
use crate::{EnvironmentArgs, LibraryTypesShowArgs, OutputFormat};
use anyhow::Result;
use heki_diagnostics::{Cell, Stylesheet};
use heki_effect::library_types::view::{Stopped, stopped};
use heki_env::environment::{self, Choices, Environment, Selection, Step};
use heki_kb::EffectiveEcosystemKb;
use heki_rules::project::{FileError, Project, ProjectEnv, ProjectOptions};
use std::path::Path;
use std::process::ExitCode;

impl EnvironmentArgs {
    /// What the command line chose, for [`ProjectOptions::python`].
    pub(crate) fn choices(&self) -> Choices<'_> {
        Choices {
            python: self.python.as_deref(),
            discover: crate::on_off(self.discover_python, self.no_discover_python),
        }
    }
}

/// Prints the warnings of the environment the project `env` took, in `format`.
pub(crate) fn warn<C>(env: &ProjectEnv<C>, format: OutputFormat) {
    warn_each(format, env.python.warnings());
}

/// `heki library-types show`: the environment taken and the step that chose it, the directories
/// modules are found in, the `.pyi` declarations they hold, and, for each file among PATHS,
/// whether it takes the environment.
pub(crate) fn show(args: &LibraryTypesShowArgs) -> Result<ExitCode> {
    let project = Project::read(&ProjectOptions {
        paths: &args.paths,
        config: args.config.as_deref(),
        python: args.environment.choices(),
        ..ProjectOptions::default()
    })?;
    warn(&project.env, OutputFormat::Full);
    let styles = crate::color::stdout_styles(args.color.color);
    let mut out = String::new();
    match &project.env.python {
        Selection::Off { .. } => {
            let title =
                "No environment: the project reads no library types from a Python environment.";
            out.push_str(&format!("{}\n", styles.heading(title)));
            out.push_str(
                "Set `python` or `discover-python = true` in `[tool.heki.library-types]`, or pass \
                 `--discover-python`.\n",
            );
        }
        Selection::Missing { notes } => {
            out.push_str(&format!("{}\n", styles.heading("No environment found.")));
            let steps: Vec<String> = (environment::DISCOVERY.iter().enumerate())
                .map(|(i, step)| format!("{} {step}", styles.number(format_args!("{}.", i + 1))))
                .collect();
            section(&mut out, &styles, "Tried, in order", steps);
            section(&mut out, &styles, "Notes", notes.clone());
        }
        Selection::Found(found) => {
            let kb = ProjectEnv::catalog(&project.env.root, &project.env.cfg)?;
            describe(&mut out, &styles, found, &kb, &args.paths)?;
        }
    }
    print!("{out}");
    Ok(ExitCode::SUCCESS)
}

/// A section of the output, after a blank line: its title in bold, then `lines` indented;
/// nothing without lines.
fn section(out: &mut String, styles: &Stylesheet, title: &str, lines: Vec<String>) {
    if lines.is_empty() {
        return;
    }
    out.push_str(&format!("\n{}\n", styles.heading(title)));
    for line in lines {
        out.push_str(&format!("  {line}\n"));
    }
}

fn describe(
    out: &mut String,
    styles: &Stylesheet,
    env: &Environment,
    kb: &EffectiveEcosystemKb,
    paths: &[std::path::PathBuf],
) -> Result<()> {
    let kind = if env.virtual_env {
        "virtual environment"
    } else {
        "prefix"
    };
    let version = (env.version.as_deref()).map_or(String::new(), |v| format!(", Python {v}"));
    out.push_str(&format!(
        "{} {} ({kind}{version})\n",
        styles.heading("Environment:"),
        styles.path_text(env.dir.display())
    ));
    out.push_str(&format!("{} {}\n", styles.heading("Chosen by:"), env.step));
    let roots = (env.roots.iter())
        .map(|root| match &root.pth {
            Some(pth) => format!(
                "{} {}",
                root.path.display(),
                styles.dim(format_args!("(from {})", pth.display()))
            ),
            None => root.path.display().to_string(),
        })
        .collect();
    section(out, styles, "Module roots, in search order", roots);
    let rows: Vec<Vec<(Cell, String)>> = (environment::declarations(&env.roots).iter())
        .map(|d| {
            let kind = match (d.stub_package, d.path.is_file()) {
                (true, _) => "stub package",
                (false, true) => "module",
                (false, false) => "package",
            };
            let standing = standing(kb, &d.name).map_or(String::new(), |s| format!(", {s}"));
            vec![
                (Cell::Plain, d.name.clone()),
                (Cell::Plain, d.path.display().to_string()),
                (Cell::Dim, format!("{kind}{standing}")),
            ]
        })
        .collect();
    section(
        out,
        styles,
        "Declarations (.pyi), by top-level name",
        styles.rows(&rows),
    );
    section(out, styles, "Notes", env.notes.clone());
    let files: Vec<String> = (paths.iter().filter(|p| p.is_file()))
        .map(|path| file_line(styles, env, path))
        .collect::<Result<_>>()?;
    if !files.is_empty() {
        out.push('\n');
        for line in files {
            out.push_str(&line);
        }
    }
    Ok(())
}

/// What becomes of the declarations of the top-level name `name`: the standard library and the
/// namespaces heki's catalog registers are never read from an environment, also through their
/// stub packages, and the declarations of a namespace heki bundles stubs for replace them.
fn standing(kb: &EffectiveEcosystemKb, name: &str) -> Option<String> {
    if let Some(stop) = stopped(kb, name) {
        let why = match stop {
            Stopped::Stdlib => "stopped: a standard-library name",
            Stopped::Catalog => "stopped: registered in heki's catalog",
        };
        return Some(why.to_owned());
    }
    let bundled = (kb.stubs().bundled().iter()).find(|source| source.namespace == name)?;
    Some(format!(
        "replaces the bundled stubs of {}",
        bundled.distribution
    ))
}

/// The line for a file among PATHS. The file is decoded as heki decodes every source (PEP 263),
/// and one that cannot be read or decoded is an error: no text would say it has no metadata.
fn file_line(styles: &Stylesheet, env: &Environment, path: &Path) -> Result<String> {
    let source = heki_ast::read_source(path).map_err(|e| FileError::unreadable(path, &e))?;
    let shown = styles.path_text(path.display());
    Ok(if env.takes(&source) {
        format!("{shown}: takes this environment\n")
    } else {
        debug_assert_eq!(env.step, Step::ProjectVenv);
        format!(
            "{shown}: has inline script metadata (`# /// script`), so the project's `.venv` is not its \
             environment\n"
        )
    })
}
