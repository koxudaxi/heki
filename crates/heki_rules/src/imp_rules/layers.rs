//! The `layers` of an import boundary. A table of N layers is N-1 contracts of one table: the
//! modules of each layer below the top one import none of the layers above it.
//!
//! A module of a layer answers for its own imports, so a walk ends at it: one of a higher layer is
//! the break, and what lies past one of the same or a lower layer is found by the walk from that
//! module. Only modules in no layer are walked through.

use super::patterns::module_part;
use crate::patterns::PartIndex;
use crate::{NamePart, RuleConfigError};
use heki_env::ImportBoundaryRule;
use std::sync::Arc;

pub(super) const LAYERS: &str = "layers";
pub(crate) const LAYERS_CONTEXT: &str = "import-boundaries.layers";

/// The patterns of the layers of one table, the top layer first.
pub(crate) struct Layers {
    index: PartIndex,
    patterns: Vec<LayerPattern>,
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
        }))
    }

    /// The patterns that `module` matches, in the order of the layers.
    fn naming(&self, module: &str) -> Vec<&LayerPattern> {
        let mut ids = Vec::new();
        self.index.find(module, &mut ids);
        ids.sort_unstable();
        ids.into_iter().map(|i| &self.patterns[i]).collect()
    }

    /// The layers `module` is in, each with the first of its patterns that names the module, the
    /// top one first.
    pub(crate) fn holding(&self, module: &str) -> Vec<(usize, &str)> {
        let mut holding: Vec<(usize, &str)> = (self.naming(module).into_iter())
            .map(|p| (p.layer, p.text.as_str()))
            .collect();
        holding.dedup_by_key(|(layer, _)| *layer);
        holding
    }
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

    /// The patterns of the layers above, which the contract forbids, the top one first.
    pub(super) fn forbidden(&self) -> impl Iterator<Item = &NamePart> {
        (self.layers.patterns.iter())
            .take_while(|p| p.layer < self.layer)
            .map(|p| &p.part)
    }

    /// The place in the list of the layer of the forbidden pattern at `position`.
    pub(super) fn entry(&self, position: usize) -> usize {
        self.layers.patterns[position].layer
    }

    /// Whether a walk goes into `module`: one in no layer, or one of a layer above, which breaks
    /// the contract.
    pub(super) fn enters(&self, module: &str) -> bool {
        (self.layers.naming(module).first()).is_none_or(|top| top.layer < self.layer)
    }

    /// Whether a walk ends at `module`: every layer it is in is above.
    pub(super) fn ends_at(&self, module: &str) -> bool {
        (self.layers.naming(module).last()).is_some_and(|lowest| lowest.layer < self.layer)
    }

    /// The pattern of the layer that names `importer`, a module the contract judges.
    fn own(&self, importer: &str) -> &str {
        (self.layers.naming(importer).into_iter())
            .find(|p| p.layer == self.layer)
            .map_or("", |p| &p.text)
    }

    /// What a report of `importer` says of a module that the forbidden pattern at `position`
    /// names.
    pub(super) fn above_text(&self, position: usize, importer: &str) -> String {
        format!(
            ", in the layer `{}` above `{}`",
            self.layers.patterns[position].text,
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
