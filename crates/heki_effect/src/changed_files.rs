//! Files of the project that changed together: their declarations put in place at once, and each
//! file summarized against them.

use crate::resolver::{Completed, DeclPasses, EarlierPass, Placed};
use crate::{
    DeclKeys, FileSummary, ModuleInput, ProjectIndex, UnreadModule, module_precedence, summary,
};
use heki_kb::{EffectiveEcosystemKb, EffectiveSoundnessKb};
use rayon::prelude::*;
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

/// The text of a module, parsed when an analysis asks for it: a caller with many texts keeps few
/// of them parsed.
pub trait ModuleText: Sync {
    fn module_name(&self) -> &str;
    /// The length of the text, by which the largest are analyzed first.
    fn size(&self) -> usize;
    fn with_input<T: Send>(&self, read: impl FnOnce(&ModuleInput<'_>) -> T) -> T;
}

impl ModuleText for ModuleInput<'_> {
    fn module_name(&self) -> &str {
        &self.module_name
    }

    fn size(&self) -> usize {
        self.source.len()
    }

    fn with_input<T: Send>(&self, read: impl FnOnce(&ModuleInput<'_>) -> T) -> T {
        read(self)
    }
}

/// What a file of the project is now.
pub enum FileNow<'a, M> {
    Text(M),
    /// A module heki knows nothing about: it cannot read the file.
    Unread(&'a UnreadModule),
    /// No file any more.
    Gone,
}

impl<M: ModuleText> FileNow<'_, M> {
    fn module(&self) -> Option<&str> {
        match self {
            Self::Text(text) => Some(text.module_name()),
            Self::Unread(module) => Some(&module.module_name),
            Self::Gone => None,
        }
    }
}

/// What the declarations of files put in place changed ([`ProjectIndex::redeclare`]).
pub struct Redeclared {
    /// What the declarations answer differently now: a file whose summary or check read none of
    /// it stands.
    pub changed: DeclKeys,
    /// For each file, in their order, its new local summary, which [`ProjectIndex::update_file`]
    /// takes (`None` for a file that is gone).
    pub files: Vec<Option<FileSummary>>,
    /// Whether pass 1 of a module changed otherwise than by its places.
    pub restructured: bool,
    /// The declarations as they were, when they answered otherwise.
    before: Option<EarlierPass>,
}

impl Redeclared {
    /// Note in [`Self::changed`] the classes whose place in the families of the project changed
    /// with the files at `paths`, which `index` still holds as they were. It follows the bases of
    /// every class, so it is left to the updates some check of the state before asked for
    /// ([`crate::ClassFamilies::asked`]).
    pub fn note_families(&mut self, index: &ProjectIndex, paths: &[&Path], decls: &DeclPasses) {
        let decls = decls.completed();
        let before = self.before.take().map(|before| before.whole(decls));
        let families = index.changed_families(paths, &self.files, before.as_ref(), decls);
        self.changed.extend(families);
    }

