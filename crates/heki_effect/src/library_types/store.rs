//! The rows of a Python environment's namespaces ([`EnvironmentRows`]): each top-level name the
//! environment declares is read on its first lookup, once per run, against the embedded
//! background ([`Background`]). A namespace nobody looks up is never read, and the rows of one
//! are a function of its files alone, so the order in which threads look names up changes no
//! row. The declarations of a namespace replace the bundled stubs of its name, also when they
//! give no rows: in PEP 561's search order the first declarations found for a name are the
//! ones a type checker reads.

use super::reader::{Background, namespace_rows};
use heki_env::environment::{Environment, declarations};
use heki_kb::{EffectiveEcosystemKb, EnvironmentReads, EnvironmentRows, OwnedStubTable, Seen};
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::{OnceLock, RwLock};

#[derive(Debug)]
pub struct EnvironmentStore {
    environment: Environment,
    /// The namespaces of the bundled stubs, which are no part of the standard library.
    bundled: Vec<&'static str>,
    /// The declarations of each top-level name, listed on the first lookup.
    namespaces: OnceLock<HashMap<String, Namespace>>,
    background: OnceLock<Background>,
    /// The top-level names looked up that the environment declares nothing for, with what
    /// the module roots held for each.
    absent: RwLock<BTreeMap<String, EnvironmentReads>>,
}

#[derive(Debug)]
struct Namespace {
    path: PathBuf,
    read: OnceLock<(OwnedStubTable, EnvironmentReads)>,
}

impl EnvironmentStore {
    pub fn new(environment: Environment, kb: &EffectiveEcosystemKb) -> EnvironmentStore {
        EnvironmentStore {
            environment,
            bundled: (kb.stubs().bundled().iter())
                .map(|source| source.namespace)
                .collect(),
            namespaces: OnceLock::new(),
            background: OnceLock::new(),
            absent: RwLock::default(),
        }
    }

    fn namespaces(&self) -> &HashMap<String, Namespace> {
        self.namespaces.get_or_init(|| {
            (declarations(&self.environment.roots).into_iter())
                .map(|d| {
                    let namespace = Namespace {
                        path: d.path,
                        read: OnceLock::new(),
                    };
                    (d.name, namespace)
                })
                .collect()
        })
    }

    /// What each module root holds for the top-level name `top`: whether a stub package, a
    /// package or a module of that name is there decides where its declarations come from.
    fn probes(&self, top: &str) -> EnvironmentReads {
        let mut seen = EnvironmentReads::default();
        for root in &self.environment.roots {
            for name in [format!("{top}-stubs"), top.to_owned(), format!("{top}.pyi")] {
                let path = root.path.join(name);
                let now = Seen::at(&path);
                seen.insert(path, now);
            }
        }
        seen
    }

    fn read(&self, top: &str, namespace: &Namespace) -> (OwnedStubTable, EnvironmentReads) {
        let mut seen = self.probes(top);
        let background = (self.background).get_or_init(|| Background::embedded(&self.bundled));
        let rows = namespace_rows(background, top, &namespace.path, &mut seen);
        (OwnedStubTable::parse(&rows.join("\n")), seen)
    }
}

impl EnvironmentRows for EnvironmentStore {
    fn rows(&self, top: &str) -> Option<&OwnedStubTable> {
        if let Some(namespace) = self.namespaces().get(top) {
            let (rows, _) = (namespace.read).get_or_init(|| self.read(top, namespace));
            return Some(rows);
        }
        let known = (self.absent.read()).is_ok_and(|absent| absent.contains_key(top));
        if !known {
            let probes = self.probes(top);
            if let Ok(mut absent) = self.absent.write() {
                absent.entry(top.to_owned()).or_insert(probes);
            }
        }
        None
    }

    fn takes(&self, source: &str) -> bool {
        self.environment.takes(source)
    }

    fn reads(&self) -> EnvironmentReads {
        let mut reads = EnvironmentReads::default();
        for namespace in self.namespaces.get().into_iter().flat_map(HashMap::values) {
            if let Some((_, seen)) = namespace.read.get() {
                reads.extend(seen);
            }
        }
        for seen in (self.absent.read().iter()).flat_map(|absent| absent.values()) {
            reads.extend(seen);
        }
        reads
    }
}
