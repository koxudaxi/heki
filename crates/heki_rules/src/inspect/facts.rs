//! `heki inspect --project`: one record of facts per scope of a file (function, method, lambda,
//! module body), for project tests that check who reads, writes, and calls what. The facts are
//! those of the summaries, built with every access a contract could name kept
//! ([`crate::project::Facts::Project`]): each record reads its own file's summaries and the final
//! summaries of the functions its calls run, so a file's records are written while its IR is
//! held and need no other file's.

use crate::ModuleUnit;
use heki_ast::{LineIndex, Span};

use heki_effect::{
    Access, AccessKind, CallSite, EffectSummary, FileSummary, FuncKey, ProjectIndex,
    TypedFieldWrite, TypedFieldWriteSite, Unresolved, UnresolvedWriteSite, WriteKind,
    func_qualname, initializes_own_self,
};
use heki_ir::small::SmallSet;
use rustc_hash::{FxHashMap, FxHashSet};
use serde::Serialize;
use std::collections::BTreeSet;

/// The format of the records, which every record names: a preview until it is frozen as
/// `facts-1`.
pub const FACTS_SCHEMA: &str = "facts-preview-1";

/// The facts of one scope.
#[derive(Debug, Serialize)]
pub struct ScopeFacts {
    /// [`FACTS_SCHEMA`].
    pub schema: &'static str,
    /// `module.qualname`: `pkg.mod.Class.method`, `pkg.mod.<module>` for the module body,
    /// `pkg.mod.f.<locals>.<lambda>` for a lambda.
    pub fqn: String,
    pub module: String,
    pub qualname: String,
    /// The file, relative to the project root.
    pub path: String,
    /// The line of the definition (1 for the module body).
    pub line: u32,
    /// The lines of the other definitions of the same name in the scope that holds it (a
    /// property's setter, sibling lambdas, a `def` in each branch of an `if`): heki keeps one
    /// set of facts for them, and each fact's `at` says where it is.
    pub other_lines: Vec<u32>,
    pub reads: Reads,
    pub writes: Writes,
    /// The calls of the scope's own body, in the order of the code: one entry per project
    /// function a call may run, and one per library function it calls.
    pub calls: Vec<CallFact>,
    /// The attributes read, called, or written on objects heki cannot tie to a class.
    pub unresolved: Vec<UnresolvedAccess>,
}

#[derive(Debug, Serialize)]
pub struct Reads {
    /// The scope's own reads of attributes of project classes.
    pub attrs: Vec<AttrRead>,
    /// The scope's own reads of names of project modules: its own module's globals, names it
    /// imports, and names read through a module object.
    pub globals: Vec<NameAccess>,
}

#[derive(Debug, Serialize)]
pub struct Writes {
    /// The writes of attributes of project classes: the scope's own (`direct`, with `at`), and
    /// those the functions its calls run make (`via`, the first calls on the way).
    pub attrs: Vec<AttrWrite>,
    /// The scope's own writes of names of project modules: through a module object, or of a
    /// name it declares `global`.
    pub globals: Vec<NameAccess>,
}

/// A place in the scope's file.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct At {
    pub line: u32,
    /// The byte column, 1-based.
    pub column: u32,
}

#[derive(Debug, Serialize)]
pub struct AttrRead {
    /// The full name of the class.
    pub class: String,
    pub attr: String,
    /// `direct_attr`, `get_attr`, `has_attr`, or `dict_direct`.
    pub kind: &'static str,
    /// The read is through the class object (`Order.KIND`, `cls.KIND`).
    pub class_object: bool,
    /// The object is typed with a project protocol declaring the attribute, and `class` is
    /// one of the classes implementing it.
    pub through_protocol: bool,
    /// The constant keys the scope looks up in the value (`order.meta.get("a")`), empty when it
    /// reads no entry of it, and `null` when it may read any.
    pub keys: Option<SmallSet<String>>,
    pub at: At,
}

#[derive(Debug, Serialize)]
pub struct AttrWrite {
    pub class: String,
    pub attr: String,
    /// How it is written: `direct_attr`, `attr_delete`, `container_mut`, ...
    pub kind: &'static str,
    /// The constant key of the entry written in the container the attribute holds
    /// (`obj.extras["init"] = v`).
    pub key: Option<String>,
    /// The written object is one under construction.
    pub fresh: bool,
    /// The scope's own write.
    pub direct: bool,
    /// Where the scope's own write is.
    pub at: Option<At>,
    /// For a write the scope's calls make: each call whose function makes or reaches it.
    pub via: Vec<CallFact>,
}

