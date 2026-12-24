//! What a function's own body changes and calls outside its call, where the summaries of its
//! callers hold only that something changes: an effect boundary names these at a scope function
//! any number of calls above.

use crate::blind_spots::Blind;
use crate::{BoundCallee, CallSite, FileSummary, FuncKey, ProjectIndex, SharedState};
use heki_ast::Span;
use serde::{Deserialize, Serialize};

/// A change of an object that was there before the call and that no global of the body holds
/// ([`crate::SharedStateFacts::earlier`]). A local fact.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct EarlierChange {
    pub object: EarlierObject,
    pub by: ChangedBy,
}

/// An object that may be older than the call changing it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EarlierObject {
    /// One reached from the result of the call at this place (`find().done = True`), older when
    /// the function called returns an object that outlives its call.
    Returned(Span),
    /// The class object of a class, by fully qualified name (`cls.count += 1`).
    Class(String),
}

/// What changes an [`EarlierObject`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangedBy {
    /// The body, at this place.
    Body(Span),
    /// The project callee `callee` (its index) of the call at `site`, when it changes its
    /// parameter `param`.
    Callee {
        site: Span,
        callee: usize,
        param: u8,
    },
}

impl EarlierChange {
    pub(crate) fn without_locations(&mut self) {
        let nowhere = Span { start: 0, end: 0 };
        if let EarlierObject::Returned(call) = &mut self.object {
            *call = nowhere;
        }
        match &mut self.by {
            ChangedBy::Body(at) | ChangedBy::Callee { site: at, .. } => *at = nowhere,
        }
    }
}

/// A change [`ProjectIndex::earlier_changes`] found.
pub struct FoundChange<'i> {
    pub object: ChangedObject<'i>,
    pub span: Span,
    /// The callee making it, or the body itself.
    pub callee: Option<&'i BoundCallee>,
}

pub enum ChangedObject<'i> {
    /// An object this function returns and something else holds.
    ReturnedBy(&'i FuncKey),
    /// The class object of this class.
    Class(&'i str),
}

impl ProjectIndex {
    /// The changes `func` makes, itself or through its calls `sites`, of objects that were there
    /// before it was called and that no global of its body holds.
    pub fn earlier_changes<'i>(
        &'i self,
        func: &FuncKey,
        sites: &[&'i CallSite],
    ) -> Vec<FoundChange<'i>> {
        let local = self
            .local_summary(func)
            .and_then(|s| s.shared_state.as_ref());
        let earlier = local.map_or(&[][..], |s| &s.earlier);
        earlier
            .iter()
            .filter_map(|change| {
                let object = match &change.object {
                    EarlierObject::Class(class) => ChangedObject::Class(class),
                    EarlierObject::Returned(call) => (sites.iter())
                        .filter(|s| s.span == *call)
                        .flat_map(|s| s.project_callees())
                        .find(|bc| self.returns_held(&bc.callee))
                        .map(|bc| ChangedObject::ReturnedBy(&bc.callee))?,
                };
                let (span, callee) = match change.by {
                    ChangedBy::Body(span) => (span, None),
                    ChangedBy::Callee {
                        site,
                        callee,
                        param,
                    } => {
                        let changes = |s: &&&'i CallSite| {
                            let bc = s.project_callees().get(callee)?;
                            let summary = self.summary(&bc.callee)?;
                            let facts = summary.facts(self.delivery(s, summary)?.from)?;
                            facts.changes_argument(param).then_some(bc)
                        };
                        let made = sites
                            .iter()
                            .filter(|s| s.span == site)
                            .find_map(|s| changes(&s));
                        (site, Some(made?))
                    }
                };
                Some(FoundChange {
                    object,
                    span,
                    callee,
                })
            })
            .collect()
    }

    /// Whether `func` may return an object that outlives its call.
    fn returns_held(&self, func: &FuncKey) -> bool {
        let origins = self.summary(func).and_then(|s| s.return_origins.as_ref());
        origins.is_some_and(|o| o.returned.known.held)
    }
}

/// The facts of one function's body, without positions, for the language server to compare
/// before and after an edit ([`FileSummary::outside_facts`]).
#[derive(Debug, Default, PartialEq, Eq)]
pub struct OutsideFacts {
    changed: Vec<SharedState>,
    /// The state its calls hand on, with the callee's index and parameter.
    handed: Vec<(usize, u8, SharedState)>,
    earlier: Vec<EarlierFact>,
    blind: Vec<Blind>,
}

/// An [`EarlierChange`] without its places: the class of a class object, and the index of the
/// callee making it with the parameter.
#[derive(Debug, PartialEq, Eq)]
struct EarlierFact {
    class: Option<String>,
    callee: Option<(usize, u8)>,
}

impl OutsideFacts {
    fn of(file: &FileSummary, func: &FuncKey, summary: &crate::EffectSummary) -> Self {
        let blind = file.blind_calls_of(func).iter();
        let mut out = Self {
            blind: blind.map(|c| c.blind.clone()).collect(),
            ..Self::default()
        };
        if let Some(shared) = &summary.shared_state {
            out.changed = shared
                .changed
                .iter()
                .map(|(state, _)| state.clone())
                .collect();
            out.handed = (shared.handed.iter())
                .map(|h| (h.callee, h.param, h.state.clone()))
                .collect();
            let earlier = |c: &EarlierChange| {
                let class = match &c.object {
                    EarlierObject::Class(class) => Some(class.clone()),
                    EarlierObject::Returned(_) => None,
                };
                let callee = match c.by {
                    ChangedBy::Callee { callee, param, .. } => Some((callee, param)),
                    ChangedBy::Body(_) => None,
                };
                EarlierFact { class, callee }
            };
            out.earlier = shared.earlier.iter().map(earlier).collect();
        }
        out
    }
}

impl FileSummary {
    /// [`OutsideFacts`] of each function that has any.
    pub fn outside_facts(&self) -> impl Iterator<Item = (&FuncKey, OutsideFacts)> {
        (self.local_functions.iter())
            .map(|(func, summary)| (func, OutsideFacts::of(self, func, summary)))
            .filter(|(_, facts)| *facts != OutsideFacts::default())
    }
}