    /// [`Self::changed`], [`Self::files`], and [`Self::restructured`].
    pub fn into_parts(self) -> (DeclKeys, Vec<Option<FileSummary>>, bool) {
        (self.changed, self.files, self.restructured)
    }
}

/// The file that defines a module.
enum Owner<'a> {
    /// The changed file of this place.
    Changed(usize),
    /// A file of the index that did not change.
    Held(&'a FileSummary),
}

/// What is known of a changed text. The parts made before the modules changed with it are in
/// place stand when they read nothing that those changed.
struct Known {
    structure: Placed,
    completed: Option<Completed>,
    summary: Option<FileSummary>,
}

impl Known {
    fn completed(&self) -> &Completed {
        (self.completed.as_ref()).expect("every text is completed in the second step")
    }
}

/// What `make` gives for each of `texts` with its place, in their order, made side by side. The
/// largest texts are taken first: one can take as long as many others, and the last one to be
/// done holds up all of them.
fn of_each<M: ModuleText, T: Sync, R: Send>(
    texts: &[(&M, T)],
    make: impl Fn(usize, &M, &T) -> R + Sync,
) -> Vec<R> {
    let mut order: Vec<usize> = (0..texts.len()).collect();
    order.sort_by_key(|&at| std::cmp::Reverse(texts[at].0.size()));
    let mut made: Vec<(usize, R)> = (order.into_iter().par_bridge())
        .map(|at| (at, make(at, texts[at].0, &texts[at].1)))
        .collect();
    made.sort_unstable_by_key(|(at, _)| *at);
    made.into_iter().map(|(_, made)| made).collect()
}

impl ProjectIndex {
    /// Put the declarations of the changed `files`, each named once, in place in `decls`
    /// together, and summarize each file against them. The index still holds their earlier
    /// summaries: [`Self::update_file`] and [`Self::remove_file`] take the new ones, in any
    /// order.
    ///
    /// Pass 1 of a module is a function of its text, its completed declarations of its text and
    /// pass 1, and its summary of its text and the completed declarations: never of another
    /// module's completion or summary. So each step is made for all files side by side, against
    /// the step before of all of them, and gives what a full build gives.
    ///
    /// Most texts a change reaches declare what they did. All three steps of a text are then
    /// made while it is parsed, against the declarations before, and what read nothing that
    /// changed is kept.
    pub fn redeclare<M: ModuleText>(
        &self,
        files: &[(&Path, FileNow<'_, M>)],
        kb: &EffectiveEcosystemKb,
        soundness: Option<&EffectiveSoundnessKb>,
        decls: &mut DeclPasses,
    ) -> Redeclared {
        let summarize = |input: &ModuleInput<'_>, decls: &DeclPasses, completed: &Completed| {
            summary::summarize_module(
                input,
                decls.completed(),
                kb,
                soundness,
                completed.own(),
                true,
                self.contracts.as_deref(),
                self.opt_in,
            )
        };
        let owners = self.owners(files);
        // The changed texts, each with whether its file defines its module.
        let texts: Vec<(&M, bool)> = (files.iter().enumerate())
            .filter_map(|(at, (_, now))| {
                let FileNow::Text(text) = now else {
                    return None;
                };
                let owner = &owners[text.module_name()];
                let owns = matches!(owner, Some(Owner::Changed(owner)) if *owner == at);
                Some((text, owns))
            })
            .collect();
        let others: Vec<(Placed, Completed)> = (owners.iter())
            .filter_map(|(name, owner)| match owner {
                Some(Owner::Changed(at)) => match &files[*at].1 {
                    FileNow::Unread(module) => Some(decls.known(FileSummary::unread(module).decls)),
                    _ => None,
                },
                Some(Owner::Held(file)) => Some(decls.known(Arc::clone(&file.decls))),
                None => Some(decls.gone(name)),
            })
            .collect();

        let held = &*decls;
        let mut known = of_each(&texts, |_, text, owns| {
            text.with_input(|input| {
                let structure = held.structure(input, *owns, kb);
                let completed =
                    (structure.stays()).then(|| held.complete(input, &structure, *owns, kb));
                let summary = (completed.as_ref().filter(|c| c.stays()))
                    .map(|completed| summarize(input, held, completed));
                Known {
                    structure,
                    completed,
                    summary,
                }
            })
        });
        let structures = (known.iter().map(|k| &k.structure)).chain(others.iter().map(|(s, _)| s));
        let restructured = structures.clone().any(Placed::restructures);
        let changed = decls.restructure(structures);

        let held = &*decls;
        let completed = of_each(&texts, |at, text, owns| {
            let Known {
                structure,
                completed,
                ..
            } = &known[at];
            let stands = (completed.as_ref()).is_some_and(|c| !c.reads.intersects(&changed));
            (!stands).then(|| text.with_input(|input| held.complete(input, structure, *owns, kb)))
        });
        for (known, completed) in known.iter_mut().zip(completed) {
            if completed.is_some() {
                (known.completed, known.summary) = (completed, None);
            }
        }
        let modules = (known.iter().map(|k| (&k.structure, k.completed())))
            .chain(others.iter().map(|(s, c)| (s, c)));
        let (changed, before) = decls.put_completed(modules, changed);

        let held = &*decls;
        let summaries = of_each(&texts, |at, text, _| {
            let summary = known[at].summary.as_ref();
            let stands = summary.is_some_and(|s| !s.decl_reads.intersects(&changed));
            (!stands)
                .then(|| text.with_input(|input| summarize(input, held, known[at].completed())))
        });
        let mut summaries =
            (known.into_iter().zip(summaries)).map(|(known, summary)| summary.or(known.summary));
        let files = (files.iter())
            .map(|(_, now)| match now {
                FileNow::Text(_) => summaries.next().flatten(),
                FileNow::Unread(module) => Some(FileSummary::unread(module)),
                FileNow::Gone => None,
            })
            .collect();
        Redeclared {
            changed,
            files,
            restructured,
            before,
        }
    }

    /// The modules the changed `files` were and are, by name, each with the file that defines it
    /// now ([`module_precedence`]); `None` when no file does any more.
    fn owners<'a, M: ModuleText>(
        &'a self,
        files: &'a [(&'a Path, FileNow<'a, M>)],
    ) -> BTreeMap<&'a str, Option<Owner<'a>>> {
        let path_of = |owner: &Owner<'a>| -> &'a Path {
            match owner {
                Owner::Changed(at) => files[*at].0,
                Owner::Held(file) => &file.path,
            }
        };
        let mut owners: BTreeMap<&str, Option<Owner<'_>>> = BTreeMap::new();
        for (path, now) in files {
            let was = self.files.get(*path).map(|held| held.module_name.as_str());
            owners.extend(was.into_iter().chain(now.module()).map(|name| (name, None)));
        }
        let mut offer = |name: &str, file: Owner<'a>| {
            if let Some(owner) = owners.get_mut(name)
                && (owner.as_ref()).is_none_or(|owner| {
                    module_precedence(path_of(owner)) < module_precedence(path_of(&file))
                })
            {
                *owner = Some(file);
            }
        };
        for (at, (_, now)) in files.iter().enumerate() {
            if let Some(name) = now.module() {
                offer(name, Owner::Changed(at));
            }
        }
        let mut changed: Vec<&Path> = files.iter().map(|(path, _)| *path).collect();
        changed.sort_unstable();
        for file in self.files.values() {
            if changed.binary_search(&file.path.as_path()).is_err() {
                offer(&file.module_name, Owner::Held(file));
            }
        }
        owners
    }
}

#[cfg(test)]
mod tests;
