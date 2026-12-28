//! The reports a run withholds beside those it shows.

use super::{Analyzed, RunBaseline, Touched};
use crate::{CheckArgs, OutputFormat};
use heki_diagnostics::Diagnostic;
use std::path::Path;

impl Analyzed {
    /// The withheld reports a run counts beside those it shows
    /// ([`heki_rules::RuleSelection::counts_withheld`]): in every format with `--since`, else in
    /// the text formats. An update of the baseline compares with no base, so it does not know
    /// which are new since then, and a preview (`--diff`) prints no count.
    pub(super) fn counted_withheld(&self, args: &CheckArgs) -> &[Diagnostic] {
        let counted = match args.since {
            Some(_) => !args.update_baseline && !args.diff,
            None => matches!(
                args.output_format,
                OutputFormat::Full | OutputFormat::Concise
            ),
        };
        if counted && self.selection.counts_withheld() {
            &self.found.withheld
        } else {
            &[]
        }
    }

    /// Those of them that a run against `baseline` would show beside `diags`, its other reports
    /// ([`RunBaseline::withheld_shown`]).
    pub(super) fn withheld_shown(
        &self,
        args: &CheckArgs,
        baseline: &RunBaseline,
        diags: &[Diagnostic],
    ) -> Vec<Diagnostic> {
        let (counted, touched) = (self.counted_withheld(args), self.touched.as_ref());
        let key_path = self.project.baseline_key();
        baseline.withheld_shown(diags, counted, &key_path, Touched::selecting(touched))
    }
}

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