#[derive(Debug, Serialize)]
pub struct NameAccess {
    /// The module whose namespace holds the name.
    pub module: String,
    pub name: String,
    pub at: At,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct CallFact {
    /// The full name of the project function, or the library function heki resolved the
    /// call to (`sqlite3.Connection.commit`).
    pub callee: String,
    pub library: bool,
    /// How many project functions the call may run (1 for a library call).
    pub candidates: usize,
    pub at: At,
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct UnresolvedAccess {
    // The fields order the accesses: by place first, as the code reads.
    pub at: At,
    /// The attribute or method name.
    pub name: String,
    /// `read`, `call`, or `write`.
    pub access: &'static str,
}

/// The records of the scopes of the file of `unit`, a file of the index, in the order of their
/// definitions.
pub fn file_facts(index: &ProjectIndex, unit: &ModuleUnit<'_>) -> Vec<ScopeFacts> {
    let input = &unit.input;
    let file =
        (index.files().get(&input.path)).expect("every parsed file of the project is indexed");
    let lines = unit.placing_lines();
    let at = |span: Span| {
        let (line, column) = lines.line_col(span.start);
        At { line, column }
    };
    // Every site of a caller, those of the objects its calls return (where a generator's body
    // runs) included: `calls` lists the calls themselves.
    let mut sites: FxHashMap<&FuncKey, Vec<&CallSite>> = FxHashMap::default();
    for site in &file.call_sites {
        sites.entry(&site.caller).or_default().push(site);
    }
    let mut recorded: FxHashMap<FuncKey, usize> = FxHashMap::default();
    let mut out: Vec<ScopeFacts> = Vec::new();
    for f in &input.ir.functions {
        let key = FuncKey {
            module: input.module_name.clone(),
            qualname: func_qualname(f).to_owned(),
        };
        // The file's own summaries: a stub beside its module (`m.pyi` and `m.py`) defines the
        // same names, and the index answers a name with the module's file.
        let (Some(summary), Some(local)) =
            (file.functions.get(&key), file.local_functions.get(&key))
        else {
            continue;
        };
        // Definitions of one name (a property's setter, sibling lambdas, a `def` in each branch
        // of an `if`) share one summary: one record, with the lines of the others.
        if let Some(&first) = recorded.get(&key) {
            out[first].other_lines.push(definition_line(lines, f));
            continue;
        }
        recorded.insert(key.clone(), out.len());
        let sites = sites.get(&key).map_or(&[][..], Vec::as_slice);
        let scope = Scope {
            index,
            file,
            key: &key,
            at: &at,
        };
        out.push(ScopeFacts {
            schema: FACTS_SCHEMA,
            fqn: key.fqn(),
            line: definition_line(lines, f),
            other_lines: Vec::new(),
            reads: Reads {
                attrs: scope.attr_reads(local),
                globals: scope.names(|k| {
                    matches!(k, AccessKind::OwnGlobalRead | AccessKind::NamespaceRead(_))
                }),
            },
            writes: Writes {
                attrs: scope.attr_writes(summary, local, sites),
                globals: scope.names(|k| matches!(k, AccessKind::NamespaceWrite(_))),
            },
            calls: scope.calls(sites),
            unresolved: scope.unresolved(local),
            path: input.rel_path.clone(),
            module: key.module,
            qualname: key.qualname,
        });
    }
    out
}

/// The line a scope is defined at: the `def` or `lambda`, after its decorators.
fn definition_line(lines: &LineIndex, f: &heki_ir::IrFunction) -> u32 {
    lines.line(f.undecorated.start)
}

/// What the records of one scope read.
struct Scope<'s> {
    index: &'s ProjectIndex,
    file: &'s FileSummary,
    key: &'s FuncKey,
    at: &'s dyn Fn(Span) -> At,
}

impl<'s> Scope<'s> {
    fn attr_reads(&self, local: &EffectSummary) -> Vec<AttrRead> {
        let mut out: Vec<AttrRead> = (local.typed_field_read_sites.iter())
            .map(|r| AttrRead {
                class: r.class_qualname.clone(),
                attr: r.attr.clone(),
                kind: r.kind.as_str(),
                class_object: r.class_object,
                through_protocol: r.through_protocol,
                keys: r.entries.keys().cloned(),
                at: (self.at)(r.span),
            })
            .collect();
        out.sort_by(|a, b| (&a.at, &a.class, &a.attr).cmp(&(&b.at, &b.class, &b.attr)));
        out
    }

