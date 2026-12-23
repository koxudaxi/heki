//! The structure the import walls are drawn from: the package holding the program, the packages
//! and file roles below it, and the imports between their modules.

use super::WallForm;
use crate::imp_rules::private_owner;
use heki_env::{ImportBoundaryRule, ImportExclusion};
use rustc_hash::FxHashSet;
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

/// The most patterns a key of a wall lists: a maintainer reads it in one breath.
const MAX_PATTERNS: usize = 3;
/// The most modules with an import crossing a wall, and how many imports go the way it allows for
/// each import crossing it.
pub(super) const MAX_CROSSINGS: usize = 3;
const PER_CROSSING: usize = 10;
/// The least modules of a package a wall is about; one with no more may assemble the program.
const SMALL_PACKAGE: usize = 3;
/// The most entry packages of a project: more are features beside each other.
const MAX_ENTRY_PACKAGES: usize = 3;
/// The imports an entry package makes of half the other packages, or of fewer.
const ENTRY_IMPORTS: usize = 20;
const NARROW_ENTRY_IMPORTS: usize = 100;
/// The packages a file name is in to be a role, and the modules of a role that import another.
const ROLE_PACKAGES: usize = 5;
/// The modules of each of two roles with a wall between them, and the imports they make.
const ROLE_MODULES: usize = 10;
const ROLE_IMPORTS: usize = 20;
/// The modules using a foundation (or a third of the others), and the functions it defines.
const FOUNDATION_USERS: usize = 20;
const FOUNDATION_FUNCTIONS: usize = 10;
/// The imports packages make of their own private modules.
const PRIVATE_IMPORTS: usize = 5;
/// The packages holding test code, and the modules in one and in the program it tests.
const TEST_PACKAGES: [&str; 2] = ["tests", "test"];
const TEST_MODULES: usize = 3;
const TESTED_MODULES: usize = 5;

/// The top-level names of scripts and settings beside the program.
const BESIDE_THE_PROGRAM: &str = "scripts script tools benchmarks benchmark bench setup conftest \
                                  fuzz fuzzers release ci docker contrib_docs bin dev evals \
                                  testing_utils docs_src";

/// A module of the project's own code.
#[derive(Default)]
pub(super) struct Module {
    pub name: String,
    /// The functions and methods it defines.
    pub functions: usize,
    /// The other project modules it imports.
    pub imports: BTreeSet<String>,
}

/// A wall the structure shows.
#[derive(Debug, PartialEq)]
pub(super) struct Shown {
    pub form: WallForm,
    /// The pattern of the package or the role it is about, and those its message names beside it.
    pub about: String,
    pub besides: Vec<String>,
    pub rule: ImportBoundaryRule,
    /// The modules whose imports it judges.
    pub modules: usize,
    /// The imports going the way it allows, the modules using a foundation, or the test modules.
    pub evidence: usize,
    /// How many imports cross it, each of one module by another.
    pub crossings: usize,
}

/// The positions of an importing module and the module it imports.
type Import = (usize, usize);

/// The modules of a package or a role, the imports of them by others, and those they make.
#[derive(Default)]
struct Group {
    members: Vec<usize>,
    incoming: Vec<Import>,
    outgoing: Vec<Import>,
}

pub(super) struct Structure<'a> {
    /// The package nearly every module is in; empty when the program has several at the top.
    pub root: String,
    /// The dotted parts of `root`.
    depth: usize,
    /// The program's modules, by name.
    pub modules: Vec<&'a Module>,
    imports: Vec<Import>,
    imported: FxHashSet<usize>,
    /// The names of the test modules, which are no part of the program.
    tests: &'a [String],
}

/// The first `parts` dotted parts of `name`.
fn head(name: &str, parts: usize) -> &str {
    let end = name.match_indices('.').nth(parts - 1);
    end.map_or(name, |(end, _)| &name[..end])
}

