//! Which code asks: production code runs without the tests, test code with both.

use super::ProjectDecls;
use crate::FuncKey;
use serde::{Deserialize, Serialize};

/// The code that asks what a project name holds (R1). A test module's stores and patches
/// ([`super::ModuleDecls::test_module`]) run only while the test runner runs the tests, never in
/// production, so they bind the name again for the code of test modules alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Asker {
    /// The code of a module that is no test module, and every fact of the declarations.
    Production,
    /// The code of a test module.
    Tests,
}

impl Asker {
    /// The code of a module that is a test module as `test_module` says.
    pub fn of(test_module: bool) -> Self {
        if test_module {
            Self::Tests
        } else {
            Self::Production
        }
    }
}

impl ProjectDecls {
    /// The code `function` is in.
    pub fn asker_of(&self, function: &FuncKey) -> Asker {
        Asker::of((self.module(&function.module)).is_some_and(|m| m.test_module))
    }
}
