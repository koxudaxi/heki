//! The workflow `heki init --ci github` writes, the one of "Continuous integration" in
//! `docs/adoption.md`.

use super::Plan;
use anyhow::Result;
use heki_rules::project::{rel_posix, working_tree_top_of};
use std::path::{Path, PathBuf};

pub(super) const FILE: &str = ".github/workflows/heki.yml";

/// The top of the repository, where GitHub reads the workflows, and the folder of the project at
/// `root` in it, which is empty but in a monorepo.
pub(super) fn repository(root: &Path) -> (PathBuf, String) {
    let top = working_tree_top_of(root).unwrap_or_else(|| root.to_path_buf());
    let folder = rel_posix(root, &top);
    (top, folder)
}

/// Adds the workflow to `plan`, with a check of the whole project when that has a baseline.
pub(super) fn add(plan: &mut Plan, force: bool) -> Result<()> {
    let (top, folder) = repository(&plan.root);
    let with = "        with:\n";
    let input = if folder.is_empty() {
        String::new()
    } else {
        // A JSON string is a YAML string too, whatever the folder is called.
        let folder = serde_json::Value::from(folder);
        format!("{with}          working-directory: {folder}\n")
    };
    let uses = concat!("      - uses: koxudaxi/heki@v", env!("CARGO_PKG_VERSION"));
    let steps = if plan.baseline_file.is_some() {
        let with = if input.is_empty() { with } else { &input };
        format!(
            "{uses}   # what the pull request adds\n{input}{uses}   # the whole project, with its baseline\n{with}          since: none\n"
        )
    } else {
        format!("{uses}\n{input}")
    };
    let text = include_str!("../../templates/heki.yml").to_owned() + &steps;
    let path = top.join(FILE);
    plan.workflow = Some(path.clone());
    plan.add_file(path, text, force)
}
