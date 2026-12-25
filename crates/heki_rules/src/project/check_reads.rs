//! What the check of each file read of the declarations, and how a run keeps it.

use crate::allowance_uses::par;
use heki_effect::DeclKeys;
use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};
use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, PoisonError};

/// What the check of each file read of the declarations ([`DeclKeys`]). A check reads
/// about every module and class of the project, so the keys would grow with the number of files
/// times the number of declarations: every key is numbered once, and a file keeps the numbers of
/// the keys its check read.
#[derive(Debug, Default)]
pub struct CheckReads {
    /// Key ids by the hash of the key, and the hashes by id. Checks running side by side
    /// number their keys into it.
    ids: Mutex<(FxHashMap<u64, u32>, Vec<u64>)>,
    files: FxHashMap<PathBuf, KeySet>,
}

impl CheckReads {
    /// The ids of `keys`, giving each key read for the first time the next id.
    pub fn intern(&self, keys: &DeclKeys) -> KeySet {
        let read = {
            let mut table = self.ids.lock().unwrap_or_else(PoisonError::into_inner);
            let (ids, hashes) = &mut *table;
            (keys.hashes().iter())
                .map(|&hash| {
                    *ids.entry(hash).or_insert_with(|| {
                        hashes.push(hash);
                        (hashes.len() - 1) as u32
                    })
                })
                .collect()
        };
        KeySet::new(read)
    }

    pub fn insert(&mut self, path: PathBuf, read: KeySet) {
        self.files.insert(path, read);
    }

    /// Count `read` as read by the check of `path` too.
    pub fn extend(&mut self, path: &Path, read: &KeySet) {
        if let Some(kept) = self
            .files
            .get_mut(path)
            .filter(|kept| **kept != KeySet::All)
        {
            *kept = KeySet::new([kept.ids(), read.ids()].concat());
        }
    }

    pub fn remove(&mut self, path: &Path) {
        self.files.remove(path);
    }

    /// Every file with a recorded check.
    pub fn paths(&self) -> impl Iterator<Item = &PathBuf> {
        self.files.keys()
    }

    /// The files whose latest check read a key of `change` (a key no check read has no id),
    /// and those whose reads were not recorded, when `change` is not empty.
    pub fn reading<'a>(&'a self, change: &DeclKeys) -> impl Iterator<Item = &'a PathBuf> + 'a {
        let table = self.ids.lock().unwrap_or_else(PoisonError::into_inner);
        let changed: Vec<u32> = (change.hashes().iter())
            .filter_map(|hash| table.0.get(hash).copied())
            .collect();
        let any = !change.is_empty();
        self.files
            .iter()
            .filter(move |(_, read)| match read {
                KeySet::All => any,
                read => changed.iter().any(|&id| read.contains(id)),
            })
            .map(|(path, _)| path)
    }

    /// What the latest check of the file at `path` read; `None` when its reads were not
    /// recorded or it has no check. The tests of the checks ask it.
    pub fn keys_of(&self, path: &Path) -> Option<DeclKeys> {
        let read = self.files.get(path)?;
        if *read == KeySet::All {
            return None;
        }
        let table = self.ids.lock().unwrap_or_else(PoisonError::into_inner);
        let hashes = read.ids().into_iter().map(|id| table.1[id as usize]);
        Some(DeclKeys::from_hashes(hashes.collect()))
    }

    /// The reads that were recorded, as a run keeps them.
    pub fn kept(&self) -> KeptReads {
        let table = self.ids.lock().unwrap_or_else(PoisonError::into_inner);
        let hashes = &table.1;
        let recorded: Vec<(&PathBuf, &KeySet)> = (self.files.iter())
            .filter(|(_, read)| **read != KeySet::All)
            .collect();
        let readers: Vec<AtomicU32> = hashes.iter().map(|_| AtomicU32::new(0)).collect();
        par::each(&recorded, |(_, read)| {
            for id in read.ids() {
                readers[id as usize].fetch_add(1, Ordering::Relaxed);
            }
        });
        let readers: Vec<u32> = readers.into_iter().map(AtomicU32::into_inner).collect();
        let mut order: Vec<u32> = (0..hashes.len() as u32)
            .filter(|&id| readers[id as usize] > 0)
            .collect();
        order.sort_unstable_by_key(|&id| (Reverse(readers[id as usize]), hashes[id as usize]));
        let mut places = vec![0; hashes.len()];
        for (place, &id) in (0..).zip(&order) {
            places[id as usize] = place;
        }
        let kept = |read: &KeySet| {
            let read = read.ids().into_iter().map(|id| places[id as usize]);
            let read = KeySet::new(read.collect()).ids();
            let first = (0..).zip(&read).take_while(|(n, place)| n == *place);
            let all_before = first.count();
            KeptKeys {
                all_before: all_before as u32,
                others: read[all_before..].to_vec(),
            }
        };
        KeptReads {
            keys: order.iter().map(|&id| hashes[id as usize]).collect(),
            files: par::each(&recorded, |(path, read)| ((*path).clone(), kept(read)))
                .into_iter()
                .collect(),
        }
    }

    /// The numbers of the keys a run kept, with no file, and what each file's check read.
    pub fn restored(kept: KeptReads) -> (Self, FxHashMap<PathBuf, KeySet>) {
        let ids = kept.keys.iter().zip(0..).map(|(&hash, id)| (hash, id));
        let reads = Self {
            ids: Mutex::new((ids.collect(), kept.keys)),
            files: FxHashMap::default(),
        };
        let files = par::each(kept.files, |(path, read)| {
            let ids = (0..read.all_before).chain(read.others).collect();
            (path, KeySet::new(ids))
        });
        (reads, files.into_iter().collect())
    }
}

