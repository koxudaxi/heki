//! The `layers` and `independent` of an import boundary. A table of N layers is N-1 contracts of
//! one table: the modules of each layer below the top one import none of the layers above it. A
//! table of N independent entries is N contracts: the modules of each import none of the others.
//!
//! A module of the list answers for its own imports, so a walk ends at it: one the contract forbids
//! is the break, and what lies past any other is found by the walk from that module. Only modules
//! that the list does not name are walked through.

use super::patterns::{Imported, module_part, own_module};
use super::{ImportContract, SECTION};
use crate::allowance_uses::EntryMarks;
use crate::contracts::ConfiguredName;
use crate::patterns::{PartIndex, ProjectModules};
use crate::selector::FunctionSelector;
use crate::{CheckContext, NamePart, RuleConfigError};
use heki_effect::ProjectIndex;
use heki_env::{FunctionTable, HekiConfig, Layer};
use std::sync::{Arc, OnceLock};

const LAYERS: &str = "layers";

/// What the list of a contract forbids the modules of one of its entries to import.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Relation {
    /// The modules of the entries before it (`layers`).
    Above,
    /// The modules of every other entry (`independent`).
    Others,
}

/// Of each module of the project that the list names, the patterns naming it ([`Layers::naming`])
/// and the places of the `allow-imports` entries that allow it.
type Named = Vec<Option<(Vec<usize>, Vec<usize>)>>;

/// The key of `list` ([`ImportBoundaryRule::apart`]) with the name of its table.
pub(crate) fn context_of(list: &str) -> &'static str {
    if list == LAYERS {
        "import-boundaries.layers"
    } else {
        "import-boundaries.independent"
    }
}

/// The patterns of the layers of one table, the top layer first, or those of its independent
/// entries.
pub(crate) struct Layers {
    /// The key of the list.
    list: &'static str,
    /// The contract of each entry, the one with its value where a name stands for several, and the
    /// place of its reports: those of an entry without the name are of no value.
    contracts: Vec<(usize, usize)>,
    index: PartIndex,
    patterns: Vec<LayerPattern>,
    /// [`Self::of_modules`].
    of_modules: OnceLock<(ProjectModules, Named)>,
}

struct LayerPattern {
    /// The number of its layer: a name makes several of one entry.
    layer: usize,
    /// The place of the entry in the list.
    place: usize,
    text: String,
    part: NamePart,
}

impl Layers {
    /// The layers or independent entries of the contract at `contract` of `config`, with those
    /// of the contracts judged with it. None when it has none, and of these but the first.
    pub(crate) fn of(
        config: &HekiConfig,
        contract: usize,
    ) -> Result<Option<Self>, RuleConfigError> {
        let Some((list, _)) = config.import_boundaries[contract].apart() else {
            return Ok(None);
        };
        if config.judged_together(contract).start != contract {
            return Ok(None);
        }
        let context = context_of(list);
        let entries = config.entries_together(contract, |r| r.apart().map_or(&[], |(_, all)| all));
        let patterns = (entries.iter().enumerate())
            .flat_map(|(layer, &(_, place, entry))| {
                (entry.patterns().iter()).map(move |text| (layer, place, text))
            })
            .map(|(layer, place, text)| {
                Ok(LayerPattern {
                    layer,
                    place,
                    text: text.clone(),
                    part: module_part(text, context)?,
                })
            })
            .collect::<Result<Vec<_>, RuleConfigError>>()?;
        let table = config.sources.written(SECTION, contract);
        let written = config.as_written().import_boundaries[table].apart();
        let place = |&(contract, at, entry): &(usize, usize, &Layer)| {
            let has_no_name = written.is_some_and(|(_, all)| all[at] == *entry);
            let whole = has_no_name.then(|| config.sources.whole(SECTION, contract));
            (contract, whole.unwrap_or(contract))
        };
        let parts = patterns.iter().map(|p| &p.part).enumerate();
        Ok(Some(Self {
            list,
            contracts: entries.iter().map(place).collect(),
            index: PartIndex::new(parts, context)?,
            patterns,
            of_modules: OnceLock::new(),
        }))
    }

