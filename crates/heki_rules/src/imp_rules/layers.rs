//! The `layers` of an import boundary. A table of N layers is N-1 contracts of one table: the
//! modules of each layer below the top one import none of the layers above it.
//!
//! A module of a layer answers for its own imports, so a walk ends at it: one of a higher layer is
//! the break, and what lies past one of the same or a lower layer is found by the walk from that
//! module. Only modules in no layer are walked through.

use super::patterns::{Imported, module_part, own_module};
use crate::allowance_uses::EntryMarks;
use crate::contracts::ConfiguredName;
use crate::patterns::{PartIndex, ProjectModules};
use crate::selector::FunctionSelector;
use crate::{CheckContext, NamePart, RuleConfigError};
use heki_effect::ProjectIndex;
use heki_env::{FunctionTable, HekiConfig, ImportBoundaryRule};
use std::sync::{Arc, OnceLock};

pub(super) const LAYERS: &str = "layers";
pub(crate) const LAYERS_CONTEXT: &str = "import-boundaries.layers";

/// Of each module of the project in a layer, its top one, and the places of the `allow-imports`
/// entries that allow it.
type Tops = Vec<Option<(usize, Vec<usize>)>>;

/// The patterns of the layers of one table, the top layer first.
pub(crate) struct Layers {
    index: PartIndex,
    patterns: Vec<LayerPattern>,
    /// [`Self::tops`].
    tops: OnceLock<(ProjectModules, Tops)>,
}

struct LayerPattern {
    /// The place of the layer in the list.
    layer: usize,
    text: String,
    part: NamePart,
}

impl Layers {
    /// The layers of `rule`, when it has some.
    pub(crate) fn of(rule: &ImportBoundaryRule) -> Result<Option<Self>, RuleConfigError> {
        let Some(layers) = &rule.layers else {
            return Ok(None);
        };
        let patterns = (layers.iter().enumerate())
            .flat_map(|(layer, entry)| entry.patterns().iter().map(move |text| (layer, text)))
            .map(|(layer, text)| {
                Ok(LayerPattern {
                    layer,
                    text: text.clone(),
                    part: module_part(text, LAYERS_CONTEXT)?,
                })
            })
            .collect::<Result<Vec<_>, RuleConfigError>>()?;
        let parts = patterns.iter().map(|p| &p.part).enumerate();
        Ok(Some(Self {
            index: PartIndex::new(parts, LAYERS_CONTEXT)?,
            patterns,
            tops: OnceLock::new(),
        }))
    }