/// What the checks of a run read of the declarations, as its state keeps it: every key once, the
/// keys most checks read first. Under a contract that follows the imports of the project each
/// check reads the keys of all of them, so a file has the number of the first keys it read.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct KeptReads {
    /// The hashes of the keys ([`DeclKeys::hashes`]).
    keys: Vec<u64>,
    /// None for a file whose reads were not recorded.
    files: BTreeMap<PathBuf, KeptKeys>,
}

/// The places in [`KeptReads::keys`] of what one check read.
#[derive(Debug, Serialize, Deserialize)]
struct KeptKeys {
    /// It read each key before this place.
    all_before: u32,
    /// The places of the others, sorted.
    others: Vec<u32>,
}

/// A set of key ids: a bitset when that is smaller (a check that read most keys), else the
/// sorted ids. `All` is every key, for a check whose reads were not recorded (a restored one a
/// run without recording made): any change of the declarations may change it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeySet {
    Sparse(Box<[u32]>),
    Dense(Box<[u64]>),
    All,
}

impl KeySet {
    pub fn new(mut ids: Vec<u32>) -> Self {
        let words = ids.iter().max().map_or(0, |&max| max as usize / 64 + 1);
        if words * 2 < ids.len() {
            let mut bits = vec![0u64; words];
            for id in ids {
                bits[id as usize / 64] |= 1 << (id % 64);
            }
            Self::Dense(bits.into_boxed_slice())
        } else {
            ids.sort_unstable();
            ids.dedup();
            Self::Sparse(ids.into_boxed_slice())
        }
    }

    fn contains(&self, id: u32) -> bool {
        match self {
            Self::Sparse(ids) => ids.binary_search(&id).is_ok(),
            Self::Dense(bits) => bits
                .get(id as usize / 64)
                .is_some_and(|w| w & (1 << (id % 64)) != 0),
            Self::All => true,
        }
    }