fn is_below(name: &str, package: &str) -> bool {
    (name.strip_prefix(package)).is_some_and(|rest| rest.starts_with('.'))
}

fn distinct<T: Ord>(items: impl Iterator<Item = T>) -> usize {
    items.collect::<BTreeSet<T>>().len()
}

/// The wall no import crosses before one few cross, then the one with the most evidence.
fn best(walls: Vec<Shown>) -> Option<Shown> {
    let order = |w: &Shown| (w.crossings > 0, Reverse(w.evidence));
    walls.into_iter().min_by_key(order)
}

impl<'a> Structure<'a> {
    /// The structure of `modules`, sorted by name, beside the test modules `tests`.
    pub(super) fn of(modules: &'a [Module], tests: &'a [String]) -> Self {
        let beside = |top: &str| BESIDE_THE_PROGRAM.split(' ').any(|name| name == top);
        let mut program: Vec<&Module> = modules.iter().collect();
        program.retain(|m| !beside(head(&m.name, 1)));
        let (mut root, mut depth) = (String::new(), 0);
        // The package with six of ten modules is the root, and so is one below it that holds
        // nearly everything (`src.app`).
        loop {
            let mut below: BTreeMap<&str, usize> = BTreeMap::new();
            for m in program.iter().filter(|m| m.name != root) {
                *below.entry(head(&m.name, depth + 1)).or_default() += 1;
            }
            let most = below
                .into_iter()
                .max_by_key(|&(name, n)| (n, Reverse(name)));
            let share = if depth == 0 { 60 } else { 97 };
            let Some((child, _)) = most.filter(|(_, n)| 100 * n >= share * program.len()) else {
                break;
            };
            if depth > 0 && !program.iter().any(|m| is_below(&m.name, child)) {
                break;
            }
            depth += 1;
            program.retain(|m| head(&m.name, depth) == child);
            root = child.to_owned();
        }
        let names = program.iter().enumerate();
        let at: BTreeMap<&str, usize> = names.map(|(i, m)| (m.name.as_str(), i)).collect();
        let mut imports = Vec::new();
        for (i, m) in program.iter().enumerate() {
            let known = m.imports.iter().filter_map(|name| at.get(name.as_str()));
            imports.extend(known.map(|&j| (i, j)));
        }
        Self {
            imported: imports.iter().map(|&(_, b)| b).collect(),
            root,
            depth,
            modules: program,
            imports,
            tests,
        }
    }