    /// The scope's own writes, each at its place, then each write its calls reach with the
    /// calls whose functions make or reach it.
    fn attr_writes(
        &self,
        summary: &EffectSummary,
        local: &EffectSummary,
        sites: &[&CallSite],
    ) -> Vec<AttrWrite> {
        let mut own: Vec<&TypedFieldWriteSite> = local.typed_field_write_sites.own.iter().collect();
        own.sort_by_key(|s| (s.place.span.start, &s.class_qualname, &s.attr));
        // Freshness as the summary's facts have it, so an initializer's write of `self` is one
        // record, fresh, and not also an indirect one.
        let initializes = initializes_own_self(self.key, summary, 1);
        let mut out: Vec<AttrWrite> = own
            .iter()
            .map(|s| AttrWrite {
                class: s.class_qualname.clone(),
                attr: s.attr.clone(),
                kind: s.kind.as_str(),
                key: s.key.clone(),
                fresh: s.fresh_in(initializes),
                direct: true,
                at: Some((self.at)(s.place.span)),
                via: Vec::new(),
            })
            .collect();
        let made_here: FxHashSet<WriteIn<'_>> = own
            .iter()
            .map(|s| {
                (
                    (s.class_qualname.as_str(), s.attr.as_str(), s.kind),
                    s.fresh_in(initializes),
                )
            })
            .collect();
        let via = self.writes_via(summary, sites);
        // The facts differ in the objects written too, which are not shown.
        let mut reached: BTreeSet<WriteIn<'_>> = BTreeSet::new();
        for w in &summary.typed_field_writes {
            let of = (write_of(w), w.fresh);
            let calls = via.get(&of).cloned().unwrap_or_default();
            let own_only = calls.is_empty() && made_here.contains(&of);
            if own_only || !reached.insert(of) {
                continue;
            }
            out.push(AttrWrite {
                class: w.class_qualname.clone(),
                attr: w.attr.clone(),
                kind: w.kind.as_str(),
                key: None,
                fresh: w.fresh,
                direct: false,
                at: None,
                via: calls.into_iter().collect(),
            });
        }
        out
    }

    /// By write, as the scope keeps it, the scope's calls whose functions make or reach it: the
    /// sites whose callees' changes reach the scope's body ([`ProjectIndex::changes_in_body`]),
    /// a generator's where it is iterated, each with the facts propagation takes from it.
    fn writes_via(
        &self,
        summary: &EffectSummary,
        sites: &[&CallSite],
    ) -> FxHashMap<WriteIn<'s>, BTreeSet<CallFact>> {
        let mut out: FxHashMap<WriteIn<'s>, BTreeSet<CallFact>> = FxHashMap::default();
        for site in sites {
            let callees = site.project_callees();
            let delivered = |callee: &'s EffectSummary| self.index.changes_in_body(site, callee);
            let summarized = (callees.iter())
                .filter_map(|bc| Some((bc, delivered(self.index.summary(&bc.callee)?)?)));
            for (bc, facts) in summarized {
                let call = CallFact {
                    callee: bc.callee.fqn(),
                    library: false,
                    candidates: callees.len(),
                    at: (self.at)(site.span),
                };
                for w in &facts.typed_field_writes {
                    let (_, fresh) = w.in_caller(self.key, summary, bc);
                    let calls = out.entry((write_of(w), fresh)).or_default();
                    calls.insert(call.clone());
                }
            }
        }
        out
    }

    fn names(&self, kind: impl Fn(AccessKind) -> bool) -> Vec<NameAccess> {
        let accesses = self.file.external_accesses.get(self.key);
        let mut out: Vec<NameAccess> = (accesses.into_iter().flatten())
            .filter(|a| kind(a.kind))
            .filter_map(|a| {
                let (module, name) = a.name.split_once(':')?;
                Some(NameAccess {
                    module: module.to_owned(),
                    name: name.to_owned(),
                    at: (self.at)(a.span),
                })
            })
            .collect();
        out.sort_by(|a, b| (&a.at, &a.module, &a.name).cmp(&(&b.at, &b.module, &b.name)));
        out.dedup_by(|a, b| (&a.at, &a.module, &a.name) == (&b.at, &b.module, &b.name));
        out
    }

