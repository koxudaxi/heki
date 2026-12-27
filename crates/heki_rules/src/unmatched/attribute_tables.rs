//! What the parts of an attribute table do besides naming members the classes have.

use crate::CheckContext;
use crate::mut_rules::{ContractTarget, DictKeys};
use crate::selector::{ATTRIBUTES, Part};
use heki_env::glob::AnyGlob;

/// The alternatives of the brace groups of an `attributes` glob, as written (their first form).
/// Each names members by itself, as a scope's alternatives do ([`unmatched_names`]): one naming
/// none is a misspelt name the others hide.
pub(super) fn alternatives(glob: Option<&str>, names_some: impl Fn(&AnyGlob) -> bool) -> Vec<Part> {
    let listed = glob
        .and_then(heki_env::glob::alternatives)
        .filter(|listed| listed.len() > 1);
    let names_some = |form: &String| AnyGlob::new(form).is_ok_and(|glob| names_some(&glob));
    (listed.into_iter().flatten().enumerate())
        .map(|(position, mut forms)| Part {
            at: (ATTRIBUTES, position),
            used: forms.iter().any(names_some),
            text: forms.swap_remove(0),
        })
        .collect()
}

/// Mark in `removed` the `exclude` entries of the table `targets` were read from that leave out a
/// constant `__dict__` key the code writes on an object of unknown class, which the table's glob
/// names though no class may have it ([`DictKeys`]). A table of any kind may leave it out: the
/// contracts that share the table share its entries.
pub(super) fn mark_left_out_keys<'t>(
    cx: &CheckContext<'_>,
    targets: impl Iterator<Item = &'t ContractTarget>,
    removed: &mut [bool],
) {
    if removed.iter().all(|&removed| removed) {
        return;
    }
    let keys = DictKeys::on_unknown_objects(cx);
    for target in targets {
        for (entry, removed) in target.exclude.iter().zip(&mut *removed) {
            *removed |= keys.left_out(target, entry);
        }
    }
}
