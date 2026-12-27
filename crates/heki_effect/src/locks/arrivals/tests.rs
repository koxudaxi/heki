//! What a function's summary holds once the acquisitions its calls bring are joined.

use crate::tests::{build, input, kb};
use crate::{FuncKey, OptInFacts, TypedWrites, analyze_project_for};

/// A call whose argument rules the acquisition out brings nothing: the caller has no lock facts
/// at all, in its body or when iterated, and keeps those it has otherwise.
#[test]
fn a_call_that_brings_no_lock_leaves_no_facts() {
    let source = "import threading
_LOCK = threading.Lock()
_STATE = 0
def take(flag):
    if flag:
        with _LOCK:
            pass
def takes():
    take(True)
def skips():
    take(False)
def skips_when_iterated():
    yield take(False)
def binds():
    global _STATE
    _STATE = 1
    take(False)
";
    let built = build("m.py", source);
    let (modules, typed) = ([input(&built)], TypedWrites::default());
    let index = analyze_project_for(&modules, &[], &kb(), None, None, typed, OptInFacts::ALL);
    let summary = |qualname: &str| {
        let (module, qualname) = ("m".to_owned(), qualname.to_owned());
        index.summary(&FuncKey { module, qualname }).unwrap()
    };
    assert!(!summary("takes").lock_facts().acquires.is_empty());
    assert_eq!(summary("skips").locks, None);
    let iterated = summary("skips_when_iterated").iterated.as_deref();
    assert_eq!(iterated.and_then(|i| i.locks.as_ref()), None);
    let binds = summary("binds").lock_facts();
    assert!(binds.acquires.is_empty() && !binds.rebinds.is_empty());
}