    fn name(&self, module: usize) -> &'a str {
        &self.modules[module].name
    }

    /// The package or module directly below the root a module is in.
    fn unit(&self, module: usize) -> &'a str {
        head(self.name(module), self.depth + 1)
    }

    /// Whether a module is directly below the root, where a program is assembled.
    fn is_shallow(&self, module: usize) -> bool {
        self.unit(module) == self.name(module)
    }

    fn below_root(&self, pattern: &str) -> String {
        match self.depth {
            0 => pattern.to_owned(),
            _ => format!("{}.{pattern}", self.root),
        }
    }

    fn functions(&self, group: &Group) -> usize {
        let functions = |&m: &usize| self.modules[m].functions;
        group.members.iter().map(functions).sum()
    }

    /// The groups `of` puts the modules in, by name.
    fn groups(&self, of: impl Fn(usize) -> Option<&'a str>) -> BTreeMap<&'a str, Group> {
        let mut groups: BTreeMap<&str, Group> = BTreeMap::new();
        for module in 0..self.modules.len() {
            if let Some(name) = of(module) {
                groups.entry(name).or_default().members.push(module);
            }
        }
        for &(a, b) in self.imports.iter().filter(|&&(a, b)| of(a) != of(b)) {
            if let Some(name) = of(a) {
                groups.entry(name).or_default().outgoing.push((a, b));
            }
            if let Some(name) = of(b) {
                groups.entry(name).or_default().incoming.push((a, b));
            }
        }
        groups
    }

    /// At most one wall of each form.
    pub(super) fn walls(&self) -> Vec<Shown> {
        let units = self.groups(|m| Some(self.unit(m)));
        let file = |m: usize| (!self.is_shallow(m)).then(|| self.name(m).rsplit('.').next())?;
        let files = self.groups(file);
        let role = |m: usize| file(m).filter(|r| files[r].members.len() >= ROLE_PACKAGES);
        let roles = self.groups(role);
        let entry = best(self.entry_packages(&units));
        let layer = best(self.role_layers(&roles, role));
        let foundation = best(self.foundations(&units));
        [
            entry,
            layer,
            foundation,
            self.private_modules(),
            self.test_package(),
        ]
        .into_iter()
        .flatten()
        .collect()
    }

    /// The private modules, when each is imported only inside the package that owns it.
    fn private_modules(&self) -> Option<Shown> {
        // A private module of the top package is the whole package's.
        let owned = self.imports.iter().filter_map(|&(a, b)| {
            let owner = private_owner(self.name(b)).filter(|owner| owner.contains('.'))?;
            Some((self.name(a), owner))
        });
        let (inside, crossing): (Vec<_>, Vec<_>) =
            owned.partition(|&(importer, owner)| importer == owner || is_below(importer, owner));
        let kept = crossing.is_empty() && inside.len() >= PRIVATE_IMPORTS;
        kept.then(|| Shown {
            form: WallForm::Private,
            about: "private modules".to_owned(),
            besides: Vec::new(),
            rule: ImportBoundaryRule {
                forbid_imports: vec!["<private>".to_owned()],
                ..ImportBoundaryRule::default()
            },
            modules: self.modules.len(),
            evidence: inside.len(),
            crossings: 0,
        })
    }

    /// The test package beside the root package. Its imports are not looked at: the trial finds
    /// the program's imports of it.
    fn test_package(&self) -> Option<Shown> {
        if self.depth == 0 || self.modules.len() < TESTED_MODULES {
            return None;
        }
        let modules = |top: &str| self.tests.iter().filter(|t| head(t, 1) == top).count();
        let (top, evidence) = (TEST_PACKAGES.map(|top| (top, modules(top))).into_iter())
            .find(|&(_, n)| n >= TEST_MODULES)?;
        let about = format!("{top}.*");
        let exclude = self.tests_inside().into_iter();
        Some(Shown {
            form: WallForm::Tests,
            rule: ImportBoundaryRule {
                importers: Some(vec![self.below_root("*")]),
                exclude: exclude.map(ImportExclusion::Importers).collect(),
                forbid_imports: vec![about.clone()],
                ..ImportBoundaryRule::default()
            },
            about,
            besides: Vec::new(),
            modules: self.modules.len(),
            evidence,
            crossings: 0,
        })
    }

    /// Patterns of the test code inside the root package: each test package and each test module
    /// beside the code by its name, when they are few. Of more, the names test packages have, and
    /// the modules are left out.
    fn tests_inside(&self) -> Vec<String> {
        let (mut packages, mut names, mut modules) =
            (BTreeSet::new(), BTreeSet::new(), BTreeSet::new());
        for test in self.tests.iter().filter(|t| is_below(t, &self.root)) {
            let parts: Vec<&str> = test.split('.').collect();
            let below = &parts[self.depth..];
            match below.iter().position(|part| TEST_PACKAGES.contains(part)) {
                Some(at) => {
                    packages.insert(format!("{}.*", parts[..=self.depth + at].join(".")));
                    let anywhere = if at == 0 { "" } else { "*." };
                    names.insert(self.below_root(&format!("{anywhere}{}.*", below[at])));
                }
                None => {
                    modules.insert(test.clone());
                }
            }
        }
        if packages.len() + modules.len() <= MAX_PATTERNS {
            packages.extend(modules);
            return packages.into_iter().collect();
        }
        let few = packages.len() <= MAX_PATTERNS;
        (if few { packages } else { names }).into_iter().collect()
    }

    /// The packages only the modules assembling the program import, each importing the rest: the
    /// root package, and modules at the top or in a small package that the layer does not import.
    fn entry_packages(&self, units: &BTreeMap<&'a str, Group>) -> Vec<Shown> {
        let mut found = Vec::new();
        for (unit, group) in units {
            let imported: FxHashSet<usize> = group.outgoing.iter().map(|&(_, b)| b).collect();
            let assembles = |a: usize| {
                let is_small = units[self.unit(a)].members.len() <= SMALL_PACKAGE;
                self.name(a) == self.root
                    || (self.is_shallow(a) || is_small) && !imported.contains(&a)
            };
            let mut assembling: BTreeSet<usize> = BTreeSet::new();
            let mut crossing = Vec::new();
            for &(a, _) in &group.incoming {
                if assembles(a) {
                    assembling.insert(a);
                } else {
                    crossing.push(a);
                }
            }
            let name = |&a: &usize| self.name(a).to_owned();
            let besides: Vec<String> = assembling.iter().map(name).collect();
            let mut forward = group.outgoing.clone();
            forward.retain(|(_, b)| !assembling.contains(b));
            let evidence = forward.len();
            let reached = distinct(forward.iter().map(|&(_, b)| self.unit(b)));
            let modules = self.modules.len() - group.members.len() - besides.len();
            // Migrations and scripts, which nothing imports, are no layer.
            let used = group.members.iter().filter(|m| self.imported.contains(m));
            if group.members.len() < SMALL_PACKAGE
                || reached < 2
                || distinct(forward.iter().map(|(a, _)| a)) < 3
                || evidence < 5
                || modules < 5
                || 5 * used.count() < group.members.len()
                || distinct(crossing.iter()) > MAX_CROSSINGS
                || evidence < PER_CROSSING * crossing.len()
                || besides.len() >= MAX_PATTERNS
            {
                continue;
            }
            let layer = format!("{unit}.*");
            let exclude = std::iter::once(&layer).chain(&besides).cloned();
            let wall = Shown {
                form: WallForm::Entry,
                rule: ImportBoundaryRule {
                    importers: (self.depth > 0).then(|| vec![self.below_root("*")]),
                    exclude: exclude.map(ImportExclusion::Importers).collect(),
                    forbid_imports: vec![layer.clone()],
                    ..ImportBoundaryRule::default()
                },
                about: layer,
                besides,
                modules,
                evidence,
                crossings: crossing.len(),
            };
            found.push((wall, 2 * reached >= units.len() - 1));
        }
        if found.len() > MAX_ENTRY_PACKAGES {
            return Vec::new();
        }
        found.retain(|(wall, is_wide)| {
            wall.evidence >= NARROW_ENTRY_IMPORTS || *is_wide && wall.evidence >= ENTRY_IMPORTS
        });
        found.into_iter().map(|(wall, _)| wall).collect()
    }

    /// The roles that never import the roles importing them.
    fn role_layers(
        &self,
        roles: &BTreeMap<&'a str, Group>,
        role: impl Fn(usize) -> Option<&'a str>,
    ) -> Vec<Shown> {
        let mut found = Vec::new();
        for (low, group) in roles {
            // The modules of each other role that import this one, and those of this one that
            // import it back: one for each import.
            let mut others: BTreeMap<&str, (Vec<usize>, Vec<usize>)> = BTreeMap::new();
            for &(a, _) in &group.incoming {
                if let Some(up) = role(a) {
                    others.entry(up).or_default().0.push(a);
                }
            }
            for &(a, b) in &group.outgoing {
                if let Some(up) = role(b) {
                    others.entry(up).or_default().1.push(a);
                }
            }
            let mut above: Vec<_> = others.into_iter().collect();
            above.sort_by_key(|(_, (importers, _))| Reverse(importers.len()));
            let mut crossing: BTreeSet<usize> = BTreeSet::new();
            above.retain(|(up, (importers, back))| {
                let with_back: BTreeSet<usize> = crossing.iter().chain(back).copied().collect();
                let is_above = roles[up].members.len() >= ROLE_MODULES
                    && importers.len() >= ROLE_IMPORTS.max(PER_CROSSING * back.len())
                    && distinct(importers.iter()) >= ROLE_PACKAGES
                    && with_back.len() <= MAX_CROSSINGS;
                if is_above {
                    crossing = with_back;
                }
                is_above
            });
            above.truncate(MAX_PATTERNS);
            let modules = group.members.len();
            if modules < ROLE_MODULES || self.functions(group) < modules || above.is_empty() {
                continue;
            }
            let pattern = |role: &str| self.below_root(&format!("*.{role}"));
            let besides: Vec<String> = above.iter().map(|(up, _)| pattern(up)).collect();
            found.push(Shown {
                form: WallForm::Role,
                about: pattern(low),
                rule: ImportBoundaryRule {
                    importers: Some(vec![pattern(low)]),
                    forbid_imports: besides.clone(),
                    ..ImportBoundaryRule::default()
                },
                besides,
                modules,
                evidence: above
                    .iter()
                    .map(|(_, (importers, _))| importers.len())
                    .sum(),
                crossings: above.iter().map(|(_, (_, back))| back.len()).sum(),
            });
        }
        found
    }

    /// The packages many modules use and that import at most two other places.
    fn foundations(&self, units: &BTreeMap<&'a str, Group>) -> Vec<Shown> {
        let mut found = Vec::new();
        for (unit, group) in units {
            let users = distinct(group.incoming.iter().map(|(a, _)| a));
            // How many imports each other package makes of this one, and those of it by this one.
            let mut others: BTreeMap<&str, (usize, Vec<Import>)> = BTreeMap::new();
            for &(a, _) in &group.incoming {
                others.entry(self.unit(a)).or_default().0 += 1;
            }
            let using = others.len();
            for &(a, b) in &group.outgoing {
                others.entry(self.unit(b)).or_default().1.push((a, b));
            }
            let (mut crossing, mut besides, mut covered) = (Vec::new(), Vec::new(), 0);
            let mut is_layered = true;
            for (other, (back, imports)) in others {
                let importing = imports.iter().map(|&(a, _)| a);
                if back > 0 {
                    is_layered &= back >= PER_CROSSING * imports.len()
                        || distinct(importing.clone()) <= MAX_CROSSINGS && users >= PER_CROSSING;
                    crossing.extend(importing);
                } else if distinct(imports.iter().map(|(_, b)| b)) == 1 {
                    besides.push(self.name(imports[0].1).to_owned());
                    covered += 1;
                } else {
                    besides.push(format!("{other}.*"));
                    covered += units[other].members.len();
                }
            }
            let modules = group.members.len();
            if modules < SMALL_PACKAGE
                || users < 5
                || using < 3
                || users < FOUNDATION_USERS && 3 * users < self.modules.len() - modules
                || self.functions(group) < FOUNDATION_FUNCTIONS
                || !is_layered
                || distinct(crossing.iter()) > MAX_CROSSINGS
                || users < PER_CROSSING * crossing.len()
                || 3 * covered > self.modules.len()
                || besides.len() >= MAX_PATTERNS
            {
                continue;
            }
            let layer = format!("{unit}.*");
            let everything = match self.depth {
                0 => "<project>".to_owned(),
                _ => self.below_root("*"),
            };
            found.push(Shown {
                form: WallForm::Foundation,
                rule: ImportBoundaryRule {
                    importers: Some(vec![layer.clone()]),
                    forbid_imports: vec![everything],
                    allow_imports: std::iter::once(&layer).chain(&besides).cloned().collect(),
                    ..ImportBoundaryRule::default()
                },
                about: layer,
                besides,
                modules,
                evidence: users,
                crossings: crossing.len(),
            });
        }
        found
    }
}
