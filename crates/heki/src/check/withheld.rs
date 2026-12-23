//! The reports a run withholds beside those it shows.

use super::{RunBaseline, Touched};
use heki_diagnostics::Diagnostic;
use std::path::Path;

impl RunBaseline {
    /// The reports of `withheld` that the run would show if it withheld none, where `diags` are
    /// the others before [`Self::keep_shown`].
    pub(crate) fn withheld_shown(
        &self,
        diags: &[Diagnostic],
        withheld: &[Diagnostic],
        key_path: &dyn Fn(&Path) -> String,
        touched: Option<&Touched>,
    ) -> Vec<Diagnostic> {
        match &self.recorded {
            Some(baseline) => baseline.past_entries(diags, withheld, key_path),
            None => {
                let shown = withheld.iter().filter(|d| Touched::shows(touched, d));
                shown.cloned().collect()
            }
        }
    }
}
