//! The tests, fixtures and marks pytest finds in a module, told without importing it.

mod collect;
mod filter;
#[cfg(test)]
mod tests;

use crate::SemanticModel;
use heki_ast::{LineIndex, ParsedModule};
use heki_env::declared::fnmatch_case;
use serde::{Deserialize, Serialize};

pub use filter::{PytestFilterExpr, ThreeValued};

/// The names by which pytest knows test classes and functions, its settings `python_classes` and
/// `python_functions`: the start of a name, or a glob for all of it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PytestConventions {
    pub python_classes: Vec<String>,
    pub python_functions: Vec<String>,
}

impl Default for PytestConventions {
    fn default() -> Self {
        Self {
            python_classes: vec!["Test".to_owned()],
            python_functions: vec!["test".to_owned()],
        }
    }
}

impl PytestConventions {
    fn matches_class(&self, name: &str) -> bool {
        matches_any(&self.python_classes, name)
    }

    fn matches_function(&self, name: &str) -> bool {
        matches_any(&self.python_functions, name)
    }
}

fn matches_any(options: &[String], name: &str) -> bool {
    options.iter().any(|option| {
        name.starts_with(option.as_str())
            || option.contains(['*', '?', '[']) && fnmatch_case(name, option)
    })
}

/// A function that a decorator named `fixture` makes a fixture.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PytestFixture {
    /// The name tests ask for it by: that of the function, or the `name` of the decorator.
    pub name: String,
    /// `function`, `class`, `module`, `package` or `session`, the first one also for a scope that
    /// is computed.
    pub scope: String,
    /// Also for an `autouse` that is computed.
    pub autouse: bool,
    /// Tests run once for each of its `params`. Also when these may be among unpacked options.
    pub has_params: bool,
    pub is_async: bool,
    /// The line of its first decorator.
    pub first_line: u32,
    /// The line of its `def`.
    pub def_line: u32,
    /// The fixtures it asks for.
    pub dependencies: Vec<String>,
    /// The ports from 1 on that its body writes out for a server: `port=8080`, or the second part
    /// of an address given to `bind` and the like.
    pub fixed_ports: Vec<u16>,
}

/// A test function, or a test method with the class it runs in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PytestTestItem {
    /// What follows the path of the file in its node id, without the id of a case: `test_a`,
    /// `TestB::TestC::test_d`.
    pub node_path: String,
    pub is_async: bool,
    /// A method of a `unittest.TestCase`.
    pub is_unittest: bool,
    /// The line of its first decorator.
    pub first_line: u32,
    /// The line of its `def`.
    pub def_line: u32,
    /// How many cases the `parametrize` marks of the function, its classes and the module make of
    /// it, 1 without any. Each value of a fixture with `params` makes as many again, which is not
    /// counted: [`PytestModule::may_have_case_ids`] tells of it.
    pub static_cases: usize,
    /// `static_cases` may be wrong, or the ids of the cases are computed: the values of a
    /// `parametrize` are not written out in it, or a decorator is not read.
    pub has_dynamic_parametrize: bool,
    /// The fixtures it asks for by its arguments and by `usefixtures`.
    pub fixtures: Vec<String>,
}

/// What pytest finds in a module ([`SemanticModel::pytest_module`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PytestModule {
    /// In the order of the source, a method that a class inherits in the place of its `def`.
    pub tests: Vec<PytestTestItem>,
    /// Those of the module and of its classes.
    pub fixtures: Vec<PytestFixture>,
    /// The `pytest_*` names of the module.
    pub hooks: Vec<String>,
    /// Code of this module may change what pytest collects, here or, from a `conftest.py` or a
    /// plugin, in other files: it has or may have a hook that does (a star import may bring one),
    /// calls `add_marker`, or runs a loop when it is imported.
    pub has_dynamic_collection: bool,
    /// pytest may collect tests that are not in `tests`: a class of the module derives from one of
    /// another, a name of a test is imported or computed, or names are bound by `setattr` or
    /// `globals()`.
    pub may_hold_unlisted_tests: bool,
    /// A test may have marks that are not in `all_marks`, or attributes that are not in
    /// `keywords`: it has a decorator, a mark or a case that comes from another module.
    pub has_unread_marks: bool,
    /// A test may have an id in brackets: it is parametrized, or asks for a fixture that has
    /// `params` or is of another module.
    pub may_have_case_ids: bool,
    /// The marks that every test of the module has by its `pytestmark`, sorted.
    pub module_marks: Vec<String>,
    /// Every mark the module names anywhere, sorted, and those pytest gives to a `parametrize`
    /// without values when there may be one.
    pub all_marks: Vec<String>,
    /// The attributes its test functions get, by which `-k` finds them too, sorted.
    pub keywords: Vec<String>,
    /// It has an `assert`, or calls a method named like those of `unittest.TestCase` or one of
    /// `pytest.raises`, `warns`, `deprecated_call` and `fail`.
    pub has_assertion: bool,
}

