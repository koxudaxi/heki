//! `heki inspect --imports MODULE`: the import facts of the project modules a name or glob
//! names, from the analysis `heki check` runs: each import site with when it runs and
//! what it loads, and what loading the module loads while it loads.

use crate::DottedPattern;
use crate::project::{Indexed, ParsedFile, rel_posix};
use heki_effect::ProjectDecls;
use heki_effect::code_kind::{CodeKind, code_kind};
use heki_effect::imports::{ImportForm, ImportGraph, ImportSite, ModuleRef, Spelling, Target};
use heki_ir::walk::Answer;
use rustc_hash::FxHashMap;
use schemars::JsonSchema;
use serde::Serialize;
use std::fmt::Write as _;
use std::path::Path;

/// The version of the JSON object of `heki inspect --imports --output-format json`.
pub const IMPORTS_VERSION: u32 = 1;

/// The object of `heki inspect --imports --output-format json`.
#[derive(Debug, Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct ImportsReport {
    /// The version of this object: 1.
    #[schemars(extend("const" = 1))]
    pub version: u32,
    /// The module name or glob the report was asked about.
    pub query: String,
    /// The project modules the query names, one report each.
    pub modules: Vec<ModuleReport>,
}

/// One project module.
#[derive(Debug, Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct ModuleReport {
    /// The dotted name of the module.
    pub module: String,
    /// The file, relative to the project root, with forward slashes.
    pub path: String,
    /// `package`, `package_test`, `development`, or `open` ([`CodeKind`]).
    #[schemars(with = "String", extend("enum" = ["package", "package_test", "development", "open"]))]
    pub kind: CodeKind,
    /// `None`: heki has no import facts of the module (a typing stub, whose imports never
    /// run, or a file it could not read).
    pub imports: Option<Vec<SiteReport>>,
    /// What loading the module loads while it loads, at least ([`ImportGraph::loads`]);
    /// `None` when the walks ran out of budget.
    pub loads: Option<Loads>,
}

/// One import site.
#[derive(Debug, Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct SiteReport {
    /// The line of the import.
    pub line: u32,
    /// The byte column of the import.
    pub column: u32,
    /// `import`, `from`, `star`, `by_name`, or `maybe_by_name`.
    #[schemars(extend("enum" = ["import", "from", "star", "by_name", "maybe_by_name"]))]
    pub form: &'static str,
    /// The name a `from` import takes from its module.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The function the site is in (`<module>`: the module body and its class bodies).
    pub function: String,
    /// How the site names its modules: `absolute`, `relative` to its own module (`from . import
    /// b`, `importlib.import_module(".b", __package__)`), or `mixed` (a by-name import given
    /// both kinds of names); `None` when heki cannot name them.
    #[schemars(extend("enum" = ["absolute", "relative", "mixed", null]))]
    pub spelling: Option<&'static str>,
    /// `body`, `lazy`, `function`, `type-checking`; `None` when heki cannot tell.
    #[schemars(extend("enum" = ["body", "lazy", "function", "type-checking", null]))]
    pub timing: Option<&'static str>,
    /// A handler takes a failure of the import: a missing module or any import error.
    pub guarded: bool,
    /// The import runs whenever its function does: no condition guards it.
    pub unconditional: bool,
    /// The module the site certainly loads.
    pub target: Option<String>,
    /// `project`, `stdlib`, or `third-party`, of `target`.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(extend("enum" = ["project", "stdlib", "third-party"]))]
    pub group: Option<&'static str>,
    /// Other modules the site may load instead or as well: the submodule of a `from` import
    /// heki cannot decide, each module a by-name import may name (`pkg.plugins.*` for the
    /// modules under a package).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub may_load: Vec<String>,
    /// The module the site names that the project does not have below its package, or, empty,
    /// a relative import climbing past its top-level package.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub missing: Option<String>,
}

/// What loading a module loads while it loads.
#[derive(Debug, Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct Loads {
    /// The project modules.
    pub project: Vec<String>,
    /// The modules outside the project.
    pub external: Vec<String>,
}

/// Why the query names no module.
#[derive(Debug)]
pub enum ImportsFailure {
    Invalid(String),
    Unknown(String),
}

impl std::fmt::Display for ImportsFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Invalid(message) => f.write_str(message),
            Self::Unknown(query) => write!(f, "no module of the project is named `{query}`"),
        }
    }
}