    /// The modules of the project with what names and allows each ([`Named`]): made at the first
    /// import of which heki knows only how the name starts. The contracts of the table have the
    /// same `allowing` entries.
    fn of_modules(
        &self,
        index: &ProjectIndex,
        allowing: impl Fn(&str) -> Vec<usize>,
    ) -> &(ProjectModules, Named) {
        self.of_modules.get_or_init(|| {
            let modules = ProjectModules::of(index);
            let of = |module: &String| {
                let naming = self.naming(module);
                (!naming.is_empty()).then(|| (naming, allowing(module)))
            };
            let named = modules.names().iter().map(of).collect();
            (modules, named)
        })
    }

    /// The places of the patterns that `module`, a module of the project, matches, in the order
    /// of the layers.
    fn naming(&self, module: &str) -> Vec<usize> {
        let mut places = Vec::new();
        self.index.find(module, &mut places);
        places.sort_unstable();
        places
    }

    /// The layers `module` is in, the top one first: the place of each in the list, and the first
    /// of its patterns that names the module.
    pub(crate) fn holding(&self, module: &str) -> Vec<(usize, &str)> {
        let mut holding: Vec<&LayerPattern> = (self.naming(module).into_iter())
            .map(|place| &self.patterns[place])
            .collect();
        holding.dedup_by_key(|p| p.layer);
        (holding.into_iter())
            .map(|p| (p.place, p.text.as_str()))
            .collect()
    }
}

/// The layers and independent entries of `config`, each as the selector table of its modules.
pub(crate) fn configured_names(config: &HekiConfig) -> Vec<ConfiguredName<'_>> {
    let lists = (config.import_boundaries.iter()).filter_map(|rule| Some((rule, rule.apart()?)));
    let layers = lists
        .flat_map(|(rule, (key, entries))| (entries.iter()).map(move |layer| (rule, key, layer)));
    let named = layers.filter_map(|(rule, key, layer)| {
        let modules = layer.patterns().iter();
        let mut table = FunctionTable::default();
        table.modules = modules
            .map(|m| own_module(m).unwrap_or(m).to_owned())
            .collect();
        Some(ConfiguredName {
            kind: "import-boundaries",
            contract: &rule.name,
            key,
            text: layer.text(),
            patterns: Vec::new(),
            selector: Some(FunctionSelector::new(&table, context_of(key)).ok()?),
        })
    });
    named.collect()
}

/// The contract of one entry of a list: its modules import none of those the relation of the list
/// names.
#[derive(Clone)]
pub(super) struct LayerStep {
    layers: Arc<Layers>,
    relation: Relation,
    layer: usize,
    /// The place of its reports.
    place: usize,
}

impl ImportContract<'_> {
    /// The place of its reports in the configuration ([`heki_diagnostics::Diagnostic::contracts`]).
    pub(super) fn place(&self) -> usize {
        self.layer.as_ref().map_or(self.rule, |layer| layer.place)
    }
}

impl LayerStep {
    /// What the contract at `contract` of `config` judges, each with the contract it is of: one
    /// for each layer below the top one, one for each independent entry, or the table itself.
    pub(super) fn all_of(
        config: &HekiConfig,
        contract: usize,
    ) -> Result<Vec<(usize, Option<Self>)>, RuleConfigError> {
        let Some(layers) = Layers::of(config, contract)?.map(Arc::new) else {
            let whole = config.import_boundaries[contract].apart().is_none();
            return Ok(whole.then_some((contract, None)).into_iter().collect());
        };
        let (relation, first) = match layers.list {
            LAYERS => (Relation::Above, 1),
            // The one entry a name gives so far has no other to import.
            _ => (Relation::Others, usize::from(layers.contracts.len() == 1)),
        };
        let step = |(layer, &(contract, place))| {
            let step = Self {
                layers: Arc::clone(&layers),
                relation,
                layer,
                place,
            };
            (contract, Some(step))
        };
        let each = layers.contracts.iter().enumerate().skip(first);
        Ok(each.map(step).collect())
    }

