//! `heki_soundness` end to end (Milestone M8): the abstract interpreter's transfer functions and
//! every `OPT` rule path, through the real `heki check` binary.
//!
//! Each fixture under `tests/difftest/soundness_e2e_*.py` is checked twice:
//! 1. its `OPT` diagnostics (`--output-format json`) must be exactly the table below, function by
//!    function: the rule, and either the proven-safe edits or the first blocker;
//! 2. CPython must print the same transcript before and after `--fix` with the size-dependent
//!    rules selected (and after `--fix` with only `OPT101` and `OPT102`, whose rewrites are faster
//!    for every input), and a second run finds nothing left to fix.

mod common;

use common::{Project, SIZE_DEPENDENT_RULES, repo_file, run_python};
use serde_json::Value;

/// What one `OPT` diagnostic must say.
#[derive(Debug, Clone, Copy)]
enum V {
    /// Proven safe; the fix's replacement texts, in source order.
    Fix(&'static [&'static str]),
    /// Proven safe, but no automatic edit (`[proven safe; rewrite it by hand]`).
    Hand,
    /// Not proven: the first blocker (`Kind(subject): reason`) starts with this text.
    Blocked(&'static str),
}

/// Expected `OPT` diagnostics of one function (by qualname), in source order.
type Expect = (&'static str, &'static [(&'static str, V)]);

/// The rules whose rewrites are faster for every input: the `--fix` runs select them, and add the
/// size-dependent rules to them.
const ALWAYS_FASTER: &str = "OPT101,OPT102";

fn opt_json(p: &Project, args: &[&str]) -> Vec<Value> {
    // The Soundness lane's rules, by their codes (the size-dependent ones are opt-in):
    // `OPT112` / `OPT113` are Advisory-lane reports (no rewrite, tested in
    // `e2e_v1x_default_rules.rs`) that some fixtures here also trigger.
    let soundness_rules = "OPT101,OPT102,OPT103,OPT110,OPT111,OPT120,OPT121,OPT130";
    let mut all = vec!["--select", soundness_rules, "--output-format", "json"];
    all.extend_from_slice(args);
    let (code, stdout, stderr) = p.check(&all);
    assert!(code == 0 || code == 1, "exit {code}: {stderr}");
    serde_json::from_str(&stdout).unwrap_or_else(|e| panic!("{e}: {stdout}"))
}

fn replacements(d: &Value) -> Vec<String> {
    d["fix"]
        .as_array()
        .map(|edits| {
            edits
                .iter()
                .map(|e| e["replacement"].as_str().unwrap().to_owned())
                .collect()
        })
        .unwrap_or_default()
}

/// The diagnostics of `diags` match `expect` exactly (functions without an entry have none).
fn assert_verdicts(diags: &[Value], expect: &[Expect]) {
    for d in diags {
        let q = d["qualname"].as_str().unwrap();
        assert!(
            expect.iter().any(|(f, _)| *f == q),
            "unexpected diagnostic in `{q}`: {d:#}"
        );
    }
    for (function, want) in expect {
        let got: Vec<&Value> = diags
            .iter()
            .filter(|d| d["qualname"] == *function)
            .collect();
        let rules: Vec<&str> = got
            .iter()
            .map(|d| d["rule_code"].as_str().unwrap())
            .collect();
        let want_rules: Vec<&str> = want.iter().map(|(r, _)| *r).collect();
        assert_eq!(rules, want_rules, "{function}: {got:#?}");
        for (d, (_, v)) in got.iter().zip(want.iter()) {
            let blocker = d["blocker"].as_str();
            match v {
                V::Fix(reps) => {
                    assert_eq!(blocker, None, "{function}: {d:#}");
                    assert_eq!(replacements(d), *reps, "{function}: {d:#}");
                }
                V::Hand => {
                    assert_eq!(blocker, None, "{function}: {d:#}");
                    assert!(d["fix"].is_null(), "{function}: {d:#}");
                    assert!(
                        d["help"]
                            .as_str()
                            .unwrap()
                            .ends_with("[proven safe; rewrite it by hand]"),
                        "{function}: {d:#}"
                    );
                }
                V::Blocked(prefix) => {
                    assert!(d["fix"].is_null(), "{function}: {d:#}");
                    let b = blocker.unwrap_or_else(|| panic!("{function}: no blocker: {d:#}"));
                    assert!(b.starts_with(prefix), "{function}: {b}");
                }
            }
        }
    }
}

/// Verdicts, then CPython equivalence of the `--fix` of [`ALWAYS_FASTER`] and of the one with the
/// size-dependent rules too.
fn check_fixture(name: &str, fixture: &str, expect: &[Expect]) {
    let p = Project::new(name);
    let original = repo_file(fixture);
    p.write("cases.py", &original);
    assert_verdicts(&opt_json(&p, &[]), expect);
    let before = run_python(&p.dir, "cases.py");
    for args in [
        &["--fix"][..],
        &["--fix", "--extend-select", SIZE_DEPENDENT_RULES][..],
    ] {
        p.write("cases.py", &original);
        let (_, _, stderr) = p.check(&[&["--select", ALWAYS_FASTER][..], args].concat());
        assert!(stderr.contains("Fixed "), "{args:?}: {stderr}");
        let fixed = p.read("cases.py");
        assert_eq!(
            before,
            run_python(&p.dir, "cases.py"),
            "{args:?} changed the output:\n{fixed}"
        );
        // Every applicable proven-safe edit was applied; nothing is left for another run.
        let size_dependent = args.len() > 1;
        let left = opt_json(&p, &["--extend-select", SIZE_DEPENDENT_RULES]);
        assert!(
            left.iter().all(|d| d["fix"].is_null()
                || (!size_dependent
                    && !matches!(d["rule_code"].as_str(), Some("OPT101" | "OPT102")))),
            "{args:?}: {left:#?}"
        );
    }
}

const ONE: &str = "x.append(i)";

// ======================================================================== interpreter

const INTERP: &[Expect] = &[
    ("scaled", &[("OPT101", V::Fix(&["x.append(i * factor)"]))]),
    (
        "unary_mix",
        &[(
            "OPT101",
            V::Fix(&["x.extend([-i, ~i, not i, -flag, +f, -f])"]),
        )],
    ),
    ("unary_unknown", &[("OPT101", V::Fix(&["x.append(-p)"]))]),
    (
        "binops",
        &[(
            "OPT101",
            V::Fix(&["x.extend([t, s, b, diff, bits, merged])"]),
        )],
    ),
    (
        "binops_unknown_results",
        &[(
            "OPT101",
            V::Fix(&["out.extend([a, [i] * 2, c, i / 2, i ** 2, i << 1])"]),
        )],
    ),
    ("compares", &[("OPT101", V::Fix(&["x.append(v)"]))]),
    (
        "vowels_seen",
        &[(
            "OPT110",
            V::Fix(&["    vowels_set = set(vowels)\n", "vowels_set"]),
        )],
    ),
    (
        "byte_codes",
        &[(
            "OPT110",
            V::Fix(&["    codes_set = set(codes)\n", "codes_set"]),
        )],
    ),
    (
        "mixed_tuple_probe",
        &[(
            "OPT110",
            V::Fix(&["    allowed_set = set(allowed)\n", "allowed_set"]),
        )],
    ),
    (
        "slices_and_items",
        &[(
            "OPT101",
            V::Fix(&[
                "x.extend([nums[1:], pair[0:1], text[:2], data[1:], nums[0], pair[1], table[\"k\"]])",
            ]),
        )],
    ),
    (
        "unknown_subscripts",
        &[("OPT101", V::Fix(&["x.append(first)"]))],
    ),
    (
        "subscript_writes",
        &[(
            "OPT110",
            V::Fix(&["    allowed_set = set(allowed)\n", "allowed_set"]),
        )],
    ),
    ("Tally.collect", &[("OPT101", V::Fix(&["out.append(i)"]))]),
    (
        "bound_method_alias",
        &[(
            "OPT101",
            V::Blocked("Unique(acc): it may be shared: passed to code heki cannot see"),
        )],
    ),
    (
        "free_variables.<locals>.collect",
        &[(
            "OPT101",
            V::Blocked(
                "Unique(out): it may be shared: stored in a container, attribute, or global",
            ),
        )],
    ),
    (
        "stored_in_global",
        &[(
            "OPT101",
            V::Blocked("Unique(x): it may be shared: stored in a container, attribute, or global"),
        )],
    ),
    (
        "scaled_by_global",
        &[("OPT101", V::Fix(&["x.append(math.floor(i * SCALE))"]))],
    ),
    ("deleted_alias", &[("OPT101", V::Fix(&[ONE]))]),
    (
        "maybe_unbound",
        &[("OPT101", V::Fix(&["x.extend([i, seed])"]))],
    ),
    (
        "long_copy_chain",
        &[(
            "OPT110",
            V::Fix(&["    allowed_set = set(allowed)\n", "allowed_set"]),
        )],
    ),
    (
        "long_copy_chain_mixed",
        &[(
            "OPT110",
            V::Blocked("HashConsistentProbe(b10): `b10` may have a custom `__eq__`"),
        )],
    ),
    (
        "inner_loop_over_list",
        &[("OPT101", V::Fix(&["x.append(v * i)"]))],
    ),
    (
        "escaped_iterator",
        &[(
            "OPT101",
            V::Blocked("Unique(x): it may be shared: an iterator or view of it escapes"),
        )],
    ),
    ("generator_after_loop", &[("OPT101", V::Fix(&[ONE]))]),
    ("generator_over_param", &[("OPT101", V::Fix(&[ONE]))]),
    // S24 through a generator expression: `Disproved`, not reported.
    ("generator_before_loop", &[]),
    ("delegating", &[("OPT101", V::Fix(&[ONE]))]),
    ("awaiting", &[("OPT101", V::Fix(&["x.append(v)"]))]),
    ("within_context", &[("OPT101", V::Fix(&[ONE]))]),
    ("within_async_context", &[("OPT101", V::Fix(&[ONE]))]),
    (
        "known_calls",
        &[(
            "OPT101",
            V::Fix(&["x.extend([float(i), bool(i), int(\"10\", base=2), dict(k=i)])"]),
        )],
    ),
    (
        "methods",
        &[(
            "OPT101",
            V::Fix(&["x.extend([c, c.index(1), {1}.copy(), {\"a\": i}.copy()])"]),
        )],
    ),
    (
        "unknown_method_on_accumulator",
        &[(
            "OPT101",
            V::Blocked("Unique(x): it may be shared: passed to code heki cannot see"),
        )],
    ),
    (
        "in_place_updates",
        &[(
            "OPT110",
            V::Fix(&["    allowed_set = set(allowed)\n", "allowed_set"]),
        )],
    ),
    ("handler_names", &[("OPT101", V::Fix(&["x.append(v)"]))]),
    (
        "two_candidates_one_try",
        &[
            ("OPT101", V::Fix(&[ONE])),
            ("OPT101", V::Fix(&["y.append(i * 2)"])),
        ],
    ),
    (
        "branchy_try",
        &[
            ("OPT101", V::Fix(&[ONE])),
            ("OPT101", V::Fix(&["x.append(-i)"])),
        ],
    ),
    // The `finally` loop runs after `return x` took the list: appending would change the
    // returned list (disproved, not reported).
    ("returned_in_try", &[]),
    (
        "raised_accumulator",
        &[(
            "OPT101",
            V::Blocked("Unique(x): it may be shared: it is returned or raised"),
        )],
    ),
    (
        // `check(i)` may raise after the append with `z` still the old list, which the
        // handler returns: appending would change it (disproved, not reported).
        "stale_handler_alias",
        &[],
    ),
    (
        "many_sites",
        &[(
            "OPT101",
            V::Blocked(
                "Unique(x): it may be shared: it may hold objects from more than 4 allocation sites",
            ),
        )],
    ),
    ("consumed_before_the_loop", &[("OPT101", V::Fix(&[ONE]))]),
    (
        "slice_object_subscripts",
        &[("OPT101", V::Fix(&["x.extend([data[s], nums[s]])"]))],
    ),
];

#[test]
fn interpreter_constructs() {
    check_fixture(
        "sound_interp",
        "tests/difftest/soundness_e2e_interp.py",
        INTERP,
    );
}

// ======================================================================== accumulations

const HAND101: &[(&str, V)] = &[("OPT101", V::Hand)];

const COPIED_102: &[(&str, V)] = &[("OPT102", V::Blocked(COPY_COMPARES))];

const RELEASED_102: &[(&str, V)] = &[("OPT102", V::Blocked(RELEASED_IN_OLD_ORDER))];

const SET_COPIED_102: &[(&str, V)] = &[("OPT102", V::Blocked(SET_COPY_COMPARES))];

const ACCUMULATE: &[Expect] = &[
    ("trailing_comma", &[("OPT101", V::Fix(&[ONE]))]),
    ("starred", &[("OPT101", V::Fix(&["x.extend([*row])"]))]),
    ("one_line_body", &[("OPT101", V::Fix(&[ONE]))]),
    ("parenthesized", HAND101),
    ("parenthesized_operand", HAND101),
    ("annotated", HAND101),
    ("through_a_temporary", &[]),
    // `Disproved` (`EvalOrderPreserved`): never reported.
    ("walrus_rebinds", &[]),
    ("rhs_changes_list", &[]),
    (
        "rhs_changes_other",
        &[("OPT101", V::Fix(&["x.append(other.pop())"]))],
    ),
    // The read after `del x` is of an unbound name, not of the accumulator.
    ("deleted_accumulator", &[]),
    (
        "merge_exact_dict",
        &[("OPT102", V::Fix(&["d.update(extra)"]))],
    ),
    (
        "merge_unknown_mapping",
        &[(
            "OPT102",
            V::Blocked("EvalOrderPreserved(update): `d.update({...})` evaluates every entry"),
        )],
    ),
    (
        "merge_constant_keys",
        &[("OPT102", V::Fix(&["d.update({\"lo\": i, \"hi\": j})"]))],
    ),
    ("merge_unknown_values", RELEASED_102),
    (
        "key_not_simple_text",
        &[("OPT102", V::Fix(&["d.update({(k): 1})"]))],
    ),
    ("constant_key", &[("OPT102", V::Fix(&["d[0] = v"]))]),
    // Keys the copy may compare with `__eq__`: of no tracked kind, or added to the
    // accumulator, an alias of it, or the merged dict by a store, a method, or `|=`.
    ("none_key", COPIED_102),
    ("parameter_key", COPIED_102),
    ("key_set_by_setdefault", COPIED_102),
    (
        "keys_left_by_pop_and_clear",
        &[("OPT102", V::Fix(&["d[k] = 1"]))],
    ),
    (
        "keys_copied_and_updated",
        &[("OPT102", V::Fix(&["d[k] = 1"]))],
    ),
    ("key_copied_from_changed_dict", COPIED_102),
    ("key_updated_from_dict", COPIED_102),
    ("key_stored_through_alias", COPIED_102),
    ("key_merged_in_place", COPIED_102),
    ("keys_of_merged_dict", COPIED_102),
    ("values_of_merged_dict", RELEASED_102),
    (
        "scalar_values_of_merged_dict",
        &[("OPT102", V::Fix(&["d |= other"]))],
    ),
    ("conditional_key", &[("OPT102", V::Fix(&["d[k] = v"]))]),
    ("dict_or", &[("OPT102", V::Fix(&["d |= {k: 1}"]))]),
    (
        "set_or_list",
        &[(
            "OPT102",
            V::Blocked("ExactType(s): its exact type is unknown (result of a binary operator)"),
        )],
    ),
    ("set_or_parenthesized", &[("OPT102", V::Hand)]),
    ("int_flags", &[]),
    ("int_or", &[]),
    ("merge_other_first", &[]),
    ("merge_twice", &[]),
    ("bytes_literal_pieces", &[("OPT103", V::Hand)]),
    (
        "bytes_unknown_pieces",
        &[(
            "OPT103",
            V::Blocked("ExactType(acc): its exact type is unknown (result of a binary operator)"),
        )],
    ),
    ("tuple_in_place", &[("OPT103", V::Hand)]),
    (
        "bytes_plus_str",
        &[(
            "OPT103",
            V::Blocked("ExactType(acc): its exact type is unknown (result of a binary operator)"),
        )],
    ),
    ("str_accumulation", &[]),
    ("number_accumulation", &[]),
    (
        "read_in_loop",
        &[(
            "OPT103",
            V::Blocked("NoIntermediateReads(acc): `acc` is read inside the loop"),
        )],
    ),
    (
        "tested_in_loop",
        &[(
            "OPT103",
            V::Blocked("NoIntermediateReads(acc): `acc` is read inside the loop"),
        )],
    ),
    (
        "handler_reads",
        &[(
            "OPT103",
            V::Blocked(
                "ExceptionStateSafe(acc): an exception handler reads `acc` before the buffer is joined",
            ),
        )],
    ),
    // Bounded loops do not pay for the buffer rewrite.
    ("few_iterations", &[]),
    ("retry", &[]),
    (
        "Report.render",
        &[(
            "OPT103",
            V::Blocked("Unique(self.s): `self.s` is reachable through `self`"),
        )],
    ),
    // The loop's test caps the accumulator; each item's attribute gets one piece.
    ("capped_by_test", &[]),
    ("element_attributes", &[]),
    (
        "comment_after_element",
        &[(
            "OPT101",
            V::Fix(&["x.append(i  # keep this comment\n                 )"]),
        )],
    ),
    (
        "comment_before_starred",
        &[(
            "OPT101",
            V::Fix(&["x.extend([  # spread\n            *row])"]),
        )],
    ),
    (
        "merge_with_comment",
        &[(
            "OPT102",
            V::Fix(&["d.update(extra  # keep this comment\n             )"]),
        )],
    ),
    // `list += tuple` extends in place; an attribute that holds a `str` is copied.
    ("Collector.collect", &[]),
    (
        "local_holder",
        &[(
            "OPT103",
            V::Blocked("Unique(holder.text): `holder.text` is reachable through `holder`"),
        )],
    ),
    (
        "set_or_built",
        &[("OPT102", V::Fix(&["s |= set([g, -g])"]))],
    ),
    // A set grown in place can iterate in another order: only a set that is just tested
    // afterwards is rewritten.
    ("set_only_tested", &[("OPT102", V::Fix(&["s |= {g}"]))]),
    (
        "set_tested_in_loop",
        &[("OPT102", V::Fix(&["seen |= {g % 3}"]))],
    ),
    (
        "set_two_writes",
        &[
            ("OPT102", V::Fix(&["s |= {g}"])),
            ("OPT102", V::Fix(&["s |= {-g}"])),
        ],
    ),
    ("set_of_strings", &[("OPT102", V::Fix(&["s |= {name}"]))]),
    // Elements `s | t` and `s |= t` may compare with `__eq__`: of no tracked kind, or put into
    // the set or the right operand by a constructor or a method.
    ("set_of_parameter_elements", SET_COPIED_102),
    ("set_started_from_parameter", SET_COPIED_102),
    ("set_given_object_by_add", SET_COPIED_102),
    ("set_given_object_by_update", SET_COPIED_102),
    (
        "set_updated_from_scalar_iterables",
        &[("OPT102", V::Fix(&["s |= {i}"]))],
    ),
    ("set_merged_with_changed_operand", SET_COPIED_102),
    ("set_of_int_subclass", SET_COPIED_102),
    (
        "set_returned",
        &[(
            "OPT102",
            V::Blocked("SetOrderUnobserved(s): `s` is returned (line"),
        )],
    ),
    (
        "set_sorted",
        &[(
            "OPT102",
            V::Blocked("SetOrderUnobserved(s): `s` is passed to `sorted(...)` (line"),
        )],
    ),
    (
        "set_iterated",
        &[(
            "OPT102",
            V::Blocked("SetOrderUnobserved(s): `s` is iterated (line"),
        )],
    ),
    (
        "set_counted_by_generator",
        &[(
            "OPT102",
            V::Blocked("SetOrderUnobserved(s): `s` is iterated (line"),
        )],
    ),
    (
        "set_popped",
        &[(
            "OPT102",
            V::Blocked("SetOrderUnobserved(s): `.pop(...)` is called on `s` (line"),
        )],
    ),
    (
        "set_appended",
        &[(
            "OPT102",
            V::Blocked("SetOrderUnobserved(s): `s` is passed to `.append(...)` (line"),
        )],
    ),
    (
        "set_stored",
        &[(
            "OPT102",
            V::Blocked("SetOrderUnobserved(s): `s` is stored (line"),
        )],
    ),
    (
        "set_yielded",
        &[(
            "OPT102",
            V::Blocked("SetOrderUnobserved(s): `s` is yielded (line"),
        )],
    ),
    (
        "set_formatted",
        &[(
            "OPT102",
            V::Blocked("SetOrderUnobserved(s): `s` is formatted (line"),
        )],
    ),
    (
        "set_compared_with_parameter",
        &[(
            "OPT102",
            V::Blocked("SetOrderUnobserved(s): `s` is compared with a value of unknown type"),
        )],
    ),
    (
        "set_compared_with_a_merge",
        &[(
            "OPT102",
            V::Blocked("SetOrderUnobserved(s): `s` is compared with a value of unknown type"),
        )],
    ),
    (
        "set_combined_with_parameter",
        &[(
            "OPT102",
            V::Blocked(
                "SetOrderUnobserved(s): `s` is combined with an operand that may not be a set",
            ),
        )],
    ),
    (
        "set_combined_then_listed",
        &[(
            "OPT102",
            V::Blocked("SetOrderUnobserved(s): `both` is passed to `list(...)` (line"),
        )],
    ),
    (
        "set_merged_into_another",
        &[(
            "OPT102",
            V::Blocked("SetOrderUnobserved(s): `out` is updated in place from `s` (line"),
        )],
    ),
    (
        "set_copied_then_listed",
        &[(
            "OPT102",
            V::Blocked("SetOrderUnobserved(s): `t` is passed to `list(...)` (line"),
        )],
    ),
    (
        "set_subset_test",
        &[(
            "OPT102",
            V::Blocked("SetOrderUnobserved(s): `s` is used beyond `in`, `len`, truthiness"),
        )],
    ),
    (
        "list_after_match_on_parameter",
        &[("OPT101", V::Fix(&["x.append(i)"]))],
    ),
    (
        "set_matched_by_sequence",
        &[("OPT102", V::Fix(&["s |= {i}"]))],
    ),
    (
        "set_matched_by_class",
        &[(
            "OPT102",
            V::Blocked("SetOrderUnobserved(s): `s` is the subject of a class pattern"),
        )],
    ),
    (
        "set_differenced_with_unknown",
        &[("OPT102", V::Blocked(SET_COMPARED))],
    ),
    (
        "set_read_in_handler",
        &[(
            "OPT102",
            V::Blocked("SetOrderUnobserved(s): `s` is passed to `sorted(...)` (line"),
        )],
    ),
    (
        "Encoder.encode",
        &[
            (
                "OPT103",
                V::Blocked("Unique(self.data): `self.data` is reachable through `self`"),
            ),
            (
                "OPT103",
                V::Blocked("Unique(self.parts): `self.parts` is reachable through `self`"),
            ),
        ],
    ),
];

#[test]
fn accumulation_rules() {
    check_fixture(
        "sound_accumulate",
        "tests/difftest/soundness_e2e_accumulate.py",
        ACCUMULATE,
    );
}

#[test]
fn set_iterated_by_a_comprehension_frame_keeps_its_union() {
    // Before 3.12 a comprehension runs in its own frame, called with the iterable.
    let p = Project::new("sound_set_order_py311");
    p.write(
        "cases.py",
        "def distinct(xs):\n    s = set()\n    for x in xs:\n        s = s | {x}\n    return [v for v in s]\n",
    );
    let blocked: &[Expect] = &[(
        "distinct",
        &[(
            "OPT102",
            V::Blocked("SetOrderUnobserved(s): `s` is iterated (line 5)"),
        )],
    )];
    for version in ["py311", "py315"] {
        assert_verdicts(&opt_json(&p, &["--target-version", version]), blocked);
    }
}

// ======================================================================== hoisting

const ALLOWED_SET: V = V::Fix(&["    allowed_set = set(allowed)\n", "allowed_set"]);

const HOIST: &[Expect] = &[
    ("tuple_container", &[("OPT110", ALLOWED_SET)]),
    // No `for` statement to hoist before.
    ("while_loop", &[("OPT110", V::Hand)]),
    ("comprehension", &[("OPT110", V::Hand)]),
    ("split_for_header", &[("OPT110", V::Hand)]),
    // `Disproved` (`ValueLoopInvariant`): never reported.
    ("rebound_in_loop", &[]),
    ("changed_twice_in_loop", &[]),
    ("changed_in_for_header", &[]),
    ("changed_before_and_after", &[("OPT110", ALLOWED_SET)]),
    // No exact container type: nothing shows a linear scan.
    ("parameter_container", &[]),
    ("literal_container", &[]),
    ("string_container", &[]),
    (
        "unknown_elements",
        &[(
            "OPT110",
            V::Blocked("ZeroTripExceptionSafe(allowed): element types are unknown"),
        )],
    ),
    // The path where `allowed` is unbound returns first: code after the `return` flows
    // nowhere, and the hoisted set is always built from a bound name.
    (
        "unbound_in_dead_code",
        &[(
            "OPT110",
            V::Fix(&["    allowed_set = set(allowed)\n", "allowed_set"]),
        )],
    ),
    (
        "call_probe",
        &[(
            "OPT110",
            V::Blocked("HashConsistentProbe(<expr>): the result of `str(...)` may have a custom"),
        )],
    ),
    (
        "method_probe",
        &[(
            "OPT110",
            V::Blocked("HashConsistentProbe(<expr>): the result of `.lower()` may have a custom"),
        )],
    ),
    (
        "generator_probe",
        &[(
            "OPT110",
            V::Blocked("HashConsistentProbe(<expr>): a generator expression may have a custom"),
        )],
    ),
    (
        "attribute_probe",
        &[(
            "OPT110",
            V::Blocked("HashConsistentProbe(<expr>): a temporary may have a custom"),
        )],
    ),
    (
        "mixed_probe",
        &[(
            "OPT110",
            V::Blocked("HashConsistentProbe(p): `p` may have a custom"),
        )],
    ),
    ("empty_probe", &[("OPT110", ALLOWED_SET)]),
    // The value of a deleted name is not tracked: no evidence, not reported.
    ("deleted_container", &[]),
    (
        "stored_flag",
        &[(
            "OPT110",
            V::Fix(&["    seen_set = set(seen)\n", "seen_set"]),
        )],
    ),
    ("write_through_iterator", &[]),
    (
        "rebound_in_outer_loop",
        &[(
            "OPT110",
            V::Fix(&["        allowed_set = set(allowed)\n", "allowed_set"]),
        )],
    ),
    (
        "flag_tested_elsewhere",
        &[(
            "OPT110",
            V::Fix(&["    seen_set = set(seen)\n", "seen_set"]),
        )],
    ),
    // `Disproved` (`OnlyPairedAppends`).
    ("dedup_rebound", &[]),
    ("dedup_other_changes", &[]),
    (
        "dedup_live_alias",
        &[(
            "OPT111",
            V::Blocked(
                "ExclusiveAccessAtWrite(seen): `alias` still refers to the same object and is used later; it could change the list behind the auxiliary set",
            ),
        )],
    ),
    ("dedup_parameter", &[]),
    ("dedup_result_used", &[("OPT111", V::Hand)]),
    ("dedup_while", &[("OPT111", V::Hand)]),
    ("dedup_few", &[]),
    ("dedup_set_append", &[]),
    ("dedup_in_for_header", &[]),
    ("rebuild_list", &[("OPT130", V::Hand)]),
    (
        "rebuild_tuple_of_str",
        &[(
            "OPT130",
            V::Fix(&["    letters_tuple = tuple(letters)\n", "letters_tuple"]),
        )],
    ),
    (
        "rebuild_set_of_set",
        &[(
            "OPT130",
            V::Fix(&["    keys_set = set(keys)\n", "keys_set"]),
        )],
    ),
    (
        "rebuild_set_of_copy",
        &[(
            "OPT130",
            V::Fix(&["    hoisted = set(keys.copy())\n", "hoisted"]),
        )],
    ),
    // Empty or small containers do not pay for hoisting.
    ("rebuild_empty", &[]),
    ("rebuild_small", &[]),
    ("rebuild_keywords", &[]),
    (
        "rebuild_display",
        &[(
            "OPT130",
            V::Blocked(
                "SideEffectFree(set(...)): the expression evaluates more than builtin calls",
            ),
        )],
    ),
    (
        "rebuild_frozenset",
        &[(
            "OPT130",
            V::Blocked(
                "ExactType(frozenset(...)): its exact type is unknown (result of `frozenset`)",
            ),
        )],
    ),
    // The conditional's blocks count as rebound inside the loop: `Disproved`.
    ("rebuild_choice", &[]),
    (
        "rebuild_unknown_call",
        &[(
            "OPT130",
            V::Blocked(
                "SideEffectFree(set(...)): `load(...)` inside it may raise or run user code before the loop",
            ),
        )],
    ),
    // `stack.pop()` changes `stack` on every iteration: `Disproved`.
    ("rebuild_popped", &[]),
    (
        "rebuild_dict_copy",
        &[(
            "OPT130",
            V::Blocked("SideEffectFree(list(...)): `.copy()` may have side effects"),
        )],
    ),
    (
        "rebuild_unknown_elements",
        &[(
            "OPT130",
            V::Blocked("ZeroTripExceptionSafe(set(...)): its elements may be unhashable"),
        )],
    ),
    (
        "rebuild_parameter",
        &[(
            "OPT130",
            V::Blocked(
                "ValueLoopInvariant(keys): it may change during the loop: it is a parameter: the caller may hold a reference",
            ),
        )],
    ),
    ("rebuild_rebound_key", &[]),
    (
        "rebuild_dict",
        &[(
            "OPT130",
            V::Blocked(
                "ZeroTripExceptionSafe(dict(...)): its keys may run their own `__eq__` while the copy is built",
            ),
        )],
    ),
    (
        "rebuild_number",
        &[(
            "OPT130",
            V::Blocked(
                "ZeroTripExceptionSafe(list(...)): the argument may not be a builtin container",
            ),
        )],
    ),
    // A small display of `bytes`; elements no `set` can hold.
    ("bytes_display", &[]),
    ("unhashable_elements", &[]),
    (
        "probes_from_a_list",
        &[(
            "OPT110",
            V::Fix(&["    allowed_set = set(allowed)\n", "allowed_set"]),
        )],
    ),
    (
        "probes_from_either_list",
        &[(
            "OPT110",
            V::Fix(&["    allowed_set = set(allowed)\n", "allowed_set"]),
        )],
    ),
    (
        "probes_measured_first",
        &[(
            "OPT110",
            V::Fix(&["    allowed_set = set(allowed)\n", "allowed_set"]),
        )],
    ),
    (
        "probe_by_index",
        &[(
            "OPT110",
            V::Fix(&["    allowed_set = set(allowed)\n", "allowed_set"]),
        )],
    ),
    // A bounded loop, or a constructor that returns its argument: nothing to gain.
    ("lookup_in_a_bounded_loop", &[]),
    ("rebuild_in_a_bounded_loop", &[]),
    ("rebuild_tuple_of_a_tuple", &[]),
    // A comparison chain shares one span: no edit can name the right operand.
    // Each link of the chain is a comparison of its own: the first one's `allowed` is the
    // second one's operand too (no automatic edit), and the second probes with a list.
    (
        "chained_membership",
        &[
            ("OPT110", V::Hand),
            (
                "OPT110",
                V::Blocked("HashConsistentProbe(allowed): `allowed` may have a custom"),
            ),
        ],
    ),
    // A comprehension's or generator expression's `for` clause is no statement to hoist before.
    (
        "comprehension_clause_on_its_own_line",
        &[("OPT110", V::Hand)],
    ),
    (
        "generator_clause_on_its_own_line.<locals>.<genexpr>",
        &[("OPT130", V::Hand)],
    ),
    (
        "two_hoists_in_nested_loops",
        &[
            (
                "OPT130",
                V::Fix(&["    hoisted = set(\"abcdefghijklmnopq\")\n", "hoisted"]),
            ),
            (
                "OPT130",
                V::Fix(&[
                    "        hoisted_1 = set(\"jklmnopqrstuvwxyz\")\n",
                    "hoisted_1",
                ]),
            ),
        ],
    ),
];

#[test]
fn hoisting_rules() {
    check_fixture(
        "sound_hoist",
        "tests/difftest/soundness_e2e_hoist.py",
        HOIST,
    );
}

// ======================================================================== deques

const NOT_EMPTY: &str = "DequeEquivalentOps(q): `q[1:]` of an empty list is `[]`, but `q.popleft()` raises `IndexError`: only `while q:` right before it proves `q` non-empty";

const DEQUE: &[Expect] = &[
    ("drain_del", RELEASED_120),
    ("drain_slice", RELEASED_120),
    (
        "drain_slice_after_change",
        &[("OPT120", V::Blocked(NOT_EMPTY))],
    ),
    ("drain_slice_for", &[("OPT120", V::Blocked(NOT_EMPTY))]),
    (
        "fill_front",
        &[("OPT121", V::Fix(&["deque()", "q.appendleft(i)"]))],
    ),
    // The call text is not `q.insert(0, ...)` / `q.pop(0)`: rewritten by hand.
    ("fill_front_parenthesized", &[("OPT121", V::Hand)]),
    ("pop_parenthesized", &[("OPT120", V::Hand)]),
    (
        "copied_queue",
        &[(
            "OPT120",
            V::Blocked("DequeEquivalentOps(q): it is also created at line 107"),
        )],
    ),
    ("parameter_queue", &[]),
    ("drain_then_alias", RELEASED_120),
    // The statement text is not `del q[0]` / `q = q[1:]`: rewritten by hand.
    ("drain_del_parenthesized", RELEASED_120),
    ("drain_slice_parenthesized", RELEASED_120),
    (
        "deque_uses",
        &[("OPT120", V::Fix(&["deque([0])", "q.popleft()"]))],
    ),
    (
        "unknown_list_methods",
        &[(
            "OPT120",
            V::Blocked("Unique(q): it may be shared: passed to code heki cannot see"),
        )],
    ),
    (
        "deque_more_uses",
        &[("OPT121", V::Fix(&["deque([5, 4, 3])", "q.appendleft(i)"]))],
    ),
    ("extended_by_builtins", RELEASED_120),
    (
        "caught_errors",
        &[("OPT120", V::Fix(&["deque(range(n))", "q.popleft()"]))],
    ),
    ("alias_after_site", RELEASED_120),
    ("formatted_items", RELEASED_120),
    (
        "middle_index",
        &[(
            "OPT120",
            V::Blocked("DequeEquivalentOps(q): `q` : this use has no `deque` equivalent"),
        )],
    ),
    (
        "sorted_in_loop",
        &[(
            "OPT120",
            V::Blocked("DequeEquivalentOps(q): `q` : this use has no `deque` equivalent"),
        )],
    ),
    (
        "passed_to_zip",
        &[(
            "OPT120",
            V::Blocked("DequeEquivalentOps(q): `q` : it is passed to `zip(...)`"),
        )],
    ),
    (
        "self_extend",
        &[(
            "OPT120",
            V::Blocked("DequeEquivalentOps(q): `q` : this use has no `deque` equivalent"),
        )],
    ),
    (
        "compared",
        &[(
            "OPT120",
            V::Blocked("DequeEquivalentOps(q): `q` : this use has no `deque` equivalent"),
        )],
    ),
    (
        "pop_middle",
        &[(
            "OPT120",
            V::Blocked("DequeEquivalentOps(q): `q` : `.pop(...)` has no `deque` equivalent here"),
        )],
    ),
    // The queue's text: formatted, converted, or printed by code heki cannot see.
    (
        "formatted_queue",
        &[(
            "OPT120",
            V::Blocked("DequeEquivalentOps(q): `q` : it is formatted (line"),
        )],
    ),
    (
        "stringified_queue",
        &[(
            "OPT120",
            V::Blocked("DequeEquivalentOps(q): `q` : it is passed to `str(...)`"),
        )],
    ),
    (
        "printed_queue",
        &[(
            "OPT120",
            V::Blocked("Unique(q): it may be shared: passed to code heki cannot see"),
        )],
    ),
    // Both fixes wrap the same display: the second waits for another pass, where `q` is no
    // longer a list (`deque.insert(0, v)` stays correct).
    (
        "front_insert_twice",
        &[
            ("OPT121", V::Fix(&["deque([])", "q.appendleft(i)"])),
            ("OPT121", V::Fix(&["deque([])", "q.appendleft(-i)"])),
        ],
    ),
    // A type checker gives a variable one type from its bindings: one the deque reaches must
    // hold nothing else.
    (
        "alias_bound_elsewhere",
        &[(
            "OPT121",
            V::Blocked("DequeEquivalentOps(q): `s` is also bound to another object at line"),
        )],
    ),
    (
        "queue_bound_again",
        &[(
            "OPT120",
            V::Blocked("DequeEquivalentOps(q): `q` is also bound to another object at line"),
        )],
    ),
    (
        "alias_in_parameter",
        &[(
            "OPT121",
            V::Blocked("DequeEquivalentOps(q): `last` is a parameter (line"),
        )],
    ),
    (
        "alias_bound_to_argument",
        &[(
            "OPT121",
            V::Blocked("DequeEquivalentOps(q): `s` is also bound to another object at line 373:"),
        )],
    ),
    ("alias_of_queue_only", RELEASED_121),
    ("alias_maybe_unbound", RELEASED_121),
    ("dict_pop", &[]),
    ("dict_del", &[]),
    ("bounded", &[]),
    // A small display the loop only drains, a list rebuilt in every iteration: not profitable.
    ("drained_small", &[]),
    ("rebuilt_per_iteration", &[]),
    ("drain_and_test", RELEASED_120),
    ("annotated_queue", RELEASED_120),
    (
        "fill_front_with_comment",
        &[(
            "OPT121",
            V::Fix(&[
                "deque()",
                "q.appendleft(i  # keep this comment\n                 )",
            ]),
        )],
    ),
    (
        "drain_then_iterate",
        &[("OPT120", V::Fix(&["deque(range(n))", "q.popleft()"]))],
    ),
    (
        "drain_then_sum_reversed",
        &[(
            "OPT120",
            V::Blocked("DequeEquivalentOps(q): the result of `reversed(...)` (line"),
        )],
    ),
    ("unpacked_queue", &[("OPT120", V::Blocked(UNPACKED_QUEUE))]),
    ("matched_queue", &[("OPT120", V::Blocked(UNPACKED_QUEUE))]),
    (
        "queue_matched_by_sequence",
        &[("OPT120", V::Fix(&["deque([])", "q.popleft()"]))],
    ),
];

const UNPACKED_QUEUE: &str = "DequeEquivalentOps(q): the list is made by unpacking";

/// `dir()` in the module body lists the module's names, so a fix that needs a new import of
/// `deque` is left to be made by hand.
#[test]
fn a_module_that_lists_its_names_gets_no_new_import() {
    let p = Project::new("sound_module_dir");
    let source = "\
import os

__all__ = [n for n in dir() if not n.startswith(\"_\")]


def drain(n):
    q = []
    for i in range(n):
        q.append(i)
    out = []
    while q:
        out.append(q.pop(0))
    return out


print(drain(3), __all__)
";
    p.write("cases.py", source);
    assert_verdicts(
        &opt_json(&p, &["--extend-select", SIZE_DEPENDENT_RULES]),
        &[("drain", &[("OPT120", V::Hand)])],
    );
    let (_, _, stderr) = p.check(&[
        "--select",
        ALWAYS_FASTER,
        "--fix",
        "--extend-select",
        SIZE_DEPENDENT_RULES,
    ]);
    assert!(stderr.contains("Fixed 0 issue(s)"), "{stderr}");
    assert_eq!(p.read("cases.py"), source);
}

const FRONT_INSERTS: &str = "\
def fill(items):
    q = []
    for _ in items:
        q.insert(0, 1)
    total = 0
    for one in q:
        total += one
    return total


print(fill([\"a\"]))
";

/// `run` lists the names its frame holds with `LISTED`, next to a set built in every iteration.
const SET_REBUILT_BESIDE_A_LISTING: &str = "\
def run(items):
    allowed = [\"a\", \"b\"]
    for _ in items:
        allowed.append(\"c\")
    hits = 0
    for x in items:
        if x in set(allowed):
            hits += 1
    return hits, sorted(LISTED)


print(run([\"a\", \"z\"]))
";

/// What `--fix` leaves of `source` with `other` beside it, and what both print.
fn rewritten(source: &str, other: &str) -> (String, String, String) {
    rewritten_by(&["--select", SIZE_DEPENDENT_RULES], source, other)
}

fn rewritten_by(options: &[&str], source: &str, other: &str) -> (String, String, String) {
    let p = Project::new("sound_names_listed");
    p.write("cases.py", source).write("other.py", other);
    let before = run_python(&p.dir, "cases.py");
    p.check(&[options, &["--fix"]].concat());
    (p.read("cases.py"), before, run_python(&p.dir, "cases.py"))
}

/// `list` is another class once `REPLACES` has run: its `+` prints, its `append` does not.
const LIST_REPLACED: &str = "\
import sys


class Loud(list):
    def __add__(self, other):
        print(\"add\", other)
        return Loud(super().__add__(other))


REPLACES


def grow(n):
    out = list()
    for i in range(n):
        out = out + [i]
    return out


print(grow(2))
";

#[test]
fn a_default_rewrite_trusts_no_list_the_module_may_replace() {
    for replaces in [
        "globals()[\"list\"] = Loud",
        "from other import namespace as globals\nglobals()[\"list\"] = Loud",
        "namespace = globals\nnamespace()[\"list\"] = Loud",
        "setattr(sys.modules[__name__], \"list\", Loud)",
        "this = sys.modules[__name__]\nthis.list = Loud",
        "vars(sys.modules[__name__])[\"list\"] = Loud",
    ] {
        let source = LIST_REPLACED.replace("REPLACES", replaces);
        let (fixed, before, after) = rewritten_by(&[], &source, "namespace = globals\n");
        assert_eq!(fixed, source);
        assert_eq!(before, after);
    }
    // An object put in the place of the module leaves its globals as they are.
    let put = "old = sys.modules.get(\"old\")\nsys.modules[__name__] = sys";
    let (fixed, before, after) = rewritten_by(&[], &LIST_REPLACED.replace("REPLACES", put), "");
    assert!(fixed.contains("out.append(i)"), "{fixed}");
    assert_eq!(before, after);
}

/// That heki cannot establish the builtin behind `dir` (another file touches `builtins`, the module
/// may rebind the name) is no proof that the call lists nothing.
#[test]
fn a_rewrite_binds_no_name_where_the_names_may_be_listed() {
    const LISTED: &str = "print([n for n in LISTED if not n.startswith('__')])\n";
    const MAY_REBIND: &str = "import sys\n\nif sys.argv[9:]:\n    dir = list\n\n\n";
    let new_import = |before: &str, call: &str| {
        format!("{before}{FRONT_INSERTS}{}", LISTED.replace("LISTED", call))
    };
    let hoisted = |before: &str, call: &str| {
        before.to_owned() + &SET_REBUILT_BESIDE_A_LISTING.replace("LISTED", call)
    };
    let touches_builtins = "import builtins\n";
    let import_lister = "from other import lister\n\n\n";
    for (source, other) in [
        (new_import("", "dir()"), ""),
        (new_import("", "dir()"), touches_builtins),
        (new_import(MAY_REBIND, "dir()"), ""),
        (new_import("lister = dir\n\n\n", "lister()"), ""),
        (new_import("lister = globals\n\n\n", "list(lister())"), ""),
        (
            new_import("import sys\n\n\n", "dir(sys.modules[__name__])"),
            "",
        ),
        (
            new_import(import_lister, "[dir() for dir in (lister,)][0]"),
            "lister = dir\n",
        ),
        (new_import("import builtins\n\n\n", "builtins.dir()"), ""),
        (
            new_import("from builtins import dir as lister\n\n\n", "lister()"),
            "",
        ),
        (hoisted("", "dir()"), ""),
        (hoisted(MAY_REBIND, "dir()"), ""),
        (hoisted("lister = dir\n\n\n", "lister()"), ""),
        (
            hoisted("lister = dir if __name__ else list\n\n\n", "lister()"),
            "",
        ),
        (hoisted("def give():\n    return dir\n\n\n", "give()()"), ""),
    ] {
        let (fixed, before, after) = rewritten(&source, other);
        assert_eq!(fixed, source);
        assert_eq!(before, after);
    }
}

/// `dir(obj)` lists the attributes of `obj`, and `dir()` the names of its own scope alone.
#[test]
fn a_rewrite_binds_a_name_no_listing_shows() {
    let lists_itself = "def names():\n    return dir()\n\n\nprint(names())\n";
    let lists_the_module = "print([n for n in dir() if not n.startswith('__')])\n";
    for (source, other, bound) in [
        (
            FRONT_INSERTS.to_owned(),
            "import builtins\n",
            "import deque as _deque",
        ),
        (
            format!("{FRONT_INSERTS}print(len(dir([])) > 0)\n"),
            "",
            "import deque as _deque",
        ),
        (
            format!("{FRONT_INSERTS}{lists_itself}"),
            "",
            "import deque as _deque",
        ),
        (
            SET_REBUILT_BESIDE_A_LISTING.replace("LISTED", "dir([])") + lists_the_module,
            "",
            "    allowed_set = set(allowed)\n",
        ),
    ] {
        let (fixed, before, after) = rewritten(&source, other);
        assert!(fixed.contains(bound), "{fixed}");
        assert_eq!(before, after);
    }
}

#[test]
fn deque_rules() {
    check_fixture(
        "sound_deque",
        "tests/difftest/soundness_e2e_deque.py",
        DEQUE,
    );
}

// ============================================================ counterexamples found in M8

const PARTLY_UPDATED: &str = "ExceptionStateSafe(update): an insertion that raises would leave";
const REGROUPED: &str = "EvalOrderPreserved(update): ";

const COPY_COMPARES: &str = "EvalOrderPreserved(copy): copying `d` and updating it in place may compare different pairs of keys";

const SET_COPY_COMPARES: &str = "EvalOrderPreserved(copy): copying `s` and updating it in place may compare different pairs of elements";

const SET_COMPARED: &str =
    "SetOrderUnobserved(s): `s` is compared with a set whose elements are not known";

const RELEASED_IN_OLD_ORDER: &str =
    "EvalOrderPreserved(release): updating `d` in place releases each replaced value";

const COUNTEREXAMPLES: &[Expect] = &[
    // Default `--fix` (`OPT102`): the display stores the accumulator in the new dict.
    (
        "cx_dict_stores_itself",
        &[(
            "OPT102",
            V::Blocked("Unique(d): it may be shared: stored in a container, attribute, or global"),
        )],
    ),
    (
        "cx_dict_stores_its_iterator",
        &[(
            "OPT102",
            V::Blocked("Unique(d): it may be shared: an iterator or view of it escapes"),
        )],
    ),
    // The `for` iterable rebinds or changes the container after the hoisting point:
    // `Disproved`, not reported.
    ("cx_rebound_in_iterable", &[]),
    ("cx_changed_in_iterable", &[]),
    ("cx_rebuilt_from_rebound", &[]),
    ("cx_dedup_rebound_in_iterable", &[]),
    (
        "cx_nested_builtin_raises",
        &[(
            "OPT130",
            V::Blocked(
                "SideEffectFree(set(...)): `int(...)` inside it may raise or run user code before the loop",
            ),
        )],
    ),
    (
        "cx_nested_builtin_runs_user_code",
        &[(
            "OPT130",
            V::Blocked(
                "SideEffectFree(tuple(...)): `map(...)` inside it may raise or run user code before the loop",
            ),
        )],
    ),
    (
        "old_nested_builtin_runs_user_code",
        &[(
            "OPT110",
            V::Blocked("ZeroTripExceptionSafe(hoisted): element types are unknown"),
        )],
    ),
    (
        "cx_list_of_number",
        &[(
            "OPT130",
            V::Blocked(
                "ZeroTripExceptionSafe(list(...)): the argument may not be a builtin container",
            ),
        )],
    ),
    (
        "old_list_of_number",
        &[(
            "OPT110",
            V::Blocked("ZeroTripExceptionSafe(five_list): element types are unknown"),
        )],
    ),
    (
        "cx_set_of_dict_keys",
        &[(
            "OPT130",
            V::Blocked(
                "ZeroTripExceptionSafe(set(...)): its keys may run their own `__eq__` while the copy is built",
            ),
        )],
    ),
    (
        "cx_local_set",
        &[(
            "OPT110",
            V::Blocked(
                "SideEffectFree(set): `set` is a local name of this function or an enclosing one",
            ),
        )],
    ),
    (
        "cx_local_set_dedup",
        &[(
            "OPT111",
            V::Blocked(
                "SideEffectFree(set): `set` is a local name of this function or an enclosing one",
            ),
        )],
    ),
    // Proven safe, but `collections.deque` would name the parameter: no automatic edit.
    ("cx_local_collections", &[("OPT120", V::Hand)]),
    // The same through a class: the enclosing function is found by its span, not its qualname.
    (
        "cx_class_in_function_collections.<locals>.LocalCx.drain",
        &[("OPT120", V::Hand)],
    ),
    (
        "cx_two_pops",
        &[
            (
                "OPT120",
                V::Blocked(
                    "DequeEquivalentOps(q): `q` : `.pop(...)` has no `deque` equivalent here",
                ),
            ),
            (
                "OPT120",
                V::Blocked(
                    "DequeEquivalentOps(q): `q` : `.pop(...)` has no `deque` equivalent here",
                ),
            ),
        ],
    ),
    (
        "cx_iterated_while_popped",
        &[(
            "OPT120",
            V::Blocked(
                "DequeEquivalentOps(q): the loop's iterator still iterates it when it changes",
            ),
        )],
    ),
    ("cx_slice_of_empty", &[("OPT120", V::Blocked(NOT_EMPTY))]),
    // `pop`'s default and `map`'s function stay live in the result: `Disproved`.
    ("cx_kept_by_pop_default", &[]),
    (
        "cx_compared_by_remove",
        &[(
            "OPT101",
            V::Blocked(
                "Unique(acc): it may be shared: stored in a container, attribute, or global",
            ),
        )],
    ),
    // An item's `__radd__` gets `sum`'s start; `min` and `max` hand each argument to another's
    // `__lt__` or `__gt__`.
    (
        "cx_kept_by_sum_start",
        &[(
            "OPT101",
            V::Blocked(
                "Unique(acc): it may be shared: stored in a container, attribute, or global",
            ),
        )],
    ),
    (
        "cx_compared_by_min",
        &[(
            "OPT101",
            V::Blocked(
                "Unique(acc): it may be shared: stored in a container, attribute, or global",
            ),
        )],
    ),
    (
        "cx_compared_by_max",
        &[(
            "OPT101",
            V::Blocked(
                "Unique(acc): it may be shared: stored in a container, attribute, or global",
            ),
        )],
    ),
    ("cx_function_kept_by_map", &[]),
    (
        "cx_map_over_ints",
        &[(
            "OPT110",
            V::Blocked("HashConsistentProbe(p): `p` may have a custom `__eq__`"),
        )],
    ),
    (
        "cx_generator_over_ints",
        &[(
            "OPT110",
            V::Blocked("HashConsistentProbe(p): `p` may have a custom `__eq__`"),
        )],
    ),
    (
        "cx_ints_or_parameter",
        &[(
            "OPT110",
            V::Blocked("HashConsistentProbe(p): `p` may have a custom `__eq__`"),
        )],
    ),
    (
        "cx_range_or_parameter",
        &[(
            "OPT110",
            V::Blocked("HashConsistentProbe(p): `p` may have a custom `__eq__`"),
        )],
    ),
    (
        "cx_tuple_or_element",
        &[(
            "OPT130",
            V::Blocked("ZeroTripExceptionSafe(set(...)): its elements may be unhashable"),
        )],
    ),
    (
        "cx_elements_after_escape",
        &[(
            "OPT110",
            V::Blocked("HashConsistentProbe(p): `p` may have a custom `__eq__`"),
        )],
    ),
    (
        "cx_list_from_earlier_iteration",
        &[(
            "OPT110",
            V::Blocked("HashConsistentProbe(p): `p` may have a custom `__eq__`"),
        )],
    ),
    (
        "cx_subscript_with_slice_object",
        &[(
            "OPT110",
            V::Blocked("HashConsistentProbe(p): `p` may have a custom `__eq__`"),
        )],
    ),
    (
        "cx_partly_updated_in_handler",
        &[("OPT102", V::Blocked(PARTLY_UPDATED))],
    ),
    (
        "cx_set_partly_updated_in_handler",
        &[("OPT102", V::Blocked(PARTLY_UPDATED))],
    ),
    (
        "cx_later_entry_before_collision",
        &[("OPT102", V::Blocked(REGROUPED))],
    ),
    (
        "cx_entry_reads_what_eq_changes",
        &[("OPT102", V::Blocked(REGROUPED))],
    ),
    (
        "cx_copy_compares_existing_keys",
        &[("OPT102", V::Blocked(COPY_COMPARES))],
    ),
    (
        "cx_or_compares_existing_keys",
        &[("OPT102", V::Blocked(COPY_COMPARES))],
    ),
    (
        "cx_replaced_values_released_in_old_order",
        &[("OPT102", V::Blocked(RELEASED_IN_OLD_ORDER))],
    ),
    (
        "cx_or_replaced_values_released_in_old_order",
        &[("OPT102", V::Blocked(RELEASED_IN_OLD_ORDER))],
    ),
    (
        "cx_set_copy_compares_other_elements",
        &[("OPT102", V::Blocked(SET_COPY_COMPARES))],
    ),
    (
        "cx_set_updated_from_two_iterables",
        &[("OPT102", V::Blocked(SET_COPY_COMPARES))],
    ),
    (
        "cx_set_alias_updated_from_three_iterables",
        &[("OPT102", V::Blocked(SET_COPY_COMPARES))],
    ),
    (
        "cx_set_iterated_after_growth",
        &[(
            "OPT102",
            V::Blocked("SetOrderUnobserved(s): `s` is iterated (line"),
        )],
    ),
    (
        "cx_rebuilt_container_changed",
        &[(
            "OPT130",
            V::Blocked("ValueLoopInvariant(list(...)): the built container is also bound or used"),
        )],
    ),
    // `list(*args)`: the call's Layer 1 positions do not apply, so nothing is known of it.
    (
        "cx_rebuild_with_unpacked_argument",
        &[(
            "OPT130",
            V::Blocked("ExactType(list(...)): its exact type is unknown (result of `list`)"),
        )],
    ),
    (
        "cx_rebuild_copy_with_argument",
        &[(
            "OPT130",
            V::Blocked(
                "SideEffectFree(set(...)): the expression evaluates more than builtin calls",
            ),
        )],
    ),
    (
        "cx_set_declared_without_value",
        &[(
            "OPT110",
            V::Blocked(
                "SideEffectFree(set): `set` is a local name of this function or an enclosing one",
            ),
        )],
    ),
    (
        "cx_deque_keyword_arguments",
        &[(
            "OPT121",
            V::Blocked("DequeEquivalentOps(q): `list(...)` with `*` / `**` arguments"),
        )],
    ),
    // The iterator `reversed(q)` is also live while `q.extend` changes `q`; its length request
    // blocks the fix first.
    (
        "cx_extended_by_its_own_iterator",
        &[(
            "OPT120",
            V::Blocked(
                "DequeEquivalentOps(q): `q` : `.extend(...)` asks the result of `reversed(...)` for its length",
            ),
        )],
    ),
    (
        "cx_iterator_type_observed",
        &[(
            "OPT120",
            V::Blocked("DequeEquivalentOps(q): the result of `iter(...)` (line"),
        )],
    ),
    // `q[1::2]` is no front pop: not a candidate.
    ("cx_stepped_slice", &[]),
    (
        "cx_iterator_returned",
        &[(
            "OPT120",
            V::Blocked("DequeEquivalentOps(q): the result of `iter(...)` (line"),
        )],
    ),
    // `list.extend` and `list +=` ask an argument heki cannot type for its length (`__len__`,
    // `__length_hint__`); `deque` does not.
    (
        "cx_extended_by_sized",
        &[(
            "OPT120",
            V::Blocked(
                "DequeEquivalentOps(q): `q` : `.extend(...)` asks the result of `Sized(...)` for its length, which a `deque` does not",
            ),
        )],
    ),
    (
        "cx_extended_by_hinted",
        &[(
            "OPT120",
            V::Blocked(
                "DequeEquivalentOps(q): `q` : `.extend(...)` asks the result of `Hinted(...)` for its length",
            ),
        )],
    ),
    (
        "cx_extended_by_unsized",
        &[(
            "OPT120",
            V::Blocked(
                "DequeEquivalentOps(q): `q` : `.extend(...)` asks the result of `Unsized(...)` for its length",
            ),
        )],
    ),
    (
        "cx_added_sized",
        &[(
            "OPT120",
            V::Blocked(
                "DequeEquivalentOps(q): `q` : `+=` asks the result of `Sized(...)` for its length",
            ),
        )],
    ),
    (
        "cx_front_insert_extended_by_sized",
        &[(
            "OPT121",
            V::Blocked(
                "DequeEquivalentOps(q): `q` : `.extend(...)` asks the result of `Sized(...)` for its length",
            ),
        )],
    ),
    (
        "cx_front_insert_cleared",
        &[("OPT121", V::Blocked(RELEASED_IN_OTHER_ORDER))],
    ),
    (
        "cx_popped_then_cleared",
        &[("OPT120", V::Blocked(RELEASED_IN_OTHER_ORDER))],
    ),
    (
        "cx_left_with_items",
        &[("OPT120", V::Blocked(RELEASED_IN_OTHER_ORDER))],
    ),
    (
        "cx_released_before_new_list",
        &[("OPT121", V::Blocked(RELEASED_IN_OTHER_ORDER))],
    ),
    // `case []` takes the length of `y`, which still holds the old list: disproved, not reported.
    ("cx_alias_read_by_sequence_pattern", &[]),
    (
        "cx_subject_kept_by_instancecheck",
        &[(
            "OPT101",
            V::Blocked("Unique(x): it may be shared: passed to code heki cannot see"),
        )],
    ),
    (
        "cx_queue_matched_by_class",
        &[(
            "OPT120",
            V::Blocked("DequeEquivalentOps(q): `q` : it is the subject of a class pattern"),
        )],
    ),
    (
        "cx_set_compared_with_other_elements",
        &[("OPT102", V::Blocked(SET_COMPARED))],
    ),
    (
        "cx_hoisted_name_listed",
        &[(
            "OPT110",
            V::Blocked("SideEffectFree(name): `dir()` may list the function's local names"),
        )],
    ),
];

const RELEASED_IN_OTHER_ORDER: &str = "EvalOrderPreserved(release): a `list` releases the items it still holds from the last to the first and a `collections.deque` from the first to the last, and an item of `q`";

#[test]
fn counterexamples_found_in_m8_stay_unrewritten() {
    check_fixture(
        "sound_cx",
        "tests/difftest/soundness_e2e_counterexamples.py",
        COUNTEREXAMPLES,
    );
    let p = Project::new("sound_cx_unchanged");
    let original = repo_file("tests/difftest/soundness_e2e_counterexamples.py");
    p.write("cases.py", &original);
    let (_, _, stderr) = p.check(&[
        "--select",
        ALWAYS_FASTER,
        "--fix",
        "--extend-select",
        SIZE_DEPENDENT_RULES,
    ]);
    assert!(stderr.contains("Fixed 0 issue(s)"), "{stderr}");
    assert_eq!(p.read("cases.py"), original);
    assert!(run_python(&p.dir, "cases.py").contains("old rewrites diverge: 66/66"));
}

const RELEASED_120: &[(&str, V)] = &[("OPT120", V::Blocked(RELEASED_IN_OTHER_ORDER))];

const RELEASED_121: &[(&str, V)] = &[("OPT121", V::Blocked(RELEASED_IN_OTHER_ORDER))];

const POPPED_ITEMS: &str = r#"
class Released:
    def __del__(self):
        print("released")


def popped_then_rebound(n):
    src = [Released()]
    x = src.pop()
    src = [1]
    q = [1, 2]
    for i in range(n):
        q.append(x)
        q.pop(0)
    q.clear()
    return src


def popped_then_replaced(n):
    src = [Released()]
    x = src.pop()
    src[:] = [1]
    q = [1, 2]
    for i in range(n):
        q.append(x)
        q.pop(0)
    q.clear()
    return src


def popped_then_cleared(n):
    src = [Released()]
    x = src.pop()
    src.clear()
    src.append(1)
    q = [1, 2]
    for i in range(n):
        q.append(x)
        q.pop(0)
    q.clear()
    return src


def sum_with_unknown(n, y):
    q = [1, 2]
    while q:
        x = q.pop(0)
        if x < n:
            q.append(x + y)


def starred_objects(objs):
    q = [*objs]
    out = []
    while q:
        out.append(q.pop(0))
    return out
"#;

/// The release order is proven only from the kinds of every item: an item popped from a list
/// that is rebound, replaced or cleared afterwards keeps that list's earlier kinds; an operand
/// of unknown kind and a starred iterable of unknown items leave the items unknown; and once a
/// project module imports `builtins`, `range` may be rebound, so its items are unknown too.
#[test]
fn release_order_needs_the_kind_of_every_item() {
    check_module(
        "sound_release_popped",
        &[("cases.py", POPPED_ITEMS)],
        &[
            ("popped_then_rebound", RELEASED_120),
            ("popped_then_replaced", RELEASED_120),
            ("popped_then_cleared", RELEASED_120),
            ("sum_with_unknown", RELEASED_120),
            ("starred_objects", RELEASED_120),
        ],
        false,
    );
    check_module(
        "sound_release_builtins_imported",
        &[("cases.py", DRAIN), ("helpers.py", "import builtins\n")],
        &[("drain", RELEASED_120)],
        false,
    );
}

// ======================================================================== module-level facts

/// One project's verdicts and, when `runs`, its first file's CPython output before and after
/// `--fix` with [`ALWAYS_FASTER`] and the size-dependent rules selected.
fn check_module(name: &str, files: &[(&str, &str)], expect: &[Expect], runs: bool) -> Project {
    let p = Project::new(name);
    for (path, text) in files {
        p.write(path, text);
    }
    assert_verdicts(&opt_json(&p, &[]), expect);
    if runs {
        let before = run_python(&p.dir, files[0].0);
        let (_, _, stderr) = p.check(&[
            "--select",
            ALWAYS_FASTER,
            "--fix",
            "--extend-select",
            SIZE_DEPENDENT_RULES,
        ]);
        assert!(stderr.contains("Fixed "), "{stderr}");
        assert_eq!(
            before,
            run_python(&p.dir, files[0].0),
            "{}",
            p.read(files[0].0)
        );
    }
    p
}

const DRAIN: &str = "def drain(n):\n    q = [1, 2, 3, *range(n)]\n    out = []\n    while q:\n        out.append(q.pop(0))\n    return out[:n]\n";

const MEMBERSHIP: &str = "def member(n):\n    allowed = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17]\n    return [p for p in [3, 6, 9, 12, 15, 18, 21, 24, 27, 30, 33, 36, 39, 42, 45, 48, 51] if p in allowed]\n\n\ndef dedup(n):\n    seen = []\n    for v in [1, 2, 2, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 5, 6, 6]:\n        if v not in seen:\n            seen.append(v)\n    return seen\n\n\ndef drain_list(n):\n    q = list([1, 2, 3])\n    out = []\n    while q:\n        out.append(q.pop(0))\n    return out\n";

const SET_REBOUND: V = V::Blocked("SideEffectFree(set): `set` is rebound in this module");

const SET_MAY_BE_REBOUND: V = V::Blocked(
    "SideEffectFree(set): a star import, `exec`, `globals()`, or `sys.modules[__name__]` may rebind `set` in this module",
);

const SET_MAY_BE_PATCHED: V = V::Blocked(
    "SideEffectFree(set): heki cannot establish that `set` is the builtin: a file of the project uses the `builtins` module or cannot be read",
);

#[test]
fn dynamic_module_namespaces_distrust_builtins_and_imports() {
    let expect: &[Expect] = &[
        ("member", &[("OPT110", SET_MAY_BE_REBOUND)]),
        ("dedup", &[("OPT111", SET_MAY_BE_REBOUND)]),
        // `list` is not trusted either: `list([...])` is not a list heki knows.
        ("drain_list", &[]),
        // `range` may name something else by the time the function runs, so the kinds of the
        // items the list releases are unknown.
        ("drain", RELEASED_120),
    ];
    // A module-level `exec` (an A1 hazard of the module body), a star import, `globals()`.
    for (i, head) in [
        "import collections\n\nexec(\"collections = None\")\n",
        "from collections import deque\nfrom helpers import *\n",
        "import collections\n\n\ndef rebind():\n    globals()[\"collections\"] = None\n",
        "import collections\n\nnamespace = globals\nnamespace()[\"collections\"] = None\n",
        "import collections\nimport sys\n\nsys.modules[__name__].collections = None\n",
    ]
    .into_iter()
    .enumerate()
    {
        let src = format!(
            "{head}\n\n{MEMBERSHIP}\n\n{DRAIN}\n\nprint(member(3), dedup(3), drain_list(3), drain(3))\n"
        );
        check_module(
            &format!("sound_dynamic_{i}"),
            &[("cases.py", &src), ("helpers.py", "deque = list\n")],
            expect,
            false,
        );
    }
}

#[test]
fn a_module_importing_builtins_shadows_them_project_wide() {
    let expect: &[Expect] = &[
        ("member", &[("OPT110", SET_MAY_BE_PATCHED)]),
        ("dedup", &[("OPT111", SET_MAY_BE_PATCHED)]),
        ("drain_list", &[]),
    ];
    check_module(
        "sound_patch_builtins",
        &[
            ("cases.py", MEMBERSHIP),
            (
                "patcher.py",
                "import builtins\n\nbuiltins.set = frozenset\n",
            ),
        ],
        expect,
        false,
    );
    check_module(
        "sound_rebound_set",
        &[("cases.py", &format!("{MEMBERSHIP}\n\nset = frozenset\n"))],
        &[
            ("member", &[("OPT110", SET_REBOUND)]),
            ("dedup", &[("OPT111", SET_REBOUND)]),
            ("drain_list", &[]),
        ],
        false,
    );
}

#[test]
fn deque_spellings_and_import_insertion() {
    // `import collections` is reused. A module without it gets a private import of `deque` in
    // sorted position.
    for (i, (head, reps)) in [
        (
            "import collections\n",
            &["collections.deque([1, 2, 3, *range(n)])", "q.popleft()"][..],
        ),
        (
            "\"\"\"Doc.\"\"\"\nfrom __future__ import annotations\n\nimport os\n",
            &[
                "from collections import deque as _deque\n",
                "_deque([1, 2, 3, *range(n)])",
                "q.popleft()",
            ][..],
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let src = format!("{head}\n\n{DRAIN}\n\nprint(drain(3))\n");
        let p = Project::new(&format!("sound_spelling_{i}"));
        p.write("cases.py", &src);
        let diags = opt_json(&p, &[]);
        assert_eq!(diags.len(), 1, "{diags:#?}");
        assert_eq!(diags[0]["rule_code"], "OPT120", "{diags:#?}");
        assert_eq!(replacements(&diags[0]), reps, "{diags:#?}");
        let before = run_python(&p.dir, "cases.py");
        p.check(&[
            "--select",
            ALWAYS_FASTER,
            "--fix",
            "--extend-select",
            SIZE_DEPENDENT_RULES,
        ]);
        assert_eq!(
            before,
            run_python(&p.dir, "cases.py"),
            "{}",
            p.read("cases.py")
        );
    }
    // Module code before the first import would run before an import inserted next to it, so
    // the import goes above that code, as in a module without imports (with the blank lines an
    // import block needs before a `def`).
    const TOP: &[&str] = &[
        "from collections import deque as _deque\n\n\n",
        "_deque([1, 2, 3, *range(n)])",
        "q.popleft()",
    ];
    let early = format!("{DRAIN}\n\nFIRST = drain(3)\n\nimport os\n\nprint(FIRST, os.sep)\n");
    check_module(
        "sound_early_call",
        &[("cases.py", &early)],
        &[("drain", &[("OPT120", V::Fix(TOP))])],
        true,
    );
    check_module(
        "sound_no_import",
        &[("cases.py", &format!("{DRAIN}\n\nprint(drain(3))\n"))],
        &[("drain", &[("OPT120", V::Fix(TOP))])],
        true,
    );
}

#[test]
fn deque_import_reuse_and_placement() {
    const INSERTED: &[&str] = &[
        "from collections import deque as _deque\n",
        "_deque([1, 2, 3, *range(n)])",
        "q.popleft()",
    ];
    // (module head, the fix's replacements, whether CPython can run the module)
    let cases: &[(&str, &[&str], bool)] = &[
        // An unconditional absolute import is reused.
        (
            "from collections import deque\n",
            &["deque([1, 2, 3, *range(n)])", "q.popleft()"],
            true,
        ),
        // A name bound only for type checkers is not there at run time.
        (
            "from typing import TYPE_CHECKING\n\nif TYPE_CHECKING:\n    from collections import deque\n",
            INSERTED,
            true,
        ),
        // A package's own `typing` module decides nothing: the import may not run.
        (
            "from .typing import TYPE_CHECKING\n\nif not TYPE_CHECKING:\n    from collections import deque\n",
            &[
                "from collections import deque as _deque\n\n",
                "_deque([1, 2, 3, *range(n)])",
                "q.popleft()",
            ],
            false,
        ),
        // A name a function deletes, or that a star import may rebind, may not hold the import
        // when the function runs: the module bindings the path facts trust decide it.
        (
            "from collections import deque\n\n\ndef forget():\n    global deque\n    del deque\n",
            INSERTED,
            true,
        ),
        // With a star import, a new import could be rebound too: the rewrite is left to be made
        // by hand.
        (
            "from collections import deque\nfrom os.path import *\n",
            &[],
            true,
        ),
        // `from .collections import deque` is another module's `deque`.
        (
            "from .collections import deque\n",
            &[
                "from collections import deque as _deque\n\n",
                "_deque([1, 2, 3, *range(n)])",
                "q.popleft()",
            ],
            false,
        ),
        // `__future__` imports stay first, the shebang and the encoding line too.
        (
            "from __future__ import annotations\nfrom math import pi\n",
            INSERTED,
            true,
        ),
        ("#!/usr/bin/env python3\nimport sys\n", INSERTED, true),
        ("# -*- coding: utf-8 -*-\nimport os\n", INSERTED, true),
        // A non-ASCII name next to an import heki plans around.
        ("import os as caf\u{e9}\n", INSERTED, true),
    ];
    for (i, (head, reps, runs)) in cases.iter().enumerate() {
        let src = format!("{head}\n\n{DRAIN}\n\nprint(drain(3))\n");
        let p = Project::new(&format!("sound_import_{i}"));
        p.write("cases.py", &src);
        let diags = opt_json(&p, &[]);
        assert_eq!(diags.len(), 1, "{head}: {diags:#?}");
        assert_eq!(replacements(&diags[0]), *reps, "{head}: {diags:#?}");
        if *runs {
            let before = run_python(&p.dir, "cases.py");
            p.check(&[
                "--select",
                ALWAYS_FASTER,
                "--fix",
                "--extend-select",
                SIZE_DEPENDENT_RULES,
            ]);
            let fixed = p.read("cases.py");
            assert_eq!(before, run_python(&p.dir, "cases.py"), "{fixed}");
            let first = head.lines().next().unwrap();
            let must_stay_first = first.starts_with('#') || first.starts_with("from __future__");
            assert!(!must_stay_first || fixed.starts_with(first), "{fixed}");
        }
    }
}

/// The import a deque fix adds binds a private name: an importer's `from module import *` does
/// not copy it over a name the importer already has (`collections` here).
#[test]
fn the_deque_import_a_fix_adds_is_skipped_by_a_star_import() {
    let p = Project::new("sound_star_import");
    p.write(
        "lib.py",
        "def drain(n):\n    q = []\n    for i in range(n):\n        q.append(i)\n    out = []\n    while q:\n        out.append(q.pop(0))\n    return out\n",
    )
    .write(
        "main.py",
        "collections = \"mine\"\nfrom lib import *\nprint(collections, drain(3))\n",
    );
    let before = run_python(&p.dir, "main.py").replace("\r\n", "\n");
    assert_eq!(before, "mine [0, 1, 2]\n");
    let (_, _, stderr) = p.check(&[
        "--select",
        ALWAYS_FASTER,
        "--fix",
        "--extend-select",
        SIZE_DEPENDENT_RULES,
    ]);
    assert!(
        stderr.contains("Fixed 1 issue(s) in 1 file(s)."),
        "{stderr}"
    );
    let fixed = p.read("lib.py");
    assert!(
        fixed.starts_with("from collections import deque as _deque\n")
            && !fixed.contains("import collections"),
        "{fixed}"
    );
    assert_eq!(
        before,
        run_python(&p.dir, "main.py").replace("\r\n", "\n"),
        "{fixed}"
    );
}

/// A PEP 695 type parameter binds a name the IR does not list among the function's bindings:
/// the added import takes another name, or `_deque([])` in the function would call the
/// `TypeVar`.
#[test]
fn the_deque_import_skips_a_type_parameter_of_the_same_name() {
    let p = Project::new("sound_deque_type_param");
    p.write(
        "lib.py",
        "def drain[_deque](n):\n    q = []\n    for i in range(n):\n        q.append(i)\n    out = []\n    while q:\n        out.append(q.pop(0))\n    return out\n\n\nprint(drain(3))\n",
    );
    let before = run_python(&p.dir, "lib.py").replace("\r\n", "\n");
    assert_eq!(before, "[0, 1, 2]\n");
    let (_, _, stderr) = p.check(&[
        "--select",
        ALWAYS_FASTER,
        "--fix",
        "--extend-select",
        SIZE_DEPENDENT_RULES,
    ]);
    assert!(
        stderr.contains("Fixed 1 issue(s) in 1 file(s)."),
        "{stderr}"
    );
    let fixed = p.read("lib.py");
    assert!(
        fixed.starts_with("from collections import deque as _deque_1\n"),
        "{fixed}"
    );
    assert_eq!(
        before,
        run_python(&p.dir, "lib.py").replace("\r\n", "\n"),
        "{fixed}"
    );
}

/// The added name is one no scope of the module uses or binds, and a module that uses
/// `collections` or `deque` for something else keeps working: the import never touches them.
#[test]
fn the_added_deque_import_takes_a_name_the_module_does_not_use() {
    const REUSED: &[&str] = &["_deque([1, 2, 3, *range(n)])", "q.popleft()"];
    // (module head, what the module prints besides `drain(3)`, the fix's replacements)
    let cases: &[(&str, &str, &[&str])] = &[
        // A module name `_deque` is taken, and so is `_deque_1` after it.
        (
            "_deque = \"mine\"\n",
            "_deque",
            &[
                "from collections import deque as _deque_1\n\n",
                "_deque_1([1, 2, 3, *range(n)])",
                "q.popleft()",
            ],
        ),
        (
            "_deque = \"mine\"\n_deque_1 = \"other\"\n",
            "(_deque, _deque_1)",
            &[
                "from collections import deque as _deque_2\n\n",
                "_deque_2([1, 2, 3, *range(n)])",
                "q.popleft()",
            ],
        ),
        // So are a parameter of another function and a class attribute.
        (
            "def keep(_deque):\n    return _deque\n",
            "keep(5)",
            &[
                "from collections import deque as _deque_1\n\n\n",
                "_deque_1([1, 2, 3, *range(n)])",
                "q.popleft()",
            ],
        ),
        (
            "class Holder:\n    _deque = \"attr\"\n",
            "Holder._deque",
            &[
                "from collections import deque as _deque_1\n\n\n",
                "_deque_1([1, 2, 3, *range(n)])",
                "q.popleft()",
            ],
        ),
        // An alias the module imports itself is reused.
        (
            "from collections import deque as _deque\n",
            "_deque([4])",
            REUSED,
        ),
        // One that a function deletes is not: the new import takes the next name.
        (
            "from collections import deque as _deque\n\n\ndef forget():\n    global _deque\n    del _deque\n",
            "_deque([4])",
            &[
                "from collections import deque as _deque_1\n",
                "_deque_1([1, 2, 3, *range(n)])",
                "q.popleft()",
            ],
        ),
        // `collections` bound to something else, or twice, does not matter: the import never
        // names it.
        (
            "import os\n\ncollections = os\n",
            "collections.sep",
            &[
                "from collections import deque as _deque\n",
                "_deque([1, 2, 3, *range(n)])",
                "q.popleft()",
            ],
        ),
        (
            "import collections\n\ncollections = None\n",
            "collections",
            &[
                "from collections import deque as _deque\n",
                "_deque([1, 2, 3, *range(n)])",
                "q.popleft()",
            ],
        ),
        (
            "try:\n    import collections\nexcept ImportError:\n    collections = None\n",
            "collections is not None",
            &[
                "from collections import deque as _deque\n\n",
                "_deque([1, 2, 3, *range(n)])",
                "q.popleft()",
            ],
        ),
    ];
    for (i, (head, shown, reps)) in cases.iter().enumerate() {
        let src = format!("{head}\n\n{DRAIN}\n\nprint(drain(3), {shown})\n");
        let p = Project::new(&format!("sound_alias_{i}"));
        p.write("cases.py", &src);
        let diags = opt_json(&p, &[]);
        assert_eq!(diags.len(), 1, "{head}: {diags:#?}");
        assert_eq!(replacements(&diags[0]), *reps, "{head}: {diags:#?}");
        let before = run_python(&p.dir, "cases.py");
        p.check(&[
            "--select",
            ALWAYS_FASTER,
            "--fix",
            "--extend-select",
            SIZE_DEPENDENT_RULES,
        ]);
        let fixed = p.read("cases.py");
        assert_eq!(before, run_python(&p.dir, "cases.py"), "{fixed}");
    }
}

/// A function that names the alias itself (a bare annotation makes it local) cannot see the
/// module's import: its fix is left to be made by hand. A parameter named `collections` does not
/// matter, since the added name is not `collections`.
#[test]
fn a_function_declaring_the_alias_keeps_its_report_and_a_local_collections_does_not() {
    let declared = DRAIN.replace("def drain(n):\n", "def drain(n):\n    _deque: object\n");
    check_module(
        "sound_alias_declared",
        &[("cases.py", &format!("{declared}\n\nprint(drain(3))\n"))],
        &[("drain", &[("OPT120", V::Hand)])],
        false,
    );
    let local = DRAIN.replace("def drain(n)", "def drain(n, collections=None)");
    check_module(
        "sound_alias_local_collections",
        &[("cases.py", &format!("{local}\n\nprint(drain(3))\n"))],
        &[(
            "drain",
            &[(
                "OPT120",
                V::Fix(&[
                    "from collections import deque as _deque\n\n\n",
                    "_deque([1, 2, 3, *range(n)])",
                    "q.popleft()",
                ]),
            )],
        )],
        true,
    );
}

#[test]
fn frame_introspection_blocks_the_function() {
    let src = "def f(items):\n    x = []\n    for i in items:\n        x = x + [i]\n    eval('1')\n    return x\n";
    check_module(
        "sound_a1",
        &[("cases.py", src)],
        &[(
            "f",
            &[(
                "OPT101",
                V::Blocked("A1HazardFree: A1 hazard: `eval` (line 5) can read or rebind locals"),
            )],
        )],
        false,
    );
}

/// `def shift(items)` with a shift register of `stages` variables: a list created in the loop
/// reaches `v1` only after one fixpoint pass per stage.
fn shift_register(stages: usize) -> String {
    let mut src = String::from("def shift(items):\n    x = []\n");
    for k in 1..=stages {
        src.push_str(&format!("    v{k} = None\n"));
    }
    src.push_str("    for i in items:\n");
    for k in 1..stages {
        src.push_str(&format!("        v{k} = v{}\n", k + 1));
    }
    src.push_str(&format!(
        "        v{stages} = [i]\n        x = x + [i]\n    return x, v1\n\n\nprint(shift(range(3)))\n"
    ));
    src
}

#[test]
fn a_fixpoint_not_reached_in_64_passes_blocks_every_candidate() {
    check_module(
        "sound_no_fixpoint",
        &[("cases.py", &shift_register(70))],
        &[(
            "shift",
            &[(
                "OPT101",
                V::Blocked("AnalysisConverged: the abstract interpretation did not converge"),
            )],
        )],
        false,
    );
    // A shorter register converges, and the rewrite is proven safe.
    check_module(
        "sound_fixpoint",
        &[("cases.py", &shift_register(20))],
        &[("shift", &[("OPT101", V::Fix(&[ONE]))])],
        true,
    );
}

// ================================================ frames, bindings, and paths the IR models

const STORED: &str = "Unique(xs): it may be shared: stored in a container, attribute, or global";

const FORMATTED: &str = "DequeEquivalentOps(q): `q` : it is formatted (line";

const IR_COUNTEREXAMPLES: &[Expect] = &[
    // A replacement field may rebind a builtin name or store the accumulator.
    ("cx_walrus_in_fstring", &[]),
    ("cx_nested_format_spec", &[("OPT101", V::Blocked(STORED))]),
    // A replacement field, also of a format specification, formats the list: a deque's text
    // differs.
    ("cx_formatted_queue", &[("OPT120", V::Blocked(FORMATTED))]),
    (
        "cx_queue_in_format_spec",
        &[("OPT120", V::Blocked(FORMATTED))],
    ),
    (
        "cx_queue_in_template_spec",
        &[("OPT120", V::Blocked(FORMATTED))],
    ),
    // A definition's header, a handler's type, and a target's subscript bind in the function:
    // `list` is a local name there, not the builtin.
    ("cx_walrus_in_default", &[]),
    ("cx_walrus_in_lambda_default", &[]),
    ("cx_walrus_in_decorator", &[]),
    ("cx_walrus_in_class_base", &[]),
    ("cx_walrus_in_handler_type", &[]),
    ("cx_walrus_in_subscript_target", &[]),
    // An assignment expression in a generator expression rebinds the function's cell: `acc` may
    // hold `shared` there, so it is not known to be a list and nothing is reported.
    ("cx_walrus_in_generator_expression", &[]),
    ("cx_walrus_in_nested_generator_expressions", &[]),
    // Only a scope nested in the child reads the cell.
    ("cx_capture_through_function", CAPTURED),
    ("cx_capture_through_class", CAPTURED),
    ("cx_capture_through_generator_expression", CAPTURED),
    ("cx_class_comprehension_skips_class_name", CAPTURED),
    ("cx_inner_class_skips_outer_class", CAPTURED),
    ("cx_inner_class_before_outer_binding", CAPTURED),
    // A `nonlocal` declaration counts as a store into the function's `acc`: nothing is reported.
    ("cx_nonlocal_beside_super", &[]),
    // A function keeps its defaults and annotations (evaluated eagerly before 3.14, closed
    // over by `__annotate__` from 3.14), a type parameter's bound or a type alias's value
    // closes over the names it reads, and a class hands its keywords to `__init_subclass__`.
    ("cx_default_keeps_value", CAPTURED),
    ("cx_keyword_only_default_keeps_value", CAPTURED),
    ("cx_lambda_default_keeps_value", CAPTURED),
    ("cx_return_annotation_keeps_value", CAPTURED),
    ("cx_parameter_annotation_keeps_value", CAPTURED),
    ("cx_class_annotation_keeps_value", CAPTURED),
    ("cx_type_parameter_bound_keeps_value", CAPTURED),
    ("cx_type_alias_keeps_value", CAPTURED),
    // A name an annotation's comprehension or the type parameters bind is not the function's
    // list, but the function's other annotation reads it.
    ("cx_annotation_local_beside_read", CAPTURED),
    ("cx_type_parameter_beside_read", CAPTURED),
    ("cx_class_keyword_reaches_user_code", CAPTURED),
    // `3 < 2` stops the chain before the assignment expression runs.
    ("cx_chained_comparison_short_circuits", &[]),
    // The middle `keys` is also the second comparison's operand: no edit may replace it.
    (
        "cx_membership_in_chained_comparison",
        &[
            ("OPT110", V::Hand),
            (
                "OPT110",
                V::Blocked("HashConsistentProbe(keys): `keys` may have a custom"),
            ),
        ],
    ),
    (
        "old_membership_in_chained_comparison",
        &[("OPT110", V::Hand)],
    ),
    // A capture binds an item of the subject, which may be the caller's list.
    ("cx_sequence_pattern_capture", &[]),
    ("cx_as_pattern_capture", &[]),
    ("cx_mapping_pattern_capture", &[]),
    // `echo[acc:]` hands `slice(acc, None, None)` to `__getitem__`; a template keeps `acc`.
    (
        "cx_slice_bound_reaches_getitem",
        &[(
            "OPT101",
            V::Blocked(
                "Unique(acc): it may be shared: stored in a container, attribute, or global",
            ),
        )],
    ),
    (
        "cx_template_keeps_value",
        &[(
            "OPT101",
            V::Blocked(
                "Unique(acc): it may be shared: stored in a container, attribute, or global",
            ),
        )],
    ),
    // `locals` / `eval` reached through an alias or a call of `map` run in this frame.
    (
        "cx_locals_through_alias",
        &[("OPT101", V::Blocked("A1HazardFree: A1 hazard: `locals`"))],
    ),
    (
        "cx_eval_called_by_map",
        &[("OPT101", V::Blocked("A1HazardFree: A1 hazard: `eval`"))],
    ),
    // `keys` may be unbound where the hoisted statement would run.
    ("cx_deleted_on_one_branch", &[]),
];

const CAPTURED: &[(&str, V)] = &[(
    "OPT101",
    V::Blocked("Unique(acc): it may be shared: its name is captured by a nested function"),
)];

#[test]
fn ir_counterexamples_stay_unrewritten() {
    check_fixture_unchanged(
        "sound_ir_cx",
        "tests/difftest/ir_counterexamples.py",
        IR_COUNTEREXAMPLES,
    );
}

/// The originals of a counterexample fixture: the verdicts of `expect`, no edit under any
/// `--fix`, and CPython confirms that each old rewrite diverged.
fn check_fixture_unchanged(name: &str, fixture: &str, expect: &[Expect]) {
    let p = Project::new(name);
    let original = repo_file(fixture);
    p.write("cases.py", &original);
    // Before 3.14 annotations are evaluated eagerly, from 3.14 lazily: both keep the object.
    for version in ["py313", "py315"] {
        let args = [
            "--extend-select",
            SIZE_DEPENDENT_RULES,
            "--target-version",
            version,
        ];
        assert_verdicts(&opt_json(&p, &args), expect);
    }
    let (_, _, stderr) = p.check(&[
        "--select",
        ALWAYS_FASTER,
        "--fix",
        "--extend-select",
        SIZE_DEPENDENT_RULES,
    ]);
    assert!(stderr.contains("Fixed 0 issue(s)"), "{stderr}");
    assert_eq!(p.read("cases.py"), original);
    let transcript = run_python(&p.dir, "cases.py");
    let total = transcript.lines().count() - 1;
    assert!(
        transcript.contains(&format!("old rewrites diverge: {total}/{total}")),
        "{transcript}"
    );
}

#[test]
fn string_annotations_keep_nothing() {
    // Under `from __future__ import annotations` the function keeps the annotation's text.
    let src = "from __future__ import annotations\n\n\ndef tagged(items):\n    acc = []\n    def tag() -> acc:\n        pass\n    old = tag.__annotations__[\"return\"]\n    for x in items:\n        acc = acc + [x]\n    return old, acc\n\n\nprint(tagged([1]))\n";
    check_module(
        "sound_string_annotations",
        &[("cases.py", src)],
        &[("tagged", &[("OPT101", V::Fix(&["acc.append(x)"]))])],
        true,
    );
}

#[test]
fn lazy_annotations_close_over_only_the_names_they_read_from_the_function() {
    // From 3.14 `__annotate__` reads the function's `acc` only where neither a comprehension in
    // the annotation nor a type parameter binds the name: the list is not captured, and the
    // rewrite keeps behaviour.
    let src = "def comprehension_target(items):\n    acc = []\n    def tag() -> [acc for acc in ((),)]:\n        pass\n    old = tag.__annotations__[\"return\"]\n    for x in items:\n        acc = acc + [x]\n    return old, acc\n\n\ndef type_parameter(items):\n    acc = []\n    def tag[acc]() -> acc:\n        pass\n    old = tag.__annotations__[\"return\"]\n    for x in items:\n        acc = acc + [x]\n    return old.__name__, acc\n\n\nprint(comprehension_target([1]))\nprint(type_parameter([1]))\n";
    let expect: &[Expect] = &[
        (
            "comprehension_target",
            &[("OPT101", V::Fix(&["acc.append(x)"]))],
        ),
        ("type_parameter", &[("OPT101", V::Fix(&["acc.append(x)"]))]),
    ];
    let p = Project::new("sound_lazy_annotation_names");
    p.write("cases.py", src);
    for version in ["py314", "py315"] {
        let args = ["--target-version", version];
        assert_verdicts(&opt_json(&p, &args), expect);
    }
    let before = run_python(&p.dir, "cases.py");
    let args = [
        "--select",
        ALWAYS_FASTER,
        "--fix",
        "--target-version",
        "py315",
    ];
    let (_, _, stderr) = p.check(&args);
    assert!(stderr.contains("Fixed 2 issue(s)"), "{stderr}");
    assert_eq!(
        before,
        run_python(&p.dir, "cases.py"),
        "{}",
        p.read("cases.py")
    );
}

#[test]
fn a_later_clause_target_is_the_comprehensions() {
    // Every target of an inlined comprehension is its own variable from the first clause on:
    // the lambda in the first `if` closes over the comprehension's `y`, not the function's.
    let src = "def later_target(a, b):\n    y = []\n    for i in a:\n        y = y + [i]\n    kept = [y for x in a if (lambda: y) for y in b]\n    return y, kept\n\n\nprint(later_target([1, 2], [[3]]))\n";
    check_module(
        "sound_later_comprehension_target",
        &[("cases.py", src)],
        &[("later_target", &[("OPT101", V::Fix(&["y.append(i)"]))])],
        true,
    );
}

#[test]
fn a_global_declaration_hides_enclosing_locals_from_nested_scopes() {
    // `middle` declares `x` global, so the class-body comprehension inside it reads the module's
    // `x`, not `outer`'s: `outer`'s list is no cell, and its rewrite stays safe.
    let src = "x = [0]\n\n\ndef outer(a):\n    x = []\n    for i in a:\n        x = x + [i]\n\n    def middle():\n        global x\n\n        class C:\n            global x\n            kept = [x for _ in (1,)]\n\n        return C.kept\n\n    return x, middle()\n\n\nprint(outer([1, 2]))\n";
    check_module(
        "sound_global_hides_enclosing_local",
        &[("cases.py", src)],
        &[("outer", &[("OPT101", V::Fix(&["x.append(i)"]))])],
        true,
    );
}

#[test]
fn a_class_body_reads_a_name_it_binds_later_from_the_module() {
    // A class body reads a name it binds later, or one after its `del`, from the module's
    // globals, never from the function around it: the function's `acc` is not captured, and
    // the rewrite changes no object the class holds.
    let body = |class: &str| {
        format!(
            "    acc = []\n    class Holder:\n{class}\n    for x in items:\n        acc = acc + [x]\n    return Holder.kept, acc\n"
        )
    };
    let before = body("        kept = acc\n        acc = \"class attribute\"\n");
    let deleted = body("        acc = \"class attribute\"\n        del acc\n        kept = acc\n");
    let src = format!(
        "acc = [\"global\"]\n\n\ndef before(items):\n{before}\n\ndef deleted(items):\n{deleted}\n\nprint(before([1]), deleted([1]))\n"
    );
    check_module(
        "sound_class_body_later_binding",
        &[("cases.py", &src)],
        &[
            ("before", &[("OPT101", V::Fix(&["acc.append(x)"]))]),
            ("deleted", &[("OPT101", V::Fix(&["acc.append(x)"]))]),
        ],
        true,
    );
}

#[test]
fn a_counter_a_nested_function_rebinds_leaves_the_list_rewrite_safe() {
    // `bump` rebinds `count`, so the reads of `count` in `tally` go through its cell and hold
    // what `bump` stored: the list `tally` builds is still its own, and its rewrite stays safe.
    let src = "def tally(items):\n    count = 0\n\n    def bump():\n        nonlocal count\n        count += 1\n\n    out = []\n    for x in items:\n        bump()\n        out = out + [x]\n    return out, count\n\n\nprint(tally([1, 2]))\n";
    check_module(
        "sound_counter_rebound_by_nested",
        &[("cases.py", src)],
        &[("tally", &[("OPT101", V::Fix(&["out.append(x)"]))])],
        true,
    );
}

#[test]
fn the_last_operand_of_a_chained_comparison_is_its_own() {
    // `i in keys == keys` would become `i in keys_set == keys`, which changes the second
    // comparison; the last operand of `0 < i in keys` belongs to one comparison only.
    let src = "def shared(n):\n    keys = list(range(17))\n    hit = None\n    for i in range(n):\n        hit = i in keys == keys\n    return hit\n\n\ndef last(n):\n    keys = list(range(17))\n    hit = None\n    for i in range(n):\n        hit = 0 < i in keys\n    return hit\n\n\nprint(shared(1), last(2))\n";
    check_module(
        "sound_chain_operands",
        &[("cases.py", src)],
        &[
            ("shared", &[("OPT110", V::Hand)]),
            (
                "last",
                &[(
                    "OPT110",
                    V::Fix(&["    keys_set = set(keys)\n", "keys_set"]),
                )],
            ),
        ],
        true,
    );
}

#[test]
fn a_finally_body_is_rewritten_only_if_every_way_through_it_is_safe() {
    // The `finally` loop runs after the early `return` with `acc` the caller's list, and after
    // normal completion with a fresh one: rewriting it is unsafe. Without an alias on any path
    // it is safe.
    let src = "def finally_after_return(n, early, shared):\n    acc = []\n    try:\n        if early:\n            acc = shared\n            return None\n    finally:\n        for x in range(n):\n            acc = acc + [x]\n    return len(acc)\n\n\ndef finally_all_safe(n, early):\n    acc = []\n    try:\n        if early:\n            return None\n    finally:\n        for x in range(n):\n            acc = acc + [x]\n    return len(acc)\n\n\ns = []\nfinally_after_return(1, True, s)\nprint(s, finally_all_safe(2, True), finally_all_safe(2, False))\n";
    check_module(
        "sound_finally_copies",
        &[("cases.py", src)],
        &[(
            "finally_all_safe",
            &[("OPT101", V::Fix(&["acc.append(x)"]))],
        )],
        true,
    );
}