/// The report on the modules `query` (a module name or a glob over module names) names.
pub fn imports_report(indexed: &Indexed, query: &str) -> Result<ImportsReport, ImportsFailure> {
    let pattern = DottedPattern::new(query, "inspect --imports")
        .map_err(|e| ImportsFailure::Invalid(e.to_string()))?;
    let index = &indexed.index;
    let decls: ProjectDecls = index.project_decls();
    let graph = ImportGraph::build(index.files.values(), &decls);
    let env = &indexed.project.env;
    let by_path: FxHashMap<&Path, &ParsedFile> = (indexed.project.files.iter())
        .map(|f| (f.path.as_path(), f))
        .collect();
    let mut wanted: Vec<(&heki_effect::FileSummary, u32)> = (index.files.values())
        .filter(|f| pattern.matches_whole(&f.module_name))
        .filter_map(|f| Some((f, graph.module(&f.module_name)?)))
        .collect();
    if wanted.is_empty() {
        return Err(ImportsFailure::Unknown(query.to_owned()));
    }
    // A module several files define is reported once, from the file that defines it.
    wanted.sort_by(|a, b| {
        let precedence = heki_effect::module_precedence;
        (a.1, precedence(&b.0.path)).cmp(&(b.1, precedence(&a.0.path)))
    });
    wanted.dedup_by_key(|(_, id)| *id);
    let budget = graph.budget("import_graph");
    let import_time = graph.import_time(&budget);
    let modules = wanted
        .into_iter()
        .map(|(file, id)| {
            let parsed = by_path.get(file.path.as_path());
            let rel = parsed.map_or_else(|| rel_posix(&file.path, &env.root), |p| p.rel.clone());
            let lines = parsed.map(|p| heki_ast::LineIndex::from_source(&p.source));
            let imports = graph.sites(id).zip(lines.as_ref()).map(|(sites, lines)| {
                (sites.iter())
                    .map(|(site, target)| site_report(&graph, lines, site, target))
                    .collect()
            });
            let project = graph.loaded_while_loading(&budget, id);
            let external = import_time.externals(&graph, id);
            let loads = match project.zip(external) {
                Answer::Known((project, external)) => Some(Loads {
                    project: (project.into_iter())
                        .filter(|m| matches!(m, ModuleRef::Project(_)))
                        .map(|m| graph.name(m).to_owned())
                        .collect(),
                    external: external.into_iter().map(str::to_owned).collect(),
                }),
                Answer::Open => None,
            };
            ModuleReport {
                module: file.module_name.clone(),
                kind: code_kind(&rel, &file.module_name, &env.layout, &env.cfg, &decls),
                path: rel,
                imports,
                loads,
            }
        })
        .collect();
    Ok(ImportsReport {
        version: IMPORTS_VERSION,
        query: query.to_owned(),
        modules,
    })
}

fn site_report(
    graph: &ImportGraph<'_>,
    lines: &heki_ast::LineIndex,
    site: &ImportSite,
    target: &Target,
) -> SiteReport {
    let (line, column) = lines.line_col(site.span.start);
    let (form, name) = match &site.form {
        ImportForm::Import => ("import", None),
        ImportForm::From(name) => ("from", Some(name.clone())),
        ImportForm::Star => ("star", None),
        ImportForm::ByName => ("by_name", None),
        ImportForm::MaybeByName => ("maybe_by_name", None),
    };
    let certain = target.certain();
    let mut may_load = Vec::new();
    let mut missing = None;
    if !matches!(target, Target::Module(_)) {
        alternatives(graph, target, &mut may_load, &mut missing);
    }
    let group = certain.map(|m| match m {
        ModuleRef::Project(_) => "project",
        ModuleRef::External(_) => {
            let name = graph.name(m);
            if heki_env::is_stdlib_module(name.split('.').next().unwrap_or(name)) {
                "stdlib"
            } else {
                "third-party"
            }
        }
    });
    SiteReport {
        line,
        column,
        form,
        name,
        function: site.qualname.clone(),
        spelling: match (&site.modules, &site.spelling) {
            (Answer::Open, _) => None,
            (_, Spelling::Absolute) => Some("absolute"),
            (_, Spelling::Relative) => Some("relative"),
            (_, Spelling::Mixed(_) | Spelling::Ambiguous(_)) => Some("mixed"),
        },
        timing: match site.timing {
            Answer::Known(t) => Some(t.as_str()),
            Answer::Open => None,
        },
        guarded: site.handled.is_some(),
        unconditional: site.unconditional,
        target: certain.map(|m| graph.name(m).to_owned()),
        group,
        may_load,
        missing,
    }
}