impl PytestModule {
    /// Whether `-m` with this expression selects the tests of the module.
    ///
    /// `allow_absence_pruning` says that no `conftest.py` and no plugin gives tests of the module
    /// marks of its own. Without it no mark is known to be absent.
    pub fn eval_mark_expr(
        &self,
        expr: &PytestFilterExpr,
        allow_absence_pruning: bool,
    ) -> ThreeValued {
        let knows_all = allow_absence_pruning && self.knows_all_tests();
        expr.eval(&|mark| {
            let is_in = |marks: &[String]| marks.iter().any(|known| known == mark);
            if is_in(&self.module_marks) {
                ThreeValued::True
            } else if knows_all && !is_in(&self.all_marks) {
                ThreeValued::False
            } else {
                ThreeValued::Unknown
            }
        })
    }

    /// Whether `-k` with this expression selects the tests of the module, the file `rel_path`, a
    /// POSIX path relative to pytest's root directory.
    ///
    /// No `conftest.py` and no plugin may give the tests marks or keywords of its own, nor ids by an
    /// `autouse` fixture with `params`.
    pub fn eval_keyword_expr(&self, rel_path: &str, expr: &PytestFilterExpr) -> ThreeValued {
        let path = rel_path.to_lowercase();
        let knows_all = self.knows_all_tests() && !self.may_have_case_ids;
        expr.eval(&|keyword| {
            let keyword = keyword.to_lowercase();
            let finds = |name: &str| name.to_lowercase().contains(&keyword);
            let in_any = |names: &[String]| names.iter().any(|name| finds(name));
            // The directories and the file are keywords one by one from pytest 8 on.
            if path.split('/').any(finds) || in_any(&self.module_marks) {
                ThreeValued::True
            } else if knows_all
                && !finds(&path)
                && !in_any(&self.all_marks)
                && !in_any(&self.keywords)
                && !self.tests.iter().any(|test| finds(&test.node_path))
            {
                ThreeValued::False
            } else {
                ThreeValued::Unknown
            }
        })
    }

    /// Whether every test of the module is listed, with every mark a decorator or `pytestmark`
    /// gives it.
    fn knows_all_tests(&self) -> bool {
        !(self.has_dynamic_collection || self.may_hold_unlisted_tests || self.has_unread_marks)
    }
}

impl SemanticModel {
    /// The tests, fixtures and marks pytest finds in `module`, the module the model was built from,
    /// under its default settings. `lines` is the index of its source.
    pub fn pytest_module(&self, module: &ParsedModule, lines: &LineIndex) -> PytestModule {
        self.pytest_module_with(module, lines, &PytestConventions::default())
    }

    /// [`Self::pytest_module`] under the names of `conventions`.
    ///
    /// The import of the module is read statement by statement. What stands under a condition
    /// counts as if it holds, so a listed test may be missing in a run, and a run may skip the
    /// module as a whole. The bodies of `if TYPE_CHECKING:` and `if __name__ == "__main__":` do not
    /// run. A name that a statement binds again stands for the last one.
    ///
    /// pytest may collect more than is listed only where a flag says so, but for three things.
    /// Doctests are not listed. An imported subclass of `unittest.TestCase` is not told of when
    /// neither its name nor that of a class derived from it has `test` in it. And another module may
    /// put tests into this one.
    pub fn pytest_module_with(
        &self,
        module: &ParsedModule,
        lines: &LineIndex,
        conventions: &PytestConventions,
    ) -> PytestModule {
        collect::collect(self, module, lines, conventions)
    }
}
