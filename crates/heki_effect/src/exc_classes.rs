//! The classes of exceptions: where a class a `raise` or a catalog `raises` row names stands
//! among the others, for the question whether an `except` clause takes it.
//!
//! - **MRO**: a class of the project has the bases its class statement names
//!   ([`ProjectDecls::mro_of`]), each base from outside the project followed by its own MRO in
//!   the typeshed class rows ([`StubLayers::class_mro`]). Any other class has the MRO its class
//!   row lists. The rows list the bases after `object`, so `BaseException`, which derives from
//!   `object` alone, has no row: its MRO is itself. A class placed in neither has none: heki does
//!   not know what it derives from.
//! - **Paths**: a class the module binds by `class` statements on several paths (a platform or
//!   version switch, [`ProjectDecls::other_bases`]) is the class one of them made. Its MRO holds
//!   the classes of each statement's, those on some of them only marked
//!   ([`ON_SOME_PATHS`]).
//! - **Taken**: `except C` takes an exception of class `R` when `C` is on the MRO of `R`, as
//!   CPython's `issubclass` decides it for classes without a `__subclasscheck__`, and may take it
//!   when `C` is on it on some paths ([`mro_takes`]). A class with no MRO is taken by `except
//!   BaseException` only, and is `Unknown` for every other clause.

use crate::handlers::Takes;
use crate::resolver::ProjectDecls;
use heki_kb::StubLayers;

/// The class every exception derives from: its clause takes any exception.
const BASE_EXCEPTION: &str = "builtins.BaseException";

/// The mark of a class on the MRO of some of the class statements of a name only.
const ON_SOME_PATHS: char = '?';

/// Whether `except clause` takes an exception whose class has the MRO `mro` ([`ExcClasses::mro`]),
/// `clause` by fqn.
pub fn mro_takes(clause: &str, mro: Option<&[String]>) -> Takes {
    let entries = || mro.into_iter().flatten();
    if clause == BASE_EXCEPTION || entries().any(|c| c == clause) {
        Takes::Yes
    } else if mro.is_some_and(|mro| !on_some_paths(mro, clause)) {
        Takes::No
    } else {
        Takes::Unknown
    }
}

/// Whether `class` is on the MRO `mro` ([`ExcClasses::mro`]) on some of the paths only.
pub(crate) fn on_some_paths(mro: &[String], class: &str) -> bool {
    mro.iter()
        .any(|c| c.strip_prefix(ON_SOME_PATHS) == Some(class))
}

/// The exception classes heki can place: those of the project and those of the stubs it reads.
#[derive(Clone, Copy)]
pub struct ExcClasses<'a> {
    decls: &'a ProjectDecls,
    stubs: &'a dyn StubLayers,
}

impl<'a> ExcClasses<'a> {
    pub fn new(decls: &'a ProjectDecls, stubs: &'a dyn StubLayers) -> Self {
        Self { decls, stubs }
    }

    /// The classes on the MRO of the class `fqn`, the class first (the order of the others is
    /// not the MRO's when the project's classes derive from library classes), spelled as the
    /// class rows spell the classes from outside the project, or `None` when a class on it is
    /// placed nowhere ([`self`]). The project's classes come from its class hierarchy walk
    /// ([`ProjectDecls::mro_of`]), and each library base from its class row, which lists its
    /// whole MRO ([`Self::library_mro`]): no class is visited twice.
    pub fn mro(&self, fqn: &str) -> Option<Vec<String>> {
        let mut out = self.statement_mro(fqn)?;
        for bases in self.decls.other_bases(fqn) {
            let mut other = vec![fqn.to_owned()];
            for base in bases {
                for c in self.statement_mro(&self.decls.canonical(base))? {
                    if !other.contains(&c) {
                        other.push(c);
                    }
                }
            }
            for c in &mut out {
                if !c.starts_with(ON_SOME_PATHS) && !other.contains(c) {
                    c.insert(0, ON_SOME_PATHS);
                }
            }
            for c in other {
                if !out.iter().any(|o| o.trim_start_matches(ON_SOME_PATHS) == c) {
                    out.push(format!("{ON_SOME_PATHS}{c}"));
                }
            }
        }
        Some(out)
    }

    /// [`Self::mro`] as the last `class` statement of `fqn` makes it.
    fn statement_mro(&self, fqn: &str) -> Option<Vec<String>> {
        if !self.decls.is_project_class(fqn) {
            return self.library_mro(fqn);
        }
        let mut out: Vec<String> = Vec::new();
        for class in self.decls.mro_of(fqn) {
            let outside = if self.decls.is_project_class(&class) || class == "builtins.object" {
                vec![class]
            } else {
                self.library_mro(&class)?
            };
            for c in outside {
                if !out.contains(&c) {
                    out.push(c);
                }
            }
        }
        Some(out)
    }

    /// The MRO of the library class `fqn` as its class row lists it, the class first, or `None`
    /// when the rows hold no class of that name. `BaseException` has no row ([`self`]).
    fn library_mro(&self, fqn: &str) -> Option<Vec<String>> {
        let head = self.stubs.canonical(fqn);
        let root = || (head == BASE_EXCEPTION).then(Vec::new);
        let own = self.stubs.class_mro(fqn).or_else(root)?;
        Some(
            std::iter::once(head)
                .chain(own)
                .map(str::to_owned)
                .collect(),
        )
    }

    /// Whether `except clause` takes an exception of class `raised`, both by fqn.
    pub fn takes(&self, clause: &str, raised: &str) -> Takes {
        mro_takes(self.stubs.canonical(clause), self.mro(raised).as_deref())
    }
}