/// What `target` may load besides what it certainly loads, and the module it names that the
/// project does not have.
fn alternatives(
    graph: &ImportGraph<'_>,
    target: &Target,
    may_load: &mut Vec<String>,
    missing: &mut Option<String>,
) {
    match target {
        Target::Module(m) => may_load.push(graph.name(*m).to_owned()),
        Target::PackageOrSubmodule { submodule, .. } => may_load.push(submodule.clone()),
        Target::AnyOf(targets) => {
            for t in targets {
                alternatives(graph, t, may_load, missing);
            }
        }
        Target::Under(head) => may_load.push(format!("{head}*")),
        Target::Missing(m) => *missing = Some(m.clone()),
        Target::Open => {}
    }
}

/// The text form of `report`, in `styles`: per module a header, then its imports and what it
/// loads, the titles in bold.
pub fn render_imports_text(
    report: &ImportsReport,
    styles: &heki_diagnostics::Stylesheet,
) -> String {
    let s = styles;
    let mut out = String::new();
    for (i, m) in report.modules.iter().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        let _ = writeln!(
            out,
            "{} {}",
            s.heading(&m.module),
            s.dim(format_args!("({}, {} code)", m.path, m.kind.as_str()))
        );
        match &m.imports {
            None => {
                let _ = writeln!(
                    out,
                    "  {} unknown (a typing stub, whose imports never run, or a file heki could not read)",
                    s.heading("imports:")
                );
            }
            Some(sites) if sites.is_empty() => {
                let _ = writeln!(out, "  {} none", s.heading("imports:"));
            }
            Some(sites) => {
                let _ = writeln!(out, "  {}", s.heading("imports:"));
                for site in sites {
                    let _ = writeln!(out, "    {}", site_text(s, site));
                }
            }
        }
        match &m.loads {
            None => {
                let _ = writeln!(
                    out,
                    "  {} unknown (past the walks' budget)",
                    s.heading("loads while it loads:")
                );
            }
            Some(loads) => {
                let list = |names: &[String]| {
                    if names.is_empty() {
                        "none".to_owned()
                    } else {
                        names.join(", ")
                    }
                };
                let _ = writeln!(out, "  {}", s.heading("loads while it loads, at least:"));
                let _ = writeln!(out, "    project modules: {}", list(&loads.project));
                let _ = writeln!(out, "    other modules: {}", list(&loads.external));
            }
        }
    }
    out
}

fn site_text(styles: &heki_diagnostics::Stylesheet, s: &SiteReport) -> String {
    let what = match (&s.target, &s.missing) {
        (Some(target), _) => format!("{target} ({})", s.group.unwrap_or_default()),
        (None, Some(missing)) if missing.is_empty() => {
            "nothing: climbs past the top-level package".to_owned()
        }
        (None, Some(missing)) => format!("{missing}, which the project does not have"),
        (None, None) if s.may_load.is_empty() => "unknown".to_owned(),
        (None, None) => "one of the modules below".to_owned(),
    };
    let form = match (&s.name, s.form) {
        (Some(name), _) => format!("from-import of `{name}`"),
        (None, "star") => "star import".to_owned(),
        (None, "by_name") => "import by name".to_owned(),
        (None, _) => "import".to_owned(),
    };
    let mut notes = vec![s.timing.unwrap_or("timing unknown").to_owned()];
    match s.spelling {
        Some("relative") => notes.push("relative".to_owned()),
        Some("mixed") => notes.push("relative and absolute names".to_owned()),
        _ => {}
    }
    if s.function != "<module>" {
        notes.push(format!("in `{}`", s.function));
    }
    if s.guarded {
        notes.push("guarded".to_owned());
    }
    if s.unconditional {
        notes.push("unconditional".to_owned());
    }
    let mut text = format!(
        "{}  {form}: {what}  {}",
        styles.number(format_args!("{}:{}", s.line, s.column)),
        styles.dim(format_args!("[{}]", notes.join(", ")))
    );
    if !s.may_load.is_empty() {
        let _ = write!(text, "\n      may load: {}", s.may_load.join(", "));
    }
    text
}