    fn calls(&self, sites: &[&CallSite]) -> Vec<CallFact> {
        let calls = sites.iter().filter(|s| s.made_by.is_none());
        let project = calls.flat_map(|site| {
            let callees = site.project_callees();
            callees.iter().map(move |bc| CallFact {
                callee: bc.callee.fqn(),
                library: false,
                candidates: callees.len(),
                at: (self.at)(site.span),
            })
        });
        let accesses = self.file.external_accesses.get(self.key);
        let library = (accesses.into_iter().flatten())
            .filter(|a| a.kind == AccessKind::Call)
            .map(|a| CallFact {
                callee: a.name.clone(),
                library: true,
                candidates: 1,
                at: (self.at)(a.span),
            });
        let mut out: Vec<CallFact> = project.chain(library).collect();
        out.sort_by(|a, b| (&a.at, &a.callee).cmp(&(&b.at, &b.callee)));
        out.dedup();
        out
    }

    fn unresolved(&self, local: &EffectSummary) -> Vec<UnresolvedAccess> {
        let accesses = local
            .unresolved_access_sites
            .iter()
            .map(|s| UnresolvedAccess {
                name: s.name.clone(),
                access: match s.access {
                    Access::Read(_) => "read",
                    Access::Call => "call",
                },
                at: (self.at)(s.span),
            });
        let writes = (local.unresolved_write_sites.iter()).filter_map(|s| self.written(s));
        let mut out: Vec<UnresolvedAccess> = accesses.chain(writes).collect();
        out.sort();
        out.dedup();
        out
    }

    /// A write of an attribute named in the code on an object of unknown class.
    fn written(&self, site: &UnresolvedWriteSite) -> Option<UnresolvedAccess> {
        let Unresolved::Receiver(attr) = &site.what else {
            return None;
        };
        Some(UnresolvedAccess {
            name: attr.clone(),
            access: "write",
            at: (self.at)(site.span),
        })
    }
}

/// A write by class, attribute, and kind: the objects written are not shown.
type WriteOf<'w> = (&'w str, &'w str, WriteKind);

/// A write as a scope keeps it: whether the object written is one under construction there.
type WriteIn<'w> = (WriteOf<'w>, bool);

fn write_of(w: &TypedFieldWrite) -> WriteOf<'_> {
    (w.class_qualname.as_str(), w.attr.as_str(), w.kind)
}

/// Summarize entry keys and whether any whole-container write exists for `(class, attr, kind)`.
pub(super) fn write_entry_keys(
    sites: &heki_effect::TypedWriteSites,
    w: &TypedFieldWrite,
    params: &[String],
) -> (bool, Vec<String>) {
    let entry = |key: &Option<String>, key_from: heki_effect::EntryKey| match (key, key_from) {
        (Some(k), _) => Some(format!("{k:?}")),
        (None, heki_effect::EntryKey::Param(p)) => Some(
            params
                .get(usize::from(p))
                .cloned()
                .unwrap_or_else(|| format!("param#{p}")),
        ),
        (None, heki_effect::EntryKey::Unknown) => Some("?".to_owned()),
        (None, heki_effect::EntryKey::Written) => None,
    };
    let same = |c: &str, a: &str, k| c == w.class_qualname && a == w.attr && k == w.kind;
    let own = (sites.own.iter()).filter(|t| same(&t.class_qualname, &t.attr, t.kind));
    let del = (sites.delegated.iter()).filter(|t| same(&t.class_qualname, &t.attr, t.kind));
    let keys: BTreeSet<String> = (own.clone().filter_map(|t| entry(&t.key, t.key_from)))
        .chain(del.clone().filter_map(|t| entry(&t.key, t.key_from)))
        .collect();
    let passed: FxHashSet<(Span, Option<&str>)> = del
        .clone()
        .filter(|t| t.passed)
        .flat_map(|t| {
            t.origins
                .iter()
                .map(|o| (o.place.span, Some(o.writer.as_str())))
        })
        .collect();
    fn own_id(t: &TypedFieldWriteSite) -> (Span, Option<&str>) {
        (t.place.span, t.via_chain.last().map(|h| h.callee.as_str()))
    }
    let whole = own
        .clone()
        .any(|t| entry(&t.key, t.key_from).is_none() && !passed.contains(&own_id(t)))
        || del.clone().any(|t| {
            entry(&t.key, t.key_from).is_none()
                && t.origins
                    .iter()
                    .any(|o| !passed.contains(&(o.place.span, Some(o.writer.as_str()))))
        });
    (!keys.is_empty() && !whole, keys.into_iter().collect())
}
