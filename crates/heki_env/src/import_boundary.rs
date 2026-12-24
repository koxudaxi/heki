//! The `[[import-boundaries]]` table.

use crate::layers::{INDEPENDENT, LAYERS, Layer};
use crate::{BaselineMode, ImportExclusion, PairTable, UnusedAllowances, modes};
use serde::{Deserialize, Serialize};

/// `[[tool.heki.import-boundaries]]` contract for `IMP201`: which modules the modules of
/// `importers` may import. Module patterns are whole module names or globs; `<stdlib>`,
/// `<project>`, and `<third-party>` name groups, and `<private>` (in `forbid-imports`) the
/// private modules of another package.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct ImportBoundaryRule {
    pub name: String,
    /// The modules judged; every module when unset.
    pub importers: Option<Vec<String>>,
    /// Layers of modules, the top one first: a module of a layer may import its own layer and
    /// the lower ones, not a higher one. It is written without `importers`, `forbid-imports`,
    /// `entry-packages`, and `relative-imports`.
    pub layers: Option<Vec<Layer>>,
    /// Modules that are independent of each other: a module of an entry imports none of another
    /// entry. It is written without the keys that `layers` excludes, and without `layers`.
    pub independent: Option<Vec<Layer>>,
    /// What the contract leaves out: a module pattern names modules of `importers` that are not
    /// judged, and an import pair table (`{ importer = "...", imported = "..." }`) the imports it
    /// accepts. An `@name` entry stands for the entries of a group.
    pub exclude: Vec<ImportExclusion>,
    /// The modules the importers may import: every other import is reported.
    pub allow_imports: Vec<String>,
    /// When set, only imports of these modules are reported (less the allowed ones).
    pub forbid_imports: Vec<String>,
    /// Packages entered from outside only through their own module (`__init__.py`): an import of
    /// a module below one by an importer outside it, not a test module, is reported like a
    /// forbidden one.
    pub entry_packages: Vec<String>,
    /// The modules the importers may import only through a relative import (`from . import
    /// b`): one they import by its full name is reported, whatever the other lists say.
    pub relative_imports: Vec<String>,
    /// `"report"`: imports under `if TYPE_CHECKING:` count too; `"ignore"` (default) does not.
    #[schemars(extend("enum" = modes::TYPE_CHECKING))]
    pub type_checking: Option<String>,
    /// `"statement"` (default): each import statement or call is judged; `"import-time"`: what
    /// loading an importer loads while it loads; `"all"`: what any chain of imports that run
    /// leads to.
    #[schemars(extend("enum" = modes::REACH))]
    pub reach: Option<String>,
    /// `"report"`: also report (`IMP202`) the imports whose module heki cannot name;
    /// `"ignore"` (default) does not.
    #[schemars(extend("enum" = modes::UNRESOLVED))]
    pub unresolved: Option<String>,
    /// `"report"`: a module an importer reaches by value without importing it
    /// (`pkg._impl.helper()`, `sys.modules["pkg._impl"]`) counts as an import of it;
    /// `"ignore"` (default) does not.
    #[schemars(extend("enum" = modes::MODULE_READS))]
    pub module_reads: Option<String>,
    /// The help of every `IMP201` report of this contract.
    pub message: Option<String>,
    /// `true` (default): the reports of this contract make `heki check` fail (exit code 1)
    /// whatever their tier and severity, apart from the ones a baseline or a suppression hides;
    /// `false`: they fail the run only as `lint.fail-on` says.
    #[schemars(extend("default" = true))]
    pub fail: Option<bool>,
    /// `"never"`: the findings of this contract stay out of a Ratchet baseline, as `--update-baseline`
    /// writes it and as a check reads it, and a baseline entry that holds only them is an error;
    /// `"allow"` (default): a baseline records them like any other report.
    #[schemars(extend("default" = BaselineMode::default()))]
    pub baseline: Option<BaselineMode>,
    /// `"warning"` or `"error"`: `heki check` over the whole project reports each entry of the
    /// allowing keys that allowed no import; `"ignore"` (default) does not.
    #[schemars(extend("default" = UnusedAllowances::default()))]
    pub unused_allowances: Option<UnusedAllowances>,
}

impl ImportBoundaryRule {
    /// The module patterns of `exclude`, the importers it leaves out, each with its place in the
    /// list.
    pub fn excluded_importers(&self) -> impl Iterator<Item = (usize, &str)> {
        (self.exclude.iter().enumerate()).filter_map(|(position, entry)| match entry {
            ImportExclusion::Importers(pattern) => Some((position, pattern.as_str())),
            ImportExclusion::Pair(_) => None,
        })
    }

    /// The import pair tables of `exclude`, the imports it accepts, each with its place in the
    /// list.
    pub fn excluded_imports(&self) -> impl Iterator<Item = (usize, &PairTable)> {
        (self.exclude.iter().enumerate()).filter_map(|(position, entry)| match entry {
            ImportExclusion::Importers(_) => None,
            ImportExclusion::Pair(pair) => Some((position, pair)),
        })
    }

    /// The entries of `layers` or of `independent`, whichever the contract sets, with the key: the
    /// modules it judges, by what they may not import.
    pub fn apart(&self) -> Option<(&'static str, &[Layer])> {
        let layers = self.layers.as_deref().map(|entries| (LAYERS, entries));
        layers.or_else(|| Some((INDEPENDENT, self.independent.as_deref()?)))
    }
}
