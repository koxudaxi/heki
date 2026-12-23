//! The severity of a report, in one place: what the configuration says, else what the kind of
//! report, its tier, and the kind of code it is in give it.

use crate::{Activation, Certainty, Consequence, RuleMeta};
use heki_env::{HekiConfig, LintConfig, Severity};

/// Whether `name`, a name of `lint.severity` or `lint.fail`, names the reports of the files that
/// do not parse or decode, which are of no rule.
pub(crate) fn names_invalid_syntax(name: &str) -> bool {
    name.trim()
        .eq_ignore_ascii_case(heki_env::problem::INVALID_SYNTAX)
}

/// The severity of the report of a file that does not parse or decode: what the configuration
/// says, else `error`, and `warning` in test code, where a file is often broken on purpose.
pub(crate) fn of_invalid_syntax(lint: &LintConfig, in_test_code: bool) -> Severity {
    if lint.fail.iter().any(|name| names_invalid_syntax(name)) {
        return Severity::Error;
    }
    let default = if in_test_code {
        Severity::Warning
    } else {
        Severity::Error
    };
    configured(lint, names_invalid_syntax).unwrap_or(default)
}

/// The severity `lint.severity` gives what `named` names.
fn configured(lint: &LintConfig, named: impl Fn(&str) -> bool) -> Option<Severity> {
    let found = lint.severity.iter().find(|(name, _)| named(name));
    found.map(|(_, severity)| *severity)
}

impl RuleMeta {
    /// The severity of the rule's exact reports unless `lint.severity` names the rule: `error` for
    /// a bug that can be critical, `warning` for a bug that is rarely harmful and for slower code.
    pub const fn default_severity(&self) -> Severity {
        match self.consequence {
            Consequence::Bug => Severity::Error,
            Consequence::MinorBug | Consequence::Slowdown => Severity::Warning,
        }
    }

    /// The severity a run with the default settings gives the rule's reports of its own tier
    /// ([`Self::report_severity`]): a contract fails the run unless it says `fail = false`.
    pub fn severity_by_default(&self) -> Severity {
        let fails = self.activation == Activation::Contract;
        self.report_severity(&HekiConfig::default(), self.certainty, fails, false, false)
    }

    /// The severity `lint.severity` gives the rule, by code or name, when it names the rule.
    pub(crate) fn configured_severity(&self, config: &HekiConfig) -> Option<Severity> {
        let named =
            |k: &str| k.eq_ignore_ascii_case(self.code) || k.eq_ignore_ascii_case(self.slug);
        configured(&config.lint, named)
    }

    /// The final severity of a report of the rule, once its tier and the facts of its contracts
    /// are known: `error` when it fails the run by the configuration, else the severity
    /// `lint.severity` gives the rule, else [`Self::default_severity`] (`error` with
    /// `fail_on_exact`, [`crate::RuleSelection::fail_on_exact`]), a `warning` for a heuristic report, for a report of a contract, whose table says whether it fails the run,
    /// and for a report of a default rule in test code. Severity is then what fails a run: an
    /// `error` fails it by default.
    pub(crate) fn report_severity(
        &self,
        config: &HekiConfig,
        certainty: Certainty,
        fails_run_by_config: bool,
        in_test_code: bool,
        fail_on_exact: bool,
    ) -> Severity {
        if fails_run_by_config {
            return Severity::Error;
        }
        let relaxed = match self.activation {
            Activation::Default => in_test_code,
            Activation::Contract => true,
            Activation::OptIn => false,
        };
        self.configured_severity(config).unwrap_or(match certainty {
            Certainty::Exact if !relaxed && fail_on_exact => Severity::Error,
            Certainty::Exact if !relaxed => self.default_severity(),
            _ => Severity::Warning,
        })
    }
}