    /// The modules of the project with their [`Tops`]: made at the first import of which heki
    /// knows only how the name starts. The contracts of the table have the same `allowing` entries.
    fn tops(
        &self,
        index: &ProjectIndex,
        allowing: impl Fn(&str) -> Vec<usize>,
    ) -> &(ProjectModules, Tops) {
        self.tops.get_or_init(|| {
            let modules = ProjectModules::of(index);
            let top = |module: &String| Some((self.holding(module).first()?.0, allowing(module)));
            let tops = modules.names().iter().map(top).collect();
            (modules, tops)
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

    /// The layers `module` is in, each with the first of its patterns that names the module, the
    /// top one first.
    pub(crate) fn holding(&self, module: &str) -> Vec<(usize, &str)> {
        let mut holding: Vec<(usize, &str)> = (self.naming(module).into_iter())
            .map(|place| &self.patterns[place])
            .map(|p| (p.layer, p.text.as_str()))
            .collect();
        holding.dedup_by_key(|(layer, _)| *layer);
        holding
    }
}

/// The layers of `config`, each as the selector table of its modules.
pub(crate) fn configured_names(config: &HekiConfig) -> Vec<ConfiguredName<'_>> {
    let layers = (config.import_boundaries.iter())
        .flat_map(|rule| (rule.layers.iter().flatten()).map(move |layer| (rule, layer)));
    let named = layers.filter_map(|(rule, layer)| {
        let modules = layer.patterns().iter();
        let mut table = FunctionTable::default();
        table.modules = modules
            .map(|m| own_module(m).unwrap_or(m).to_owned())
            .collect();
        Some(ConfiguredName {
            kind: "import-boundaries",
            contract: &rule.name,
            key: LAYERS,
            text: layer.text(),
            patterns: Vec::new(),
            selector: Some(FunctionSelector::new(&table, LAYERS_CONTEXT).ok()?),
        })
    });
    named.collect()
}

/// The contract of one layer of a table: its modules import none of the layers above it.
#[derive(Clone)]
pub(super) struct LayerStep {
    layers: Arc<Layers>,
    layer: usize,
}

impl LayerStep {
    /// The contracts of `rule`: one for each layer below the top one, or the table itself.
    pub(super) fn all_of(rule: &ImportBoundaryRule) -> Result<Vec<Option<Self>>, RuleConfigError> {
        let Some(layers) = Layers::of(rule)?.map(Arc::new) else {
            return Ok(vec![None]);
        };
        let count = rule.layers.as_ref().map_or(0, Vec::len);
        let step = |layer| {
            Some(Self {
                layers: Arc::clone(&layers),
                layer,
            })
        };
        Ok((1..count).map(step).collect())
    }

    /// The patterns of the layer, whose modules the contract judges.
    pub(super) fn importers(&self) -> impl Iterator<Item = &NamePart> {
        (self.layers.patterns.iter())
            .filter(|p| p.layer == self.layer)
            .map(|p| &p.part)
    }

    /// The place of the pattern of a layer above that names `module`: its top layer decides.
    pub(super) fn above(&self, module: Imported<'_>) -> Option<usize> {
        if !module.project {
            return None;
        }
        let top = *self.layers.naming(module.name).first()?;
        self.is_above(top).then_some(top)
    }

    /// Whether a module of a layer above that no entry allows has a name that starts with `head`.
    /// `allowing` gives the entries that allow a module, which are marked in `used`.
    pub(super) fn may_be_above(
        &self,
        cx: &CheckContext<'_>,
        head: &str,
        allowing: impl Fn(&str) -> Vec<usize>,
        used: Option<&EntryMarks>,
    ) -> bool {
        cx.decls.note_files();
        let (modules, tops) = self.layers.tops(cx.index, allowing);
        let mut forbidden = false;
        for (top, allowing) in tops[modules.under(head)].iter().flatten() {
            if *top < self.layer {
                forbidden |= allowing.is_empty();
                if let Some(used) = used {
                    allowing.iter().for_each(|&entry| used.set(entry));
                }
            }
        }
        forbidden
    }

    fn is_above(&self, place: usize) -> bool {
        self.entry(place) < self.layer
    }

    /// The place in the list of the layer of the pattern at `place`.
    pub(super) fn entry(&self, place: usize) -> usize {
        self.layers.patterns[place].layer
    }

    /// Whether a walk goes into `module`, a module of the project: one in no layer, or one of a
    /// layer above, which breaks the contract.
    pub(super) fn enters(&self, module: &str) -> bool {
        (self.layers.naming(module).first()).is_none_or(|&top| self.is_above(top))
    }

    /// Whether a walk ends at `module`, a module of the project: every layer it is in is above.
    pub(super) fn ends_at(&self, module: &str) -> bool {
        (self.layers.naming(module).last()).is_some_and(|&lowest| self.is_above(lowest))
    }

    /// The pattern of the layer that names `importer`, a module the contract judges.
    fn own(&self, importer: &str) -> &str {
        (self.layers.naming(importer).into_iter())
            .find(|&place| self.entry(place) == self.layer)
            .map_or("", |place| &self.layers.patterns[place].text)
    }

    /// What a report of `importer` says of a module that the pattern at `place` names.
    pub(super) fn above_text(&self, place: usize, importer: &str) -> String {
        format!(
            ", in the layer `{}` above `{}`",
            self.layers.patterns[place].text,
            self.own(importer)
        )
    }

    /// The help of a report of `importer`.
    pub(super) fn help(&self, importer: &str) -> String {
        format!(
            "`{importer}` is in the layer `{}`: move what it needs there or below, or move this \
             code up",
            self.own(importer)
        )
    }
}
