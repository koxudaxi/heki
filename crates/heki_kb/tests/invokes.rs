//! The partial rows of `[[invokes]]`: what each says, and which calls find them.

use heki_kb::{EffectiveEcosystemKb, StubLayers};

#[test]
fn a_partial_row_says_one_thing_of_each_argument_as_typeshed_names_it() {
    let kb = EffectiveEcosystemKb::load_builtin(&[]).unwrap();
    assert!(kb.partly_invoked.len() > 100);
    for row in kb.partly_invoked.values() {
        assert_eq!(kb.stubs().canonical(&row.symbol), row.symbol);
        assert!(!row.values.is_empty() && !row.lazy, "{row:?}");
        for value in &row.values {
            assert!(value.calls != !value.methods.is_empty(), "{row:?}");
            assert!(value.arg.is_some() || value.param.is_some(), "{row:?}");
            assert!(value.calls || !(value.awaits || value.hands_on || value.own || value.text));
            assert_eq!(value.beside, None, "{row:?}");
            let others = value.rest || value.receiver || value.returns_read;
            assert!(!others && value.item_methods.is_empty(), "{row:?}");
            let (class, method) = row.symbol.rsplit_once('.').unwrap();
            let Some(positions) = kb.stubs().positions(class, method) else {
                continue;
            };
            let mut names = positions.found.split('\t').skip(1).filter(|n| *n != "/");
            let at = names.position(|n| Some(n) == value.param.as_deref());
            if let (Some(at), Some(arg)) = (at, value.arg) {
                assert_eq!(at, usize::from(arg), "{row:?}");
            }
        }
    }
}

#[test]
fn a_call_has_the_rows_of_the_definition_it_reaches() {
    let kb = EffectiveEcosystemKb::load_builtin(&[]).unwrap();
    let rows =
        |symbol: &str| -> Vec<bool> { kb.runs_of(symbol).iter().map(|row| row.partial).collect() };
    assert_eq!(rows("re.sub"), [true]);
    assert_eq!(rows("json.JSONDecoder"), [true]);
    assert_eq!(rows("asyncio.Task.add_done_callback"), [true]);
    assert_eq!(rows("asyncio.BaseEventLoop.add_reader"), [true]);
    assert_eq!(rows("dataclasses.replace"), [false, true]);
    assert_eq!(rows("collections.defaultdict"), [false]);
    assert!(rows("time.sleep").is_empty() && rows("time").is_empty());
    // No exact claim reads a row that is not complete.
    assert_eq!(kb.invoked("re.sub"), None);
    assert!((kb.invoked("dataclasses.replace")).is_some_and(|row| !row.partial));
}

#[test]
fn iter_calls_its_first_argument_only_beside_a_sentinel() {
    let kb = EffectiveEcosystemKb::load_builtin(&[]).unwrap();
    let values = &kb.invoked("builtins.iter").unwrap().values;
    let calls = |at: Option<u8>, positional: usize| {
        (values.iter()).any(|v| v.calls && v.names(at, None) && v.holds_for(positional))
    };
    assert!(calls(Some(0), 2) && !calls(Some(0), 1));
    // What `**options` holds is at no position and has no known keyword.
    assert!(!calls(None, 2));
}
