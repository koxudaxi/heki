//! The modules a function may import when it runs ([`crate::EffectSummary::imported`]): its own
//! import statements and calls importing a module by name, and those of the functions its calls
//! run. An import sets `sys.modules` under the module's name and under the name of each package
//! above it, and binds each module as an attribute of the package above it. The entries stay
//! after the call. The fact is neither an effect nor a reason a function is impure, and no rule
//! reads it: `heki inspect` shows it.

use crate::{CallHop, EntryKey, SharedChain, zero_hop_spans};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// The most modules one function's fact names, the first by [`ImportedName`]'s order. Past it,
/// [`ImportedModules::more`] is set. A function calling many importers would otherwise hold every
/// module of the code below it.
pub const MAX_IMPORTED: usize = 16;

/// The callee of the last hop of a way to an import statement: a statement calls no function.
pub const STATEMENT: &str = "import";

/// How a function names a module it may import.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImportedName {
    /// The module of this absolute name.
    Module(String),
    /// Some module whose name starts with this text (`pkg.plugins.` of
    /// `import_module(f"pkg.plugins.{name}")`).
    Under(String),
    /// The module the function's parameter at this position names, as itself
    /// (`import_module(name)`): each call decides which.
    Param(u8),
    /// A module whose name heki cannot tell.
    Unknown,
}

impl ImportedName {
    /// The module a text passed as a module name names: none for a relative name (`.b`), which
    /// the call anchors at a package heki does not see there.
    fn of_text(text: String) -> Self {
        if text.is_empty() || text.starts_with('.') {
            Self::Unknown
        } else {
            Self::Module(text)
        }
    }

    /// The names of the module and of each package above it, the top-level one first: every
    /// key of `sys.modules` the import sets (`a`, `a.b`, `a.b.c` of `a.b.c`), and below the
    /// first, each module bound as an attribute of the one before it. A module known by how its
    /// name starts ends in that start and `*` (`pkg.plugins.*` of `pkg.plugins.`, `pkg.p*` of
    /// `pkg.p`), below the packages the start names whole.
    pub fn keys(&self) -> Option<Vec<String>> {
        let (packages, start) = match self {
            Self::Module(name) => (name.as_str(), None),
            Self::Under(head) => match head.rsplit_once('.') {
                Some((packages, start)) => (packages, Some(start)),
                None => ("", Some(head.as_str())),
            },
            Self::Param(_) | Self::Unknown => return None,
        };
        let mut keys: Vec<String> = Vec::new();
        for part in packages.split('.').filter(|p| !p.is_empty()) {
            keys.push(match keys.last() {
                Some(parent) => format!("{parent}.{part}"),
                None => part.to_owned(),
            });
        }
        if let Some(start) = start {
            let parent = keys.last().map_or_else(String::new, |p| format!("{p}."));
            keys.push(format!("{parent}{start}*"));
        }
        Some(keys)
    }
}

/// One module a function may import, with the shortest way to the import found first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportedModule {
    pub name: ImportedName,
    /// The calls from the function to the import, the import last: a hop whose callee is the
    /// function importing by name (`importlib.import_module`) or [`STATEMENT`].
    pub chain: SharedChain,
}

/// The modules a function may import when it runs ([`crate::EffectSummary::imported`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportedModules {
    /// One per name, sorted by name.
    pub modules: Vec<ImportedModule>,
    /// It may import more modules than [`Self::modules`] names: past [`MAX_IMPORTED`], or in a
    /// call cycle past its pass limit.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub more: bool,
}

impl ImportedModules {
    /// Add the module `name`, imported at the end of `chain`: a name already there keeps the
    /// shorter way.
    pub(crate) fn add(&mut self, name: ImportedName, chain: SharedChain) {
        match self.modules.binary_search_by(|m| m.name.cmp(&name)) {
            Ok(i) => {
                if chain.len() < self.modules[i].chain.len() {
                    self.modules[i].chain = chain;
                }
            }
            Err(i) => {
                self.modules.insert(i, ImportedModule { name, chain });
                if self.modules.len() > MAX_IMPORTED {
                    self.modules.pop();
                    self.more = true;
                }
            }
        }
    }

    /// Add what another body of the function imports (a class body it runs, another definition
    /// of its name).
    pub(crate) fn join(&mut self, other: &Self) {
        self.more |= other.more;
        for m in &other.modules {
            self.add(m.name.clone(), m.chain.clone());
        }
    }

    /// Add what a callee imports where the call `hop` runs its body: a module the callee's
    /// parameter names is the one the call passes for it (`passed`, as
    /// [`crate::BoundCallee::passed_key`] tells it): a string constant, the caller's own
    /// parameter, or a value heki cannot tell.
    pub(crate) fn join_call(
        &mut self,
        callee: &Self,
        hop: &Arc<CallHop>,
        passed: impl Fn(u8) -> (Option<String>, EntryKey),
    ) {
        self.more |= callee.more;
        for m in &callee.modules {
            let name = match &m.name {
                ImportedName::Param(p) => match passed(*p) {
                    (Some(text), _) => ImportedName::of_text(text),
                    (None, EntryKey::Param(q)) => ImportedName::Param(q),
                    (None, _) => ImportedName::Unknown,
                },
                name => name.clone(),
            };
            let mut chain = Vec::with_capacity(m.chain.len() + 1);
            chain.push(hop.clone());
            chain.extend(m.chain.iter().cloned());
            self.add(name, chain);
        }
    }

    /// The fact with every position zeroed (Early Cutoff).
    pub(crate) fn without_locations(&mut self) {
        for m in &mut self.modules {
            zero_hop_spans(&mut m.chain);
        }
    }
}
