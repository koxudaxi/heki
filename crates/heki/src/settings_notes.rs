//! The warnings of a run on the settings themselves: those it does not read, and those that name
//! nothing.

use crate::OutputFormat;
use heki_env::{HekiConfig, discovery};
use std::path::Path;

/// The warnings on the settings `cfg` of the project at `root`: a configuration at the root that
/// is not read, unless the command line names the file to read (`chosen`), and the `src` entries
/// that name no path.
pub(crate) fn warn(cfg: &HekiConfig, root: &Path, chosen: bool, format: OutputFormat) {
    if !chosen && let Some(unread) = discovery::unread_configurations(root, &cfg.sources.included) {
        log!(format, "warning: {unread}");
    }
    warn_missing_source_roots(cfg, root, format);
}

/// A warning for each `src` entry that names no path under `root`: module names are taken
/// below the source roots, so a misspelled entry silently drops the links between files.
fn warn_missing_source_roots(cfg: &HekiConfig, root: &Path, format: OutputFormat) {
    for (entry, place) in cfg.src.iter().flatten().zip(&cfg.src_places) {
        if !entry.is_empty() && !root.join(entry).exists() {
            log!(
                format,
                "warning: `src` entry `{entry}` (from {}:{}) names no path under the project root",
                place.file,
                place.line
            );
        }
    }
}
