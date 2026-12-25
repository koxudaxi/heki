//! Where `heki init` writes, checked for its whole plan before it writes the first file.

use super::{Plan, workflow};
use crate::check::{shown_path, shown_text};
use anyhow::Result;
use heki_env::{Docs, Problem};
use heki_rules::project::{canonical, canonical_allowing_missing};
use std::path::{Path, PathBuf};

/// Refuses `plan` when a file it writes is behind a link out of the project or to nothing, and
/// when a link makes it one file with another it writes or keeps. The workflow is behind no link at
/// all, since GitHub reads what Git records.
pub(super) fn check(plan: &Plan) -> Result<()> {
    let (top, _) = workflow::repository(&plan.root);
    let texts = plan.texts.iter().map(|f| &f.path);
    let written = (texts.chain(plan.baseline.iter().map(|it| &it.path))).chain(&plan.skills);
    let kept = plan.kept.iter().map(|(path, _)| (path, false));
    let mut places: Vec<(PathBuf, &PathBuf)> = Vec::new();
    for (path, is_written) in kept.chain(written.map(|path| (path, true))) {
        let is_workflow = plan.workflow.as_ref() == Some(path);
        let within = if is_workflow { &top } else { &plan.root };
        let stays = |link: &Path| canonical(link).is_ok_and(|to| to.starts_with(within));
        let mut below = path.ancestors().take_while(|at| at != within);
        let link = below.find(|at| at.is_symlink() && (is_workflow || is_written && !stays(at)));
        let place = canonical_allowing_missing(path)?;
        let other = places.iter().find(|(at, other)| {
            // One skill in one place for two agents is the same skill.
            let is_shared = plan.skills.contains(path) && plan.skills.contains(other);
            is_written && !is_shared && (place.starts_with(at) || at.starts_with(&place))
        });
        let (link, to) = match (link, other) {
            (Some(link), _) => (link, canonical(link).or_else(|_| link.read_link())?),
            (None, Some((_, other))) => (path.as_path(), other.to_path_buf()),
            (None, None) => {
                places.push((place, path));
                continue;
            }
        };
        let (link, to) = (shown_text(link), shown_text(&to));
        return Err(Problem::new(format!("`heki init` does not write through a link: {link} leads to {to}"))
            .at_file(&shown_path(path))
            .help("put a file or a folder of its own in place of the link, behind which Git records nothing")
            .docs(Docs::Init)
            .into());
    }
    Ok(())
}
