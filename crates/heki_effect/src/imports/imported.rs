//! The modules a function may import when it runs ([`crate::EffectSummary::imported`]): its own
//! import statements and calls importing a module by name, and those of the functions its calls
//! run. An import sets `sys.modules` under the module's name and under the name of each package
//! above it, and binds each module as an attribute of the package above it. The entries stay
//! after the call. The fact is neither an effect nor a reason a function is impure, and no rule
//! reads it: `heki inspect` shows it.

use crate::{CallHop, EntryKey, FuncKey, SharedChain, zero_hop_spans};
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

/// One module a function may import, with the first step of the shortest way to the import
/// found first. A way into a callee goes on with the callee's own entry ([`Self::next`]), so a
/// summary holds one step per module however deep the import is ([`ImportedModules::way`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportedModule {
    pub name: ImportedName,
    /// The import itself for the function's own: a hop whose callee is the function importing
    /// by name (`importlib.import_module`) or [`STATEMENT`]. Else the call of the callee of
    /// [`Self::next`].
    pub first: Arc<CallHop>,
    /// For a module a callee imports: the callee and the name its fact gives the module.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<Box<(FuncKey, ImportedName)>>,
    /// The hops of the way, the import included.
    pub steps: u32,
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
    /// The fact of a function whose own import `import` (a hop to the importing function, or to
    /// [`STATEMENT`]) imports the module `name`.
    pub(crate) fn add_own(&mut self, name: ImportedName, import: CallHop) {
        self.add(ImportedModule {
            name,
            first: Arc::new(import),
            next: None,
            steps: 1,
        });
    }

    /// Add `module`: a name already there keeps the shorter way.
    fn add(&mut self, module: ImportedModule) {
        match self.modules.binary_search_by(|m| m.name.cmp(&module.name)) {
            Ok(i) => {
                if module.steps < self.modules[i].steps {
                    self.modules[i] = module;
                }
            }
            Err(i) => {
                self.modules.insert(i, module);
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
            self.add(m.clone());
        }
    }

    /// Add what the callee `callee` imports (`theirs`) where the call `hop` runs its body: a
    /// module the callee's parameter names is the one the call passes for it (`passed`, as
    /// [`crate::BoundCallee::passed_key`] tells it): a string constant, the caller's own
    /// parameter, or a value heki cannot tell.
    pub(crate) fn join_call(
        &mut self,
        (callee, theirs): (&FuncKey, &Self),
        hop: &Arc<CallHop>,
        passed: impl Fn(u8) -> (Option<String>, EntryKey),
    ) {
        self.more |= theirs.more;
        for m in &theirs.modules {
            let name = match &m.name {
                ImportedName::Param(p) => match passed(*p) {
                    (Some(text), _) => ImportedName::of_text(text),
                    (None, EntryKey::Param(q)) => ImportedName::Param(q),
                    (None, _) => ImportedName::Unknown,
                },
                name => name.clone(),
            };
            self.add(ImportedModule {
                name,
                first: hop.clone(),
                next: Some(Box::new((callee.clone(), m.name.clone()))),
                steps: m.steps.saturating_add(1),
            });
        }
    }

    /// The hops of the way to the import of `module`, an entry of the fact, the import last:
    /// each step's callee goes on with its own entry of the name, as `fact_of` gives the facts
    /// of the functions. The way stops where a callee's fact no longer has a shorter way (a
    /// call cycle past its pass limit).
    pub fn way<'f>(
        module: &'f ImportedModule,
        fact_of: impl Fn(&FuncKey) -> Option<&'f Self>,
    ) -> SharedChain {
        let mut hops = vec![module.first.clone()];
        let mut at = module;
        while let Some(next) = Self::step_on(at, &fact_of) {
            hops.push(next.first.clone());
            at = next;
        }
        hops
    }

    /// The entry of the callee that the way of `at` goes on with: a shorter way to the module.
    fn step_on<'f>(
        at: &ImportedModule,
        fact_of: &impl Fn(&FuncKey) -> Option<&'f Self>,
    ) -> Option<&'f ImportedModule> {
        let (callee, name) = at.next.as_deref()?;
        let next = fact_of(callee)?.modules.iter().find(|m| &m.name == name)?;
        (next.steps < at.steps).then_some(next)
    }

    /// The fact with every position zeroed (Early Cutoff).
    pub(crate) fn without_locations(&mut self) {
        for m in &mut self.modules {
            zero_hop_spans(std::slice::from_mut(&mut m.first));
        }
    }
}