    /// The ids of the set, and none for [`Self::All`].
    fn ids(&self) -> Vec<u32> {
        match self {
            Self::Sparse(ids) => ids.to_vec(),
            Self::Dense(bits) => {
                let mut ids =
                    Vec::with_capacity(bits.iter().map(|w| w.count_ones() as usize).sum());
                for (i, &word) in bits.iter().enumerate() {
                    let mut left = word;
                    while left != 0 {
                        ids.push((i * 64) as u32 + left.trailing_zeros());
                        left &= left - 1;
                    }
                }
                ids
            }
            Self::All => Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use heki_effect::KeyKind;

    #[test]
    fn the_unknown_key_set_is_read_by_every_change() {
        let mut reads = CheckReads::default();
        reads.insert(PathBuf::from("all.py"), KeySet::All);
        reads.insert(PathBuf::from("none.py"), KeySet::new(Vec::new()));
        let none: Vec<&PathBuf> = reads.reading(&DeclKeys::default()).collect();
        assert!(none.is_empty(), "{none:?}");
        let mut change = DeclKeys::default();
        change.insert(KeyKind::Module, "pkg.never_read");
        let reading: Vec<&PathBuf> = reads.reading(&change).collect();
        assert_eq!(reading, [&PathBuf::from("all.py")]);
        assert_eq!(reads.keys_of(Path::new("all.py")), None);
        assert_eq!(
            reads.keys_of(Path::new("none.py")),
            Some(DeclKeys::default())
        );
    }

    #[test]
    fn key_sets_hold_exactly_their_ids_in_either_form() {
        let cases: [(&[u32], bool); 5] = [
            (&[], false),
            (&[7], false),
            (&[3, 900, 41], false),
            (&[0, 1, 2, 63, 64, 5], true),
            (&[130, 2, 129, 128, 70, 71, 4], true),
        ];
        for (ids, dense) in cases {
            let set = KeySet::new(ids.to_vec());
            assert_eq!(matches!(set, KeySet::Dense(_)), dense, "{ids:?}");
            for id in 0..1000 {
                assert_eq!(set.contains(id), ids.contains(&id), "{ids:?} {id}");
            }
        }
        // The set of a check whose reads were not recorded holds every id and lists none.
        assert!((0..1000).all(|id| KeySet::All.contains(id)));
        assert_eq!(KeySet::All.ids(), Vec::<u32>::new());
    }

    /// The kept form names the keys most files read first, drops the keys no check reads any
    /// more, and gives each file back what it read.
    #[test]
    fn kept_reads_give_each_file_back_what_it_read() {
        let keys = |names: &[&str]| {
            let mut keys = DeclKeys::default();
            for name in names {
                keys.insert(KeyKind::Module, name);
            }
            keys
        };
        let files = [
            ("a.py", keys(&["one", "two", "three"])),
            ("b.py", keys(&["one", "two", "four"])),
            ("c.py", keys(&["one", "two"])),
            ("d.py", keys(&[])),
        ];
        let mut reads = CheckReads::default();
        reads.insert(PathBuf::from("a.py"), reads.intern(&keys(&["gone"])));
        reads.insert(PathBuf::from("all.py"), KeySet::All);
        for (path, read) in &files {
            reads.insert(PathBuf::from(path), reads.intern(read));
        }
        let kept = reads.kept();
        assert_eq!(kept.keys.len(), 4);
        let of = |path: &str| {
            let read = &kept.files[Path::new(path)];
            (read.all_before, read.others.len())
        };
        assert_eq!(
            files
                .each_ref()
                .map(|(p, _)| of(p))
                .iter()
                .map(|k| k.0 as usize + k.1)
                .collect::<Vec<_>>(),
            [3, 3, 2, 0]
        );
        assert_eq!(of("c.py"), (2, 0));
        let (mut again, sets) = CheckReads::restored(kept);
        assert_eq!(sets.len(), files.len(), "the unknown reads are not kept");
        for (path, read) in sets {
            again.insert(path, read);
        }
        for (path, read) in files {
            assert_eq!(again.keys_of(Path::new(path)), Some(read), "{path}");
        }
        let reading: Vec<&PathBuf> = again.reading(&keys(&["four", "gone"])).collect();
        assert_eq!(reading, [Path::new("b.py")]);
    }
}
