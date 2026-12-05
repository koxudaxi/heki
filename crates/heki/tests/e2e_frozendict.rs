//! The builtin `frozendict` (Python 3.15) end to end through the real binary: the key and value
//! types its annotation and its constructor give, `frozendict(d)` as a shallow copy (a later
//! change of `d` leaves it as it was, a change of a mutable value it holds is a change of `d`'s
//! value too), and `fd |= other`, which binds `fd` to a new mapping and changes no object in
//! place, unlike `dict |=`.

mod common;

use common::Project;
use serde_json::Value;

fn reports(p: &Project, select: &str) -> Vec<(String, u64, String)> {
    let (code, stdout, stderr) = p.check(&["--select", select, "--output-format", "json"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    (diags.iter())
        .map(|d| {
            (
                d["rule_code"].as_str().unwrap().to_owned(),
                d["line"].as_u64().unwrap(),
                d["message"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

fn inspect(p: &Project, symbol: &str) -> Value {
    let (code, stdout, stderr) = p.heki(&["inspect", symbol, "--output-format", "json"]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    serde_json::from_str(&stdout).unwrap()
}

/// The parameters whose objects the function changes, with the slots it changes.
fn changed_params(inspected: &Value) -> Vec<(String, Vec<String>)> {
    (inspected["changes"]["params"].as_array().unwrap().iter())
        .map(|c| {
            let slots = c["slots"].as_array().unwrap();
            let slots = slots.iter().map(|s| s.as_str().unwrap().to_owned());
            (c["param"].as_str().unwrap().to_owned(), slots.collect())
        })
        .collect()
}

const TYPES: &str = r#"import time


class Client:
    def get(self, url):
        time.sleep(1)


async def by_values(clients: frozendict[str, Client]):
    for c in clients.values():
        c.get("u")


async def by_item(clients: frozendict[str, Client]):
    clients["a"].get("u")


async def by_items(clients: frozendict[str, Client]):
    for _, c in clients.items():
        c.get("u")


async def by_keys(clients: frozendict[Client, int]):
    for c in clients:
        c.get("u")


async def built_by_keyword():
    fd = frozendict(a=Client())
    fd["a"].get("u")


async def built_from_dict():
    fd = frozendict({"a": Client()})
    for c in fd.values():
        c.get("u")


async def unknown_values(clients: frozendict):
    for c in clients.values():
        c.get("u")
"#;

#[test]
fn frozendict_annotation_and_constructor_give_key_and_value_types() {
    let p = Project::new("frozendict_types");
    p.write("types.py", TYPES);
    let lines: Vec<u64> = (reports(&p, "EFF101").into_iter())
        .map(|(_, line, _)| line)
        .collect();
    // The values, an item, the pairs, the keys, and what the constructor is given by keyword or
    // as a dict; a bare `frozendict` annotation gives no value type.
    assert_eq!(lines, vec![11, 15, 20, 25, 30, 36], "{lines:?}");
}

const COPIES: &str = r#"def shares_values(options: dict[str, list[str]], base: str):
    result = frozendict(options)
    result["bases"].append(base)
    return result


def later_change(options: dict[str, list[str]]):
    result = frozendict(options)
    options["bases"] = []
    return result


def copied_back(options: frozendict[str, list[str]], base: str):
    result = dict(options)
    result["bases"].append(base)
    return result
"#;

#[test]
fn frozendict_of_a_dict_is_a_shallow_copy() {
    let p = Project::new("frozendict_copies");
    p.write("copies.py", COPIES);
    let found = reports(&p, "MUT115");
    let claims: Vec<(u64, bool)> = (found.iter())
        .map(|(_, line, message)| (*line, !message.contains("may share")))
        .collect();
    // A change of a list the copy holds is a change of the list `options` holds, and copying an
    // exact `frozendict` back into a dict shares its values the same way. Storing a new value in
    // `options` after the copy changes nothing below it.
    assert_eq!(claims, vec![(3, true), (15, true)], "{found:#?}");
    assert!(found[0].2.contains("`frozendict(...)`"), "{found:#?}");

    let shares = inspect(&p, "copies.shares_values");
    assert_eq!(
        changed_params(&shares),
        vec![("options".to_owned(), vec![r#"["bases"]"#.to_owned()])]
    );
    // The copy is a new object: what `later_change` stores into `options` is not in it.
    let later = inspect(&p, "copies.later_change");
    assert_eq!(later["returns"]["origins"]["new"], true, "{later:#}");
    assert_eq!(later["returns"]["origins"]["params"], serde_json::json!([]));
}

const REBINDS: &str = r#"from functools import cache


@cache
def frozen(g) -> frozendict[str, int]:
    return frozendict(a=1)


@cache
def plain(g) -> dict[str, int]:
    return {"a": 1}


def use(g):
    x = frozen(g)
    x |= {"b": 2}
    y = plain(g)
    y |= {"b": 2}


def merged_frozen(a: frozendict[str, int]):
    b = a
    a |= {"y": 2}
    return a, b


def merged_dict(a: dict[str, int]):
    a |= {"y": 2}
    return a
"#;

#[test]
fn frozendict_in_place_or_binds_a_new_mapping() {
    let p = Project::new("frozendict_rebinds");
    p.write("rebinds.py", REBINDS);
    let lines: Vec<u64> = (reports(&p, "MUT114").into_iter())
        .map(|(_, line, _)| line)
        .collect();
    // `y |= ...` changes the cached dict in place; `x |= ...` binds `x` to a new frozendict.
    assert_eq!(lines, vec![18], "{lines:?}");
    assert_eq!(
        changed_params(&inspect(&p, "rebinds.merged_frozen")),
        vec![]
    );
    assert_eq!(
        changed_params(&inspect(&p, "rebinds.merged_dict")),
        vec![("a".to_owned(), vec![])]
    );
}