    /// The key of the list the contract is of.
    pub(super) fn list(&self) -> &'static str {
        self.layers.list
    }

    /// The patterns of the layer, whose modules the contract judges.
    pub(super) fn importers(&self) -> impl Iterator<Item = &NamePart> {
        (self.layers.patterns.iter())
            .filter(|p| p.layer == self.layer)
            .map(|p| &p.part)
    }

    /// Whether the relation forbids the entry of the pattern at `place`.
    fn forbids(&self, place: usize) -> bool {
        match self.relation {
            Relation::Above => self.layer_of(place) < self.layer,
            Relation::Others => self.layer_of(place) != self.layer,
        }
    }

    /// The first of `naming`, the patterns that name a module in their order, when the contract
    /// forbids that module: its top layer decides, and a module of the judged entry is no other
    /// one's.
    fn forbidding(&self, naming: &[usize]) -> Option<usize> {
        let &first = naming.first()?;
        let forbidden = match self.relation {
            Relation::Above => self.forbids(first),
            Relation::Others => naming.iter().all(|&place| self.forbids(place)),
        };
        forbidden.then_some(first)
    }

    /// The place of the pattern that names `module`, one the contract forbids.
    pub(super) fn forbidden_by(&self, module: Imported<'_>) -> Option<usize> {
        if !module.project {
            return None;
        }
        self.forbidding(&self.layers.naming(module.name))
    }

    /// Whether the contract forbids a module whose name starts with `head` that no entry allows.
    /// `allowing` gives the entries that allow a module, which are marked in `used`.
    pub(super) fn may_forbid_under(
        &self,
        cx: &CheckContext<'_>,
        head: &str,
        allowing: impl Fn(&str) -> Vec<usize>,
        used: Option<&EntryMarks>,
    ) -> bool {
        cx.decls.note_files();
        let (modules, named) = self.layers.of_modules(cx.index, allowing);
        let mut forbidden = false;
        for (naming, allowing) in named[modules.under(head)].iter().flatten() {
            if self.forbidding(naming).is_some() {
                forbidden |= allowing.is_empty();
                if let Some(used) = used {
                    allowing.iter().for_each(|&entry| used.set(entry));
                }
            }
        }
        forbidden
    }

    /// The layer of the pattern at `place`.
    fn layer_of(&self, place: usize) -> usize {
        self.layers.patterns[place].layer
    }

    /// The place in the list of the entry of the pattern at `place`.
    pub(super) fn entry(&self, place: usize) -> usize {
        self.layers.patterns[place].place
    }

    /// Whether a walk goes into `module`, a module of the project: one the list does not name, or
    /// one that breaks the contract.
    pub(super) fn enters(&self, module: &str) -> bool {
        let naming = self.layers.naming(module);
        naming.is_empty() || self.forbidding(&naming).is_some()
    }

    /// Whether a walk ends at `module`, a module of the project: the contract forbids every entry
    /// it is in.
    pub(super) fn ends_at(&self, module: &str) -> bool {
        let naming = self.layers.naming(module);
        !naming.is_empty() && naming.iter().all(|&place| self.forbids(place))
    }

    /// The pattern of the entry that names `importer`, a module the contract judges.
    fn own(&self, importer: &str) -> &str {
        (self.layers.naming(importer).into_iter())
            .find(|&place| self.layer_of(place) == self.layer)
            .map_or("", |place| &self.layers.patterns[place].text)
    }

    /// What a report of `importer` says of a module that the pattern at `place` names.
    pub(super) fn forbidden_text(&self, place: usize, importer: &str) -> String {
        let (named, own) = (&self.layers.patterns[place].text, self.own(importer));
        match self.relation {
            Relation::Above => format!(", in the layer `{named}` above `{own}`"),
            Relation::Others => format!(", in `{named}`, which is independent of `{own}`"),
        }
    }

    /// The help of a report of `importer`.
    pub(super) fn help(&self, importer: &str) -> String {
        match self.relation {
            Relation::Above => format!(
                "`{importer}` is in the layer `{}`: move what it needs there or below, or move \
                 this code up",
                self.own(importer)
            ),
            Relation::Others => "import what `allow-imports` lists, or move what both need to a \
                                 module outside them"
                .to_owned(),
        }
    }
}
