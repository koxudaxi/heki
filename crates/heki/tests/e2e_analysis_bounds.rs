//! The cost of the analyses past the IR, end to end through the real binary: `isinstance` narrowing
//! through phis, the passes of the type inference and of the classes of merged values, the closure
//! cells child scopes read, the entries of a contract target's container through views and aliases,
//! and through items and attributes a helper handed it reaches, once per narrowing scope, the
//! stores of the cells a comprehension's assignment expressions bind and the reads seeing them, the
//! iterables child scopes receive from the functions creating them, the displays many loops
//! iterate, whose items decide the loops' branches, the fixpoint joining the stores
//! of attributes, the names its functions store and read, the stores through namespaces, the
//! branches a namespace comes through, and the stores through `setattr`, the classes whose code may
//! store into an instance, the size of the Soundness lane's
//! proof state, the values `EFF107` follows from a task factory, the walk to the callable a builtin
//! calls once per item, contracts with many call targets and argument lists, the names offered for
//! contract entries that match nothing, the mappings a call unpacks, the walk to the uses handing a
//! reference to a call target on, the locks `EFF109` follows, the thread locks and guarded writes
//! `EFF117` follows, the shields and re-delivered cancellations `EFF118` follows, the copies a
//! type test narrows, the tests of flags on the way to the changes of copies chosen under them, the rows of a function table naming thousands of classes, the values class statements pass as bases, the bindings the deque rewrite's
//! candidates check, the star imports a name is bound through, many or nested deep, the names a
//! long `__all__` lists, the sizes of a
//! thousand lists each extending the next or of one list extending many deep chains, the walks over
//! the import graph (`heki inspect --imports`), the import cycle groups a baseline matches, the
//! entries `heki baseline upgrade` pairs with reports, the ends of the handler bodies around imports, the `except*` groups of many sibling `try` statements, the
//! tests of their arguments that helpers hand on to their callers, through a long chain of helpers,
//! for many parameters, or from many implementations of one call, the ways to one effect under
//! different tests of a function's parameters, and the type expressions aliases
//! and casts spell, the names a module `__getattr__` serves, and the parameters functions return
//! through calls of each other, down a long chain, around a cycle, or across many modules, and
//! the instance a model's `save` hands `super()` through the copies a loop carries, the calls
//! through hundreds of values an effect boundary allows, the copies of a list `__import__` takes
//! names from, the methods and parameters a private class's attributes are joined through, over a
//! wide class graph, a long chain of bases, or hundreds of parameters, the classes thousands of
//! `raise` statements construct, the marks the class bodies around many nested methods pass on
//! to them, the facts of thousands of class statements a module body runs, each class a scope, the
//! subclasses of a base that a loop in each of them iterates or a method of each constructs, or that
//! many modules define beside a construction of the base, the own `get` of hundreds of `dict`
//! subclasses handing back what `super().get` reads with the default they are passed, the MROs of
//! hundreds of subclasses that `super()` in their base looks hundreds of names up along, the
//! attributes bound on both sides of hundreds of branches in a class body, the receivers
//! constructors inject, handed down a long chain of helpers, and the
//! re-exports and bases the declaration reader follows through library stubs, the classes many
//! class decorators hand on to one helper, the namespaces of a Python environment library types
//! read, the modules a function imports through many calls or down a long chain of helpers, the
//! places a `walk-mirrors` home hands down a chain of helpers doubling them, and the files a run
//! restoring a kept analysis analyzes again.
//!
//! A shape's cost is counted, not timed: `heki check --walk-steps` writes the steps of each
//! owner's walks (as `scripts/check_walk_shapes.py` reads them, and `heki baseline upgrade
//! --walk-steps` with the keys its pairing compares), and a shape is compared with the
//! same shape `SCALE` times smaller in the same test. Counts do not depend on the machine's
//! speed or load, so they are compared exactly: the steps grow at most about linearly, and no
//! owner spends its budget on the full shape unless the test names it. The few shapes whose
//! work no walk counts yet are timed, each side the least time of three runs
//! (`common::least_time`): load on the host makes a run slower, never faster. Past `common::HANG`
//! a run has hung.

mod common;

use common::lsp::{Lsp, codes, uri};
use common::{Project, WALKING_OPT_IN_RULES, wait_or_hang};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::Path;
use std::process::Stdio;

/// How many times smaller the shape is that a shape's steps are compared with. Linear walks take
/// `SCALE` times the steps on the full shape, quadratic ones `SCALE²` times.
const SCALE: usize = 8;

/// The most the steps of an owner's walks may grow from the shape `SCALE` times smaller to the
/// shape, as `scripts/check_walk_shapes.py` bounds them from half the size to the size: about
/// `n^1.33`.
const MAX_STEP_GROWTH: f64 = 2.0 * SCALE as f64;

/// The smallest budget of an owner (64 steps per IR unit, at least 4,096): walks that take fewer
/// steps on the full shape are cheap at any size, and may well grow faster than it.
const MIN_BOUNDED_STEPS: u64 = 4096;

/// The output of `heki <args>` in the project, which must exit with one of `codes`.
fn run(p: &Project, args: &[&str], codes: &[i32]) -> Vec<u8> {
    let mut child = common::heki_command()
        .args(args)
        .current_dir(&p.dir)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // Read while it runs: output larger than a pipe would otherwise block it.
    let read = |mut pipe: Box<dyn Read + Send>| {
        std::thread::spawn(move || {
            let mut out = Vec::new();
            pipe.read_to_end(&mut out).unwrap();
            out
        })
    };
    let stdout = read(Box::new(child.stdout.take().unwrap()));
    let stderr = read(Box::new(child.stderr.take().unwrap()));
    let status = wait_or_hang(&mut child, &format!("heki {args:?}"));
    let stderr = String::from_utf8_lossy(&stderr.join().unwrap()).into_owned();
    assert!(
        status.code().is_some_and(|c| codes.contains(&c)),
        "heki {args:?}: {status:?}\n{stderr}"
    );
    stdout.join().unwrap()
}

/// The JSON `heki <args>` prints in the project, for the commands that count no walk steps
/// (`inspect`, `dump-facts`, `dump-open-premises`).
fn heki_json(p: &Project, args: &[&str]) -> Value {
    serde_json::from_slice(&run(p, args, &[0])).unwrap()
}

/// The rules the shapes here run: every default rule with its heuristic reports, and the opt-in
/// rules whose walks the shapes bound.
const EVERY_RULE: [&str; 3] = ["--heuristic", "--extend-select", WALKING_OPT_IN_RULES];

/// `heki check --output-format json` of the project, run once without counting: a shape that
/// guards only against a run that never ends, or a size too small to count that a test checks
/// next to a full one.
fn check(p: &Project) -> Vec<Value> {
    let args = [
        &["check"][..],
        &EVERY_RULE,
        &["--output-format", "json", "."],
    ]
    .concat();
    let out = run(p, &args, &[0, 1]);
    serde_json::from_slice(&out).unwrap()
}

/// The steps an owner's walks took in one run, summed over its budgets: of every function, or of
/// one.
#[derive(Debug, Default, Clone, Copy)]
struct Steps {
    taken: u64,
    /// How many budgets the owner made: one per question, for an owner that makes a budget each
    /// time it decides something.
    budgets: u64,
    /// The sum of the budgets' limits (an unmetered budget counts what it took).
    limits: u64,
    spent: bool,
}

/// The metered tables whose reads a shape is known to grow faster than the shape, by the name of
/// its test and the size the test checks it at (a test may check several shapes), each with the
/// loop that reads them (docs/development.md, "Analysis cost"): the steps of an owner named after
/// a table count the entries the table handed out. The list only shrinks: a test fails on a
/// listed table whose reads grow no faster than the shape.
const KNOWN_READS: &[(&str, usize, &[&str], &str)] = &[
    (
        "a_deletion_under_a_computed_name_stays_within_the_budget_of_its_function",
        64,
        &["index ProjectDecls kept answers"],
        "per name and class, `deleted` asks the kept MRO of the class again (`class_may_bind`), past the steps its budget counts",
    ),
    (
        "a_parameter_returned_across_a_long_chain_of_modules_stays_within_the_budgets",
        2_000,
        &[
            "index ProjectDecls::modules",
            "index ProjectDecls::elsewhere.globals",
            "index ProjectDecls::elsewhere.unnamed",
            "index ProjectDecls::getattr_called",
            "index ProjectDecls::rebound_elsewhere",
        ],
        "the walks of `forwarded` and `handed` from each module resolve the callee of every module they reach again (`call_rebound`), past the steps their budgets count",
    ),
    (
        "a_parameter_stored_through_a_long_chain_of_super_calls_is_resolved",
        400,
        &[
            "index ProjectDecls::modules",
            "index ProjectDecls::subclasses",
            "index ProjectDecls::production_subclasses",
        ],
        "the MRO of each class of the chain walks its bases (`depth_first_bases`), each call the lookups of a rebound member read each class of the receiver's MRO, as deep as the chain (`bound_on_class`), and the `super()` call of each class reads its subclasses, as many as the classes below it, for those with more than one base (`super_tails`)",
    ),
    (
        "calls_of_a_method_of_a_wide_class_graph_look_up_its_overrides_once",
        400,
        &["index ProjectDecls::subclasses"],
        "per call, `instance_targets_complete` reaches every subclass of the receiver's class and asks each whether it runs a target",
    ),
    (
        "calls_on_a_class_deep_in_a_chain_of_bases_look_up_its_definitions_once",
        400,
        &[
            "index ProjectDecls::modules",
            "index ProjectDecls::rebound_owners",
            "index ProjectDecls::elsewhere.held",
            "index ProjectDecls::elsewhere.on_instances",
            "index ProjectDecls::elsewhere.unnamed_on_classes",
            "index ProjectDecls::elsewhere.hooked_classes",
        ],
        "per call, the lookups of a rebound member read each class of the receiver's MRO, as deep as the chain (`instance_lookup_rebound`), and ask of each whether a special method is stored on it (`bound_on_class`)",
    ),
    (
        "calls_ruling_out_different_subclasses_share_one_walk",
        SCALE,
        &[
            "index ProjectDecls::modules",
            "index ProjectDecls kept answers",
        ],
        "per definition along the receiver's MRO, `rules_out` asks the MRO of each subclass, and `method_read_runs_no_code` reads the methods of each class",
    ),
    (
        "classes_passed_into_a_chain_share_one_graph_budget",
        50,
        &[
            "index ProjectIndex::files",
            "index ProjectIndex::func_files",
        ],
        "per class passed, `passed_classes` reads the summary of each helper of the chain again (`object_classes`)",
    ),
    (
        "getters_returning_an_attribute_of_self_decide_its_class_once",
        SCALE,
        &["index ProjectDecls::subclasses"],
        "per call, `instance_targets_complete` reaches every subclass of the receiver's class and asks each whether it runs a target",
    ),
    (
        "initializers_handing_self_down_a_helper_chain_reach_each_helper_at_most_twice",
        1_000,
        &[
            "index ProjectIndex::files",
            "index ProjectIndex::func_files",
        ],
        "per call site, `construction_at_call` follows the object through the parameters of every helper below it and reads each helper's summary (EFF201 `handed_objects`)",
    ),
    (
        "keys_fixed_below_the_objects_pair_with_each_object",
        600,
        &[
            "index ProjectIndex::files",
            "index ProjectIndex::func_files",
        ],
        "per relay and object, `construction_at_call` follows the object through the parameters of every relay below it and reads each relay's summary (`passed_object`)",
    ),
    (
        "loops_over_a_base_of_many_subclasses_scan_them_once",
        400,
        &["index ProjectDecls::subclasses"],
        "per loop over the base, whether the `__getitem__` its next item runs is every implementation (`subscript_targets_complete`) reaches every subclass of the base (`instance_targets_complete`)",
    ),
    (
        "members_inherited_from_a_stdlib_container_through_a_deep_hierarchy",
        200,
        &["index ProjectDecls::subclasses"],
        "the MRO of each class of the chain walks its bases (`depth_first_bases`), as deep as the chain",
    ),
    (
        "modules_binding_a_fixture_stop_at_the_budget_of_its_module",
        600,
        &["index ProjectDecls::modules"],
        "per test module, the fixture lookup reads the modules of every conftest it walks (`renamed_binding`)",
    ),
    (
        "origins_through_calls_returning_their_argument_pass_the_budget",
        1_000,
        &[
            "index ProjectIndex::files",
            "index ProjectIndex::func_files",
            "index ProjectIndex::reverse_call_graph",
            "index call graph out sites",
        ],
        "propagation recomputes the functions of the chain again as each callee changes (`callgraph::recompute`), each time reading the summaries and call sites of the chain",
    ),
    (
        "past_the_budget_a_module_may_read_any_private_name",
        400,
        &["index ProjectDecls::modules"],
        "`split_module` tries each dotted prefix of a name, and each name of the chain of attributes is one part longer",
    ),
    (
        "repeated_dict_lookups_through_a_deep_hierarchy_check_the_base_once",
        512,
        &[
            "index ProjectDecls::modules",
            "index ProjectDecls::elsewhere.held",
        ],
        "per lookup, `member_type` reads the stores of each class of the receiver's MRO (`attr_store`), as deep as the chain",
    ),
    (
        "returned_phis_of_calls_on_the_previous_value_are_walked_once",
        1_000,
        &[
            "index ProjectIndex::files",
            "index ProjectIndex::func_files",
            "index ProjectIndex::reverse_call_graph",
            "index call graph out sites",
        ],
        "propagation recomputes the functions of the chain again as each callee changes (`callgraph::recompute`), each time reading the summaries and call sites of the chain",
    ),
    (
        "tests_after_a_ruled_out_common_base_read_a_bounded_part",
        SCALE,
        &["index ProjectDecls::subclasses"],
        "per call, `instance_targets_complete` reaches every subclass of the receiver's class and asks each whether it runs a target",
    ),
    (
        "tests_of_one_class_on_one_declared_class_share_one_walk",
        SCALE,
        &["index ProjectDecls::subclasses"],
        "per call, `instance_targets_complete` reaches every subclass of the receiver's class and asks each whether it runs a target",
    ),
    (
        "the_names_a_chain_of_attributes_off_an_import_makes_stop_at_the_budget",
        400,
        &["index ProjectDecls::modules"],
        "`split_module` tries each dotted prefix of a name, and each name of the chain of attributes is one part longer",
    ),
];

/// The tables [`KNOWN_READS`] lists for the shape of size `n` of the running test, which the
/// test harness runs on a thread named after it.
fn known_reads(n: usize) -> &'static [&'static str] {
    let thread = std::thread::current();
    let test = thread.name().unwrap_or_default();
    let test = test.rsplit("::").next().unwrap_or(test);
    (KNOWN_READS.iter())
        .find(|(name, size, ..)| *name == test && *size == n)
        .map_or(&[], |(_, _, tables, _)| tables)
}

/// The steps of each owner, of all its functions (`None`) and of each function by qualified name
/// (an unmetered budget, over a whole rule run, under the empty name).
type StepsByOwner = BTreeMap<(String, Option<String>), Steps>;

/// `heki check --output-format json --walk-steps` of the project: its diagnostics and the steps
/// of its walks.
fn check_counted(p: &Project) -> (Vec<Value>, StepsByOwner) {
    check_counted_with(p, &EVERY_RULE)
}

fn check_counted_with(p: &Project, rules: &[&str]) -> (Vec<Value>, StepsByOwner) {
    let path = p.dir.join(".walk-steps.json");
    let steps = ["--walk-steps", path.to_str().unwrap(), "."];
    let args = [&["check"][..], rules, &["--output-format", "json"], &steps].concat();
    let out = run(p, &args, &[0, 1]);
    (serde_json::from_slice(&out).unwrap(), walk_steps(&path))
}

fn walk_steps(path: &Path) -> StepsByOwner {
    let records: Vec<Value> =
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let mut out = StepsByOwner::new();
    for r in &records {
        let owner = r["owner"].as_str().unwrap().to_owned();
        let taken = r["taken"].as_u64().unwrap();
        let limit = r["limit"].as_u64().unwrap_or(taken);
        let function = r["function"].as_str().unwrap_or_default().to_owned();
        for key in [(owner.clone(), None), (owner, Some(function))] {
            let steps = out.entry(key).or_default();
            steps.taken += taken;
            steps.budgets += 1;
            steps.limits += limit;
            steps.spent |= r["spent"].as_bool().unwrap();
        }
    }
    out
}

/// The owners and functions whose walks take more than [`MAX_STEP_GROWTH`] times the steps from
/// `small` to `large`, each with its counts. Where the large run spends a budget, its steps are
/// those of the budget, proportional to the function: the limits are compared, which grow faster
/// when an owner makes a budget per item of the function instead of one for all.
fn step_growth(small: &StepsByOwner, large: &StepsByOwner) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for (key, l) in large {
        let Some(s) = small.get(key) else {
            continue;
        };
        if l.taken < MIN_BOUNDED_STEPS {
            continue;
        }
        let (before, after) = if l.spent {
            (s.limits, l.limits)
        } else {
            (s.taken, l.taken)
        };
        let growth = after as f64 / before.max(1) as f64;
        if growth > MAX_STEP_GROWTH {
            out.push((
                key.0.clone(),
                format!(
                    "{key:?}: {before} steps at size / {SCALE}, {after} at size ({growth:.1} times)"
                ),
            ));
        }
    }
    out
}

/// `heki check --output-format json` of `shape(n)`, after checking its walks against those of
/// `shape(n / SCALE)`: each owner's steps grow at most [`MAX_STEP_GROWTH`] times, and no owner
/// spends its budget on the full shape.
fn check_linear(n: usize, shape: impl Fn(usize) -> Project) -> Vec<Value> {
    check_past_budgets(n, &[], shape)
}

/// [`check_linear`] of a shape made to pass the budgets of `owners`, which its full size spends:
/// a walk past its budget answers open instead of walking on. An owner spending its budget
/// where no test expects it is a walk that grew faster than the function.
fn check_past_budgets(n: usize, owners: &[&str], shape: impl Fn(usize) -> Project) -> Vec<Value> {
    past_budgets(n, owners, shape, check_counted)
}

/// [`check_past_budgets`] of what `counted` runs and counts the steps of.
fn past_budgets<T>(
    n: usize,
    owners: &[&str],
    shape: impl Fn(usize) -> Project,
    counted: impl Fn(&Project) -> (T, StepsByOwner),
) -> T {
    let (small, large) = (shape(n / SCALE), shape(n));
    let (_, small_steps) = counted(&small);
    let (diags, large_steps) = counted(&large);
    let known = known_reads(n);
    let (listed, grown): (Vec<_>, Vec<_>) = (step_growth(&small_steps, &large_steps).into_iter())
        .partition(|(owner, _)| known.contains(&owner.as_str()));
    let grown: Vec<String> = grown.into_iter().map(|(_, growth)| growth).collect();
    assert!(
        grown.is_empty(),
        "the walks take steps growing faster than the shape of size {n}:\n{}",
        grown.join("\n")
    );
    let taken = |steps: &StepsByOwner, table: &str| {
        (steps.get(&(table.to_owned(), None))).map_or(0, |s| s.taken)
    };
    let linear: Vec<String> = (known.iter())
        .filter(|table| !listed.iter().any(|(owner, _)| owner == **table))
        .map(|table| {
            let (before, after) = (taken(&small_steps, table), taken(&large_steps, table));
            format!("{table}: {before} at size / {SCALE}, {after} at size")
        })
        .collect();
    assert!(
        linear.is_empty(),
        "these reads grow no faster than the shape of size {n}, remove them from KNOWN_READS:\n{}",
        linear.join("\n")
    );
    let spent: Vec<&str> = large_steps
        .iter()
        .filter(|((_, function), steps)| function.is_none() && steps.spent)
        .map(|((owner, _), _)| owner.as_str())
        .collect();
    let mut expected = owners.to_vec();
    expected.sort_unstable();
    assert_eq!(
        spent, expected,
        "the owners spending their budgets on the full shape"
    );
    diags
}

/// What `timed` (a result and the time it took) gives at the sizes `small` and `large`, after
/// checking that the least time of three runs at `large` stays below 30 times that at `small`,
/// plus 5 s for the fixed cost of a run ([`common::least_time`]): for the work of a shape that
/// no walk counts. Ten times the size takes about ten times as long where the work is linear,
/// and a hundred times where it is quadratic.
fn timed_linear<T: PartialEq + std::fmt::Debug>(
    small: usize,
    large: usize,
    timed: impl Fn(usize) -> (T, std::time::Duration),
) -> (T, T) {
    let (small_out, small_time) = common::least_time(|| timed(small));
    let limit = small_time * 30 + std::time::Duration::from_secs(5);
    let (large_out, large_time) = common::least_time_below(limit, || timed(large));
    assert!(
        large_time < limit,
        "{small_time:?} at size {small}, {large_time:?} at size {large}"
    );
    (small_out, large_out)
}

/// A loop over a worklist that tests its item against `checks` classes, each test followed by
/// `continue`, and narrows another value in an inner `while ... and ...` loop.
fn narrowing_loop(checks: usize) -> String {
    let mut lines = vec![
        "import ast".to_owned(),
        String::new(),
        String::new(),
        "def scan(pending, current, tail, proven):".to_owned(),
        "    while pending:".to_owned(),
    ];
    for i in 0..checks {
        lines.push(format!("        if isinstance(current, ast.C{i}):"));
        lines.push("            continue".to_owned());
    }
    lines.extend(
        [
            "        if isinstance(current, ast.UnaryOp):",
            "            if proven:",
            "                while isinstance(tail, ast.UnaryOp) and isinstance(tail.op, ast.Not):",
            "                    tail = tail.operand",
            "                continue",
            "            continue",
        ]
        .map(str::to_owned),
    );
    lines.join("\n") + "\n"
}

/// Each `continue` makes the loop header's phis an input of themselves: the narrowing a
/// branch on such a phi implies is found once per entered block, not once per path.
#[test]
fn narrowing_through_a_loop_with_many_continues_takes_linear_time() {
    check_linear(32, |checks| {
        let p = Project::new(&format!("bounds_narrowing_{checks}"));
        p.write("m.py", &narrowing_loop(checks));
        p
    });
}

/// A value a loop carries, which an `isinstance` test of an ABC lets through, then `steps`
/// branches each unpacking it from a tuple, reading it back from a list, and calling a method on
/// it and on the result: results of the value a phi joins, which the loop's back edge joins
/// again, and the displays holding it, each read at its position once.
fn open_value_chain(steps: usize) -> String {
    let mut lines = vec![
        "from abc import ABC".to_owned(),
        String::new(),
        String::new(),
        "class Node(ABC):".to_owned(),
        "    def child(self) -> \"Node\":".to_owned(),
        "        return self".to_owned(),
        String::new(),
        String::new(),
        "def walk(source, flags):".to_owned(),
        "    node = Node()".to_owned(),
        "    for flag in flags:".to_owned(),
        "        if isinstance(source, Node):".to_owned(),
        "            node = source".to_owned(),
    ];
    for i in 0..steps {
        lines.push(format!("        if flag == {i}:"));
        lines.push("            found, key = node, flag".to_owned());
        lines.push("            [found][key].child().child()".to_owned());
    }
    lines.push("    return node".to_owned());
    lines.join("\n") + "\n"
}

/// The values an open value flows into are each found once, however many results read from it.
#[test]
fn values_an_open_value_flows_into_take_linear_time() {
    check_linear(64, |steps| {
        let p = Project::new(&format!("bounds_open_values_{steps}"));
        p.write("m.py", &open_value_chain(steps));
        p
    });
}

/// A receiver a loop carries through `steps` branches, each joining it with an item of a list
/// and handing it on through a copy, before a change of what its cached method returns: every
/// join and copy of the receiver the change rests on.
fn joined_receiver_chain(steps: usize) -> String {
    let mut lines = vec![
        "from functools import cache".to_owned(),
        String::new(),
        String::new(),
        "class Store:".to_owned(),
        "    @cache".to_owned(),
        "    def rows(self, key: str) -> list[str]:".to_owned(),
        "        return [key]".to_owned(),
        String::new(),
        String::new(),
        "def walk(stores: list[Store], flags):".to_owned(),
        "    store = Store()".to_owned(),
        "    for flag in flags:".to_owned(),
    ];
    for i in 0..steps {
        lines.push(format!("        if flag == {i}:"));
        lines.push("            store = stores[flag]".to_owned());
        lines.push("        kept = store".to_owned());
        lines.push("        store = kept".to_owned());
    }
    lines.push("    store.rows(\"k\").append(\"v\")".to_owned());
    lines.join("\n") + "\n"
}

/// Whether the code establishes the class of a receiver is decided once for each value of the
/// function, however many joins and copies lead to it.
#[test]
fn whether_a_receivers_class_is_established_takes_linear_time() {
    let found = check_linear(400, |steps| {
        let p = Project::new(&format!("bounds_established_receiver_{steps}"));
        p.write("m.py", &joined_receiver_chain(steps));
        p
    });
    let changes: Vec<&Value> = (found.iter())
        .filter(|d| d["rule_code"] == "MUT114")
        .collect();
    assert_eq!(changes.len(), 1, "{found:#?}");
    assert_eq!(changes[0]["certainty"], "heuristic");
}

/// `pairs` classes each with a method `export` that another class binds in its body, and one
/// such method changing what a cached method of its class returns.
fn borrowed_methods(pairs: usize) -> String {
    let mut lines = vec![
        "from functools import cache".to_owned(),
        String::new(),
        String::new(),
        "class Store:".to_owned(),
        "    @cache".to_owned(),
        "    def rows(self, key):".to_owned(),
        "        return [key]".to_owned(),
        String::new(),
        "    def export(self):".to_owned(),
        "        self.rows(1).append(2)".to_owned(),
        String::new(),
        String::new(),
        "class Live:".to_owned(),
        "    export = Store.export".to_owned(),
    ];
    for i in 0..pairs {
        lines.push(String::new());
        lines.push(String::new());
        lines.push(format!("class Model{i}:"));
        lines.push("    def export(self):".to_owned());
        lines.push("        return self.id".to_owned());
        lines.push(String::new());
        lines.push(String::new());
        lines.push(format!("class View{i}:"));
        lines.push(format!("    export = Model{i}.export"));
    }
    lines.join("\n") + "\n"
}

/// Whether another class binds a method is looked up once for each method, among the bindings
/// of its own class and subclasses, however many classes bind a method of the same name.
#[test]
fn methods_other_classes_bind_take_linear_time() {
    let found = check_linear(2000, |pairs| {
        let p = Project::new(&format!("bounds_borrowed_methods_{pairs}"));
        p.write("m.py", &borrowed_methods(pairs));
        p
    });
    let changes: Vec<&Value> = (found.iter())
        .filter(|d| d["rule_code"] == "MUT114")
        .collect();
    assert_eq!(changes.len(), 1, "{found:#?}");
    assert_eq!(changes[0]["certainty"], "heuristic");
}

/// A class declaring a `TypeIs` method that `n` subclasses override, and `n` methods of the
/// base class each testing a value with it on `self`: every definition the call may run is read
/// for each test.
fn predicate_family(n: usize) -> String {
    let mut lines = vec![
        "from typing import TypeIs".to_owned(),
        String::new(),
        String::new(),
        "class Base:".to_owned(),
        "    def is_x(self, v: object) -> TypeIs[int]:".to_owned(),
        "        return isinstance(v, int)".to_owned(),
    ];
    for i in 0..n {
        lines.push(String::new());
        lines.push(format!("    def use{i}(self, v: int | str) -> object:"));
        lines.push("        if self.is_x(v):".to_owned());
        lines.push("            return v".to_owned());
        lines.push("        return v.upper()".to_owned());
    }
    for i in 0..n {
        lines.extend([
            String::new(),
            String::new(),
            format!("class Sub{i}(Base):"),
            "    def is_x(self, v: object) -> TypeIs[int]:".to_owned(),
            "        return isinstance(v, int)".to_owned(),
        ]);
    }
    lines.join("\n") + "\n"
}

/// The definitions a predicate method call may run are listed once per class and method, not
/// once per test.
#[test]
fn predicate_methods_of_a_wide_family_take_linear_time() {
    check_linear(16, |n| {
        let p = Project::new(&format!("bounds_predicate_family_{n}"));
        p.write("m.py", &predicate_family(n));
        p
    });
}

/// A function accumulating a list, after `lines` assignments that each branch on a condition
/// and bind a new name: its blocks and variables both grow with `lines`.
fn accumulator_after(lines: usize) -> String {
    let mut out = vec!["def accumulate(items, flag, f, g):".to_owned()];
    for i in 0..lines {
        out.push(format!("    v{i} = f({i}) if flag else g({i})"));
    }
    out.push("    acc = []".to_owned());
    out.push("    for i in items:".to_owned());
    out.push("        acc = acc + [i]".to_owned());
    out.push("    return acc".to_owned());
    out.join("\n") + "\n"
}

/// A popped item added to itself `doublings` times, then queued: every step reads one value
/// twice.
fn doubled_popped_item(doublings: usize) -> String {
    let mut out = vec![
        "def drain(n):".to_owned(),
        "    src = [1, 2]".to_owned(),
        "    a0 = src.pop()".to_owned(),
    ];
    for i in 1..=doublings {
        out.push(format!("    a{i} = a{p} + a{p}", p = i - 1));
    }
    out.push("    q = [1, 2]".to_owned());
    out.push("    for i in range(n):".to_owned());
    out.push(format!("        q.append(a{doublings})"));
    out.push("        q.pop(0)".to_owned());
    out.push("    q.clear()".to_owned());
    out.join("\n") + "\n"
}

/// The kind of a value built by a chain of expressions that each read one operand twice is
/// answered once per value: a chain of 40 finishes at once and gets the verdict of a chain of 2.
#[test]
fn doubled_operands_are_walked_once_per_value() {
    let opt120 = |doublings: usize| {
        let p = Project::new(&format!("bounds_doubled_{doublings}"));
        p.write("m.py", &doubled_popped_item(doublings));
        check(&p)
            .iter()
            .filter(|d| d["rule_code"] == "OPT120")
            .count()
    };
    assert_eq!(opt120(40), opt120(2));
}

/// The proof state holds a fact per variable per block: a function whose state would pass its
/// budget gets no `OPT` finding, and a small one keeps its finding.
#[test]
fn a_function_past_its_proof_state_budget_gets_no_finding() {
    let shape = |lines: usize| {
        let p = Project::new(&format!("bounds_state_{lines}"));
        p.write("m.py", &accumulator_after(lines));
        p
    };
    let opt = |found: Vec<Value>| found.iter().filter(|d| d["rule_code"] == "OPT101").count();
    assert_eq!(opt(check(&shape(2))), 1);
    assert_eq!(opt(check_linear(200, shape)), 0);
}

/// An `async def` that calls a blocking method of a local instance after a loop passing a
/// value back through `links` assignments, one link per pass of the type inference.
fn chain_before_blocking_call(links: usize) -> String {
    let mut out = vec![
        "import time".to_owned(),
        String::new(),
        String::new(),
        "class Slow:".to_owned(),
        "    def wait(self):".to_owned(),
        "        time.sleep(1)".to_owned(),
        String::new(),
        String::new(),
        "async def chain(items):".to_owned(),
        "    s = Slow()".to_owned(),
    ];
    for k in 0..=links {
        out.push(format!("    v{k} = None"));
    }
    out.push("    for i in items:".to_owned());
    for k in 0..links {
        out.push(format!("        v{k} = v{}", k + 1));
    }
    out.push(format!("        v{links} = 1"));
    out.push("    s.wait()".to_owned());
    out.push("    return v0".to_owned());
    out.join("\n") + "\n"
}

/// The type inference takes a bounded number of passes: past them it keeps no type of the
/// function, so the receiver of `s.wait()` is unknown and nothing is reported.
#[test]
fn types_past_the_inference_pass_bound_are_unknown() {
    let shape = |links: usize| {
        let p = Project::new(&format!("bounds_passes_{links}"));
        p.write("m.py", &chain_before_blocking_call(links));
        p
    };
    let blocking = |found: Vec<Value>| found.iter().filter(|d| d["rule_code"] == "EFF101").count();
    assert_eq!(blocking(check(&shape(4))), 1);
    assert_eq!(blocking(check_linear(30, shape)), 0);
}

/// A loop rebinding a string to a chain of `links` library calls, each on the declared result of
/// the one before (`text.strip().lower()...`, `kb/ecosystem/typeshed_stdlib.tsv`).
fn chain_of_declared_results(links: usize) -> String {
    let chain = ".strip().lower()".repeat(links);
    format!(
        "def chain(text: str, items: list[str]) -> str:\n    for _ in items:\n        text = text{chain}\n    return text\n"
    )
}

/// Each declared result is one lookup of a row along a precomputed MRO: the steps grow with
/// the chain, not faster.
#[test]
fn declared_results_of_a_long_chain_take_linear_steps() {
    check_linear(50, |links| {
        let p = Project::new(&format!("bounds_declared_{links}"));
        p.write("m.py", &chain_of_declared_results(links));
        p
    });
}

/// `n` call-graph components that call none of each other: two functions calling each other,
/// one of which always blocks, a helper calling into them, and a handler on the event loop
/// calling the helper.
fn independent_components(n: usize) -> String {
    let mut source = String::from("import time\n");
    for k in 0..n {
        source += &format!(
            "\n\ndef ping_{k}(depth: int) -> None:\n    if depth:\n        pong_{k}(depth - 1)\n    time.sleep(0.1)\n\n\ndef pong_{k}(depth: int) -> None:\n    if depth:\n        ping_{k}(depth - 1)\n\n\ndef helper_{k}() -> None:\n    ping_{k}(3)\n\n\nasync def handler_{k}() -> None:\n    helper_{k}()\n"
        );
    }
    source
}

/// Propagation solves the components of one level of the call graph together and each of them
/// once: the steps grow with the components, and every handler is reported through its own
/// helper and cycle, however many components share a level.
#[test]
fn many_independent_call_graph_components_take_linear_steps() {
    let n = 400;
    let found = check_linear(n, |n| {
        let p = Project::new(&format!("bounds_components_{n}"));
        p.write("m.py", &independent_components(n));
        p
    });
    let handlers: BTreeSet<String> = (found.iter())
        .filter(|d| d["rule_code"] == "EFF101")
        .map(|d| d["qualname"].as_str().unwrap_or_default().to_owned())
        .collect();
    assert_eq!(handlers.len(), n, "{found:#?}");
}

/// A class whose `__init__` binds an attribute to a client, then `links` attributes in turn each
/// to the one before, and an `async def` calling the client's blocking method through the last.
fn attribute_chain_before_blocking_call(links: usize) -> String {
    let mut out = vec![
        "import httpx".to_owned(),
        String::new(),
        String::new(),
        "class Holder:".to_owned(),
        "    def __init__(self):".to_owned(),
        "        self.a0 = httpx.Client()".to_owned(),
    ];
    for k in 1..=links {
        out.push(format!("        self.a{k} = self.a{}", k - 1));
    }
    out.push(String::new());
    out.push("    async def handle(self):".to_owned());
    out.push(format!(
        "        self.a{links}.get(\"https://example.com\")"
    ));
    out.join("\n") + "\n"
}

/// The types of a module's attributes are a fixpoint over the functions storing them, each
/// inferred again a bounded number of times when an attribute it reads grew: past the bound the
/// stores reading attributes bind values of unknown type, so the receiver of the call is unknown
/// and nothing is reported.
#[test]
fn attributes_past_the_store_join_rounds_are_unknown() {
    let shape = |links: usize| {
        let p = Project::new(&format!("bounds_store_rounds_{links}"));
        p.write("m.py", &attribute_chain_before_blocking_call(links));
        p
    };
    let blocking = |found: Vec<Value>| found.iter().filter(|d| d["rule_code"] == "EFF101").count();
    assert_eq!(blocking(check(&shape(2))), 1);
    assert_eq!(blocking(check_linear(30, shape)), 0);
}

/// `classes` classes whose `__init__` binds an attribute to a client and another to the first,
/// and whose `reset` stores both again, one from what the other holds: each method reads names
/// being decided, so each is a function of the fixpoint. Each class's `async def` calls the
/// client's blocking method through the second attribute.
fn classes_storing_what_they_read(classes: usize) -> String {
    let mut out = vec!["import httpx".to_owned(), String::new()];
    for c in 0..classes {
        out.extend([
            format!("class Holder{c}:"),
            "    def __init__(self):".to_owned(),
            "        self.client = httpx.Client()".to_owned(),
            "        self.active = self.client".to_owned(),
            String::new(),
            "    def reset(self):".to_owned(),
            "        self.items = [self.active]".to_owned(),
            "        self.active = self.client".to_owned(),
            String::new(),
            "    async def handle(self):".to_owned(),
            "        self.active.get(\"https://example.com\")".to_owned(),
            String::new(),
        ]);
    }
    out.join("\n") + "\n"
}

/// The fixpoint over a module's storing functions takes steps in proportion to them: a visit
/// asks the reads of the function's last inference again, and infers it again only when one
/// gives something else.
#[test]
fn store_types_take_steps_linear_in_the_storing_functions() {
    let shape = |classes: usize| {
        let p = Project::new(&format!("bounds_store_fixpoint_{classes}"));
        p.write("m.py", &classes_storing_what_they_read(classes));
        p
    };
    let found = check_linear(400, shape);
    let blocking: Vec<&Value> = found
        .iter()
        .filter(|d| d["rule_code"] == "EFF101")
        .collect();
    assert_eq!(blocking.len(), 1);
    let message = blocking[0]["message"].as_str().unwrap();
    assert!(message.contains("(+399 more async call sites"), "{message}");
}

/// A class taking `__iter__` from `Sequence` and `classes` subclasses, each with a method that
/// iterates an instance of the base and changes what the cached method of an item returns.
fn subclasses_iterating_their_base(classes: usize) -> String {
    let mut out: Vec<String> = [
        "from collections.abc import Sequence",
        "from functools import cache",
        "",
        "class Header(str):",
        "    @cache",
        "    def fields(self, sep: str) -> list[str]:",
        "        return self.split(sep)",
        "",
        "class Rows(Sequence[Header]):",
        "    def __init__(self, lines: list[str]) -> None:",
        "        self.lines = lines",
        "",
        "    def __len__(self) -> int:",
        "        return len(self.lines)",
        "",
        "    def __getitem__(self, index: int) -> Header:",
        "        return Header(self.lines[index])",
        "",
    ]
    .map(str::to_owned)
    .to_vec();
    for c in 0..classes {
        out.extend([
            format!("class Table{c}(Rows):"),
            "    def merge(self, other: Rows) -> None:".to_owned(),
            "        for row in other:".to_owned(),
            "            row.fields(\",\").append(\"x\")".to_owned(),
            String::new(),
        ]);
    }
    out.join("\n") + "\n"
}

/// Whether a class an iterated instance may be binds `__iter__` is decided once per class: the
/// loops over the base in hundreds of its subclasses scan the subclasses once, not once per loop.
#[test]
fn loops_over_a_base_of_many_subclasses_scan_them_once() {
    let shape = |classes: usize| {
        let p = Project::new(&format!("bounds_iterated_base_{classes}"));
        p.write("m.py", &subclasses_iterating_their_base(classes));
        p
    };
    let found = check_linear(400, shape);
    let changes = found.iter().filter(|d| d["rule_code"] == "MUT114").count();
    assert_eq!(changes, 400);
}

/// `classes` `dict` subclasses, each with its own `get` handing back what `super().get` reads
/// with the default it is passed, and a function per class changing what the cached method of a
/// value it reads by that `get` returns.
fn own_gets_handing_on_their_default(classes: usize) -> String {
    let mut out: Vec<String> = [
        "from functools import cache",
        "",
        "class Header:",
        "    @cache",
        "    def fields(self, sep: str) -> list[str]:",
        "        return [sep]",
        "",
    ]
    .map(str::to_owned)
    .to_vec();
    for c in 0..classes {
        out.extend([
            format!("class Headers{c}(dict[str, Header]):"),
            "    def get(self, key, default=None):".to_owned(),
            "        return super().get(key.lower(), default)".to_owned(),
            String::new(),
            format!("def edit{c}(headers: Headers{c}) -> None:"),
            "    headers.get(\"content\").fields(\",\").append(\"x\")".to_owned(),
            String::new(),
        ]);
    }
    out.join("\n") + "\n"
}

/// What each own `get` returns is inferred once with its default holding `None` and once with
/// it holding an instance of its own, and what the method its `super()` call finds reads is
/// decided per class: hundreds of such classes take steps linear in them.
#[test]
fn own_gets_handing_on_their_default_take_steps_linear_in_the_classes() {
    let shape = |classes: usize| {
        let p = Project::new(&format!("bounds_own_gets_{classes}"));
        p.write("m.py", &own_gets_handing_on_their_default(classes));
        p
    };
    let found = check_linear(400, shape);
    let changes = found.iter().filter(|d| d["rule_code"] == "MUT114").count();
    assert_eq!(changes, 400);
}

/// A class tracing `methods` methods of its base through `super()`, and as many subclasses, each
/// deriving from it and from a class of its own that defines one of the methods: each subclass
/// puts another class between the tracing class and its base.
fn super_past_many_tails(methods: usize) -> String {
    let mut out: Vec<String> = ["import time", "", "class Api:"]
        .map(str::to_owned)
        .to_vec();
    for m in 0..methods {
        out.extend([
            format!("    def call{m}(self):"),
            "        time.sleep(1)".to_owned(),
        ]);
    }
    out.extend([String::new(), "class Traced(Api):".to_owned()]);
    for m in 0..methods {
        out.extend([
            format!("    async def call{m}(self):"),
            format!("        return super().call{m}()"),
        ]);
    }
    for m in 0..methods {
        out.extend([
            String::new(),
            format!("class Device{m}(Api):"),
            format!("    def call{m}(self):"),
            "        return None".to_owned(),
            String::new(),
            format!("class TracedDevice{m}(Traced, Device{m}):"),
            "    pass".to_owned(),
        ]);
    }
    out.join("\n") + "\n"
}

/// `super()` in a class looks a name up along the parts past it of its subclasses' MROs only up to
/// a fixed number of such parts: hundreds of subclasses each adding a base, and hundreds of
/// names, take steps linear in them, not their product. Past the limit each call runs the base's
/// method as its own MRO finds it, with no exact claim.
#[test]
fn super_past_many_subclass_mros_takes_steps_linear_in_them() {
    let shape = |methods: usize| {
        let p = Project::new(&format!("bounds_super_tails_{methods}"));
        p.write("m.py", &super_past_many_tails(methods));
        p
    };
    let found = check_linear(400, shape);
    let heuristic = |d: &&Value| d["rule_code"] == "EFF101" && d["certainty"] == "heuristic";
    assert_eq!(found.iter().filter(heuristic).count(), 400);
    assert_eq!(
        found.iter().filter(|d| d["rule_code"] == "EFF101").count(),
        400
    );
}

/// A function of four `bool` flags with `sections` sections, each raising unless one of the
/// first two flags holds, choosing a copy of a cached result or the result itself by a third
/// flag, and changing it under a test of the third and a nested test of the fourth, and again on
/// the side that keeps the result.
fn copies_chosen_under_flags(sections: usize) -> String {
    let mut out: Vec<String> = [
        "from functools import cache",
        "",
        "@cache",
        "def settings(lang: str) -> dict:",
        "    return {\"lang\": lang}",
        "",
        "def render(lang, a: bool, b: bool, c: bool, d: bool):",
    ]
    .map(str::to_owned)
    .to_vec();
    for s in 0..sections {
        let guard = ["a", "b"][s % 2];
        let (chosen, nested) = if s % 4 < 2 { ("c", "d") } else { ("d", "c") };
        out.extend([
            format!("    if not {guard}:"),
            format!("        raise ValueError({s})"),
            format!("    v = settings(lang).copy() if {chosen} else settings(lang)"),
            format!("    if {chosen}:"),
            format!("        if {nested}:"),
            format!("            v[\"title\"] = {s}"),
            format!("    if not {chosen}:"),
            format!("        v[\"seen\"] = {s}"),
        ]);
    }
    out.join("\n") + "\n"
}

/// Whether the copy a test chose is what a change under a test of the same flag changes reads
/// the outcomes between the edge into the merge and the change, up the dominator tree, not every
/// pair of outcomes on the way to both: hundreds of sections, each after the tests of the ones
/// before, take steps linear in them, and the change on the side that keeps the cached result
/// is reported in each.
#[test]
fn changes_of_copies_chosen_under_flags_read_the_outcomes_on_the_way_once() {
    let shape = |sections: usize| {
        let p = Project::new(&format!("bounds_flag_chosen_copies_{sections}"));
        p.write("m.py", &copies_chosen_under_flags(sections));
        p
    };
    let found = check_linear(240, shape);
    let changes = found.iter().filter(|d| d["rule_code"] == "MUT114");
    let lines: Vec<u64> = changes.map(|d| d["line"].as_u64().unwrap()).collect();
    let shared_side: Vec<u64> = (0..240).map(|s| 15 + 8 * s).collect();
    assert_eq!(lines, shared_side);
}

/// [`classes_storing_what_they_read`], each class with a function reading what its methods
/// store: the stores are decided over the module's storing functions, and the per-unit rules
/// read the inference of every function.
fn readers_of_stored_attributes(classes: usize) -> String {
    let mut out = classes_storing_what_they_read(classes);
    for c in 0..classes {
        out.push_str(&format!(
            "def read{c}(h: Holder{c}):\n    items = list(h.items)\n    for item in items:\n        item.get(\"https://example.com\")\n    return h.active\n\n"
        ));
    }
    out
}

/// The inferences kept for the stores' completion and shared by the per-unit rules of a module
/// take steps linear in its functions, and every rule together infers each function about as
/// often as one rule alone: one `cell stores` budget is made per inference of a function.
#[test]
fn the_per_unit_rules_of_a_module_share_its_kept_inferences() {
    let shape = |classes: usize| {
        let p = Project::new(&format!("bounds_kept_inferences_{classes}"));
        p.write("m.py", &readers_of_stored_attributes(classes));
        p
    };
    check_linear(400, shape);
    let p = shape(400);
    let inferences = |rules: &[&str]| {
        let path = p.dir.join(".walk-steps.json");
        let args = [
            &["check", "--output-format", "json"][..],
            rules,
            &["--walk-steps", path.to_str().unwrap(), "."],
        ]
        .concat();
        run(&p, &args, &[0, 1]);
        let records: Vec<Value> =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        (records.iter())
            .filter(|r| r["owner"] == "cell stores")
            .count()
    };
    let (every, one) = (inferences(&EVERY_RULE), inferences(&["--select", "EFF101"]));
    assert!(
        one > 0 && every <= 2 * one,
        "{every} inferences under every rule, {one} under EFF101"
    );
}

/// One `async def` that constructs `objects` clients and reads an attribute of each, whose stores
/// a subclass's `__init__` makes too, and reads it of one more under as many names.
fn constructed_objects_read(objects: usize) -> String {
    let mut out: Vec<String> = [
        "import time",
        "",
        "",
        "class Remote:",
        "    def send(self):",
        "        time.sleep(1)",
        "",
        "",
        "class Client:",
        "    @property",
        "    def backend(self) -> Remote:",
        "        return Remote()",
        "",
        "",
        "Client.backend = Remote()",
        "",
        "",
        "class Quiet(Client):",
        "    def __init__(self):",
        "        self.backend = 1",
        "",
        "",
        "async def run():",
        "    shared = Client()",
    ]
    .map(str::to_owned)
    .to_vec();
    for k in 0..objects {
        out.extend([
            format!("    c{k} = Client()"),
            format!("    c{k}.backend.send()"),
            format!("    s{k} = shared"),
            format!("    s{k}.backend.send()"),
        ]);
    }
    out.join("\n") + "\n"
}

/// Whether a function hands an object it constructs to other code is walked once per object, over
/// the names it binds to it: linear in the objects and in the names. Each read is exact, since no
/// code stores the attribute but the subclass's `__init__`.
#[test]
fn reads_of_constructed_objects_take_linear_steps() {
    let shape = |objects: usize| {
        let p = Project::new(&format!("bounds_constructed_objects_{objects}"));
        p.write("m.py", &constructed_objects_read(objects));
        p
    };
    let diags = check_linear(200, shape);
    let found: Vec<&Value> = (diags.iter())
        .filter(|d| d["rule_code"] == "EFF101")
        .collect();
    // One report stands for the calls of one function that all wait.
    let message = found[0]["message"].as_str().unwrap();
    assert!(found.len() == 1 && found[0]["certainty"] == "exact" && message.contains("(+399 more"));
}

/// One class whose `methods` methods each store a client in an attribute of their own, and as
/// many `async def`s each calling the client's blocking method through one of them. No
/// `__init__` binds an attribute, so only the methods' stores give the class of the receiver.
fn attributes_stored_by_methods(methods: usize) -> String {
    let mut out = vec![
        "import httpx".to_owned(),
        String::new(),
        String::new(),
        "class Holder:".to_owned(),
    ];
    for k in 0..methods {
        out.extend([
            format!("    def connect{k}(self):"),
            format!("        self.a{k} = httpx.Client()"),
            String::new(),
            format!("    async def handle{k}(self):"),
            format!("        self.a{k}.get(\"https://example.com\")"),
            String::new(),
        ]);
    }
    out.join("\n") + "\n"
}

/// The attributes only other methods than `__init__` store are decided in the module's store
/// fixpoint, from every store of each: a class with many such methods takes steps in proportion
/// to them, and each read of an attribute finds the class its stores give.
#[test]
fn attributes_stored_by_many_methods_take_steps_linear_in_the_methods() {
    let shape = |methods: usize| {
        let p = Project::new(&format!("bounds_method_stores_{methods}"));
        p.write("m.py", &attributes_stored_by_methods(methods));
        p
    };
    let found = check_linear(400, shape);
    let blocking: Vec<&Value> = found
        .iter()
        .filter(|d| d["rule_code"] == "EFF101")
        .collect();
    assert_eq!(blocking.len(), 1, "{found:#?}");
    let message = blocking[0]["message"].as_str().unwrap();
    assert!(message.contains("(+399 more async call sites"), "{message}");
}

/// A class whose `__init__` binds an attribute to a client and makes `stores` stores of other
/// attributes, each one `store(k)` writes, and an `async def` calling the client's blocking
/// method.
fn many_attribute_stores(stores: usize, store: impl Fn(usize) -> String) -> String {
    let mut out = vec![
        "import httpx".to_owned(),
        String::new(),
        String::new(),
        "class Holder:".to_owned(),
        "    def __init__(self):".to_owned(),
        "        self.client = httpx.Client()".to_owned(),
    ];
    out.extend((0..stores).map(|k| format!("        {}", store(k))));
    out.push(String::new());
    out.push("    async def handle(self):".to_owned());
    out.push("        self.client.get(\"https://example.com\")".to_owned());
    out.join("\n") + "\n"
}

/// The stores through an instance's namespace are found in one pass over the function: the
/// aliases of every namespace it loads, and the names their keys hold from the function's table
/// of definitions. Stores of other attributes keep the client's type.
#[test]
fn stores_through_namespaces_are_found_in_one_pass() {
    let shape = |stores: usize| {
        let p = Project::new(&format!("bounds_namespace_stores_{stores}"));
        let text = many_attribute_stores(stores, |k| format!("self.__dict__[\"a{k}\"] = {k}"));
        p.write("m.py", &text);
        p
    };
    let blocking = |found: Vec<Value>| found.iter().filter(|d| d["rule_code"] == "EFF101").count();
    assert_eq!(blocking(check_linear(2000, shape)), 1);
}

/// A function that may take its mapping from another namespace in each of many branches, and
/// after each adds to the item `"__all__"` of the one it has and hands it on: the branches each
/// mapping comes through are followed once for all the changes, and once for all the calls.
#[test]
fn namespaces_joined_in_many_branches_are_followed_once() {
    let shape = |branches: usize| {
        let mut lines = vec![
            "def add(ns, name):".to_owned(),
            "    ns[\"__all__\"].append(name)".to_owned(),
            String::new(),
            String::new(),
            "def export(f, tables, flags):".to_owned(),
            "    ns = f.__globals__".to_owned(),
        ];
        for k in 0..branches {
            lines.push(format!("    if flags[{k}]:"));
            lines.push(format!("        ns = tables[{k}].__globals__"));
            lines.push(format!("    ns[\"__all__\"].append(\"n{k}\")"));
            lines.push(format!("    add(ns, \"m{k}\")"));
        }
        let p = Project::new(&format!("bounds_joined_namespaces_{branches}"));
        p.write("m.py", &(lines.join("\n") + "\n"));
        p
    };
    // The walks over what the function changes follow each choice of a mapping too.
    check_past_budgets(400, &["summary::walks"], shape);
}

/// The names `setattr` stores are read from the function's table of definitions, each in a
/// constant number of steps.
#[test]
fn names_setattr_stores_are_read_from_a_table() {
    let shape = |stores: usize| {
        let p = Project::new(&format!("bounds_setattr_stores_{stores}"));
        let text = many_attribute_stores(stores, |k| format!("setattr(self, \"a{k}\", {k})"));
        p.write("m.py", &text);
        p
    };
    let blocking = |found: Vec<Value>| found.iter().filter(|d| d["rule_code"] == "EFF101").count();
    assert_eq!(blocking(check_linear(2000, shape)), 1);
}

/// The receivers of stores under a name the code does not give, each an item of the one before
/// it, and class objects in displays nested in each other: where a receiver comes from and what
/// reads a display are decided once per value.
#[test]
fn receivers_and_displays_of_class_objects_are_followed_once() {
    let shape = |n: usize| {
        let p = Project::new(&format!("bounds_unnamed_receivers_{n}"));
        let mut lines = vec![
            "class A:".to_owned(),
            "    pass".to_owned(),
            String::new(),
            String::new(),
            "def install(target, name):".to_owned(),
            "    setattr(target, name, None)".to_owned(),
            String::new(),
            String::new(),
            "def fill(rows, name):".to_owned(),
            "    r0 = rows[0]".to_owned(),
            "    d0 = [A]".to_owned(),
        ];
        for i in 1..=n {
            let before = i - 1;
            lines.push(format!("    r{i} = r{before}[0]"));
            lines.push(format!("    setattr(r{i}, name, None)"));
            lines.push(format!("    install(r{i}, name)"));
            lines.push(format!("    d{i} = [A, d{before}]"));
        }
        lines.push(format!("    return d{n}"));
        p.write("m.py", &(lines.join("\n") + "\n"));
        p
    };
    check_linear(2000, shape);
}

/// A class whose `__setstate__` hands its state through `copies` copies to `stores` stores under
/// a name the code does not give, then pads and (with `namespace`) writes through its namespace;
/// its `handle` calls a blocking method on the client `__init__` binds.
fn restoring_class(
    name: &str,
    copies: usize,
    stores: usize,
    padding: usize,
    namespace: bool,
) -> String {
    let mut lines = vec![
        format!("class {name}:"),
        "    def __init__(self):".to_owned(),
        "        self.client = httpx.Client()".to_owned(),
        String::new(),
        "    def __setstate__(self, state, key):".to_owned(),
        "        s0 = state".to_owned(),
    ];
    lines.extend((1..=copies).map(|i| format!("        s{i} = s{}", i - 1)));
    lines.extend((0..stores).map(|_| format!("        setattr(self, key, s{copies})")));
    lines.extend((0..padding).map(|i| format!("        pad{i} = {i}")));
    if namespace {
        lines.push("        ns = self.__dict__".to_owned());
        lines.push("        ns[\"a\"] = 1".to_owned());
    }
    lines.extend(
        [
            "",
            "    async def handle(self):",
            "        self.client.get(\"https://example.com\")",
            "",
            "",
        ]
        .map(str::to_owned),
    );
    lines.join("\n")
}

/// The store budget's steps of `Probe.__setstate__` in a project of one `Probe` class.
fn store_steps(p: &Project, copies: usize, padding: usize, namespace: bool) -> Steps {
    let text = restoring_class("Probe", copies, STORES, padding, namespace);
    p.write("m.py", &format!("import httpx\n\n\n{text}"));
    let (_, steps) = check_counted(p);
    steps[&(
        "store targets".to_owned(),
        Some("Probe.__setstate__".to_owned()),
    )]
}

const STORES: usize = 101;

/// The steps the walk finding the aliases of a namespace takes before it reads their uses.
const WALK_STEPS: i64 = 2;

/// The state copies and pads of a `__setstate__` whose stores leave exactly the steps of that
/// walk, so that the first read of a use of the namespace finds none.
///
/// The steps the stores take grow linearly with the copies, and what a spent budget leaves is
/// read from the steps taken: a walk that finds none counts its own step, so a spent function
/// took `left_after_the_stores + 1` steps more than the stores need. That is measured on
/// functions of three sizes that spend the budget, and the sizes solve for the steps of the walk.
fn copies_and_pads_leaving_the_walk() -> (usize, usize) {
    let p = Project::new("bounds_store_budget_probe");
    let at = |copies, pads| store_steps(&p, copies, pads, true);
    let plain = |copies| store_steps(&p, copies, 60, false).taken as i64;
    let (base, next) = (plain(300), plain(301));
    let stores_taken = |copies: usize| base + (next - base) * (copies as i64 - 300);
    let (copies, pads) = (520_usize, 0_usize);
    let (spent, more_copies, more_pads) =
        (at(copies, pads), at(copies + 1, pads), at(copies, pads + 1));
    assert!(spent.spent && more_copies.spent && more_pads.spent);
    let left = |taken: u64, copies: usize| taken as i64 - stores_taken(copies) - 1;
    let left_here = left(spent.taken, copies);
    let per_copy = left(more_copies.taken, copies + 1) - left_here;
    let per_pad = more_pads.taken as i64 - spent.taken as i64;
    assert!(per_copy < 0 && per_pad > 0, "{per_copy} {per_pad}");
    // Copies and pads change the steps left only by multiples of their common factor.
    fn gcd(a: i64, b: i64) -> i64 {
        if b == 0 { a.abs() } else { gcd(b, a % b) }
    }
    let common = gcd(per_copy, per_pad);
    assert_eq!(
        (WALK_STEPS - left_here) % common,
        0,
        "the steps of a copy ({per_copy}) and of a pad ({per_pad}) share the factor {common}, \
         which does not divide the steps of the walk ({WALK_STEPS}) less those left \
         ({left_here}): no size leaves exactly the steps of the walk"
    );
    for fewer in 0..per_pad {
        let left_after = left_here - per_copy * fewer;
        let more_pads = WALK_STEPS - left_after;
        if more_pads < 0 || more_pads % per_pad != 0 {
            continue;
        }
        let found = (
            copies - fewer as usize,
            pads + (more_pads / per_pad) as usize,
        );
        let walk_left = at(found.0, found.1);
        assert!(walk_left.spent, "{walk_left:?}");
        assert_eq!(left(walk_left.taken, found.0), WALK_STEPS);
        return found;
    }
    panic!("no size leaves the steps of the walk: {per_copy} {per_pad}");
}

/// The stores of a function share one budget with the walks that read what they store. Once a
/// `__setstate__` spends it on following its state, later stores and the namespace it writes are
/// stores of unknown names, so no attribute of the class keeps its type: where the stores spend
/// it (`Spent`), and where the first read of the namespace's uses does (`WalkLeft`). A function within it keeps
/// its attributes' types.
#[test]
fn a_function_past_its_store_budget_stores_attributes_of_unknown_names() {
    let (copies, pads) = copies_and_pads_leaving_the_walk();
    let p = Project::new("bounds_store_budget");
    let text = [
        "import httpx\n\n\n".to_owned(),
        restoring_class("Spent", copies, STORES + 20, 0, true),
        restoring_class("WalkLeft", copies, STORES, pads, true),
        restoring_class("Within", 10, 3, 0, true),
    ]
    .concat();
    p.write("m.py", text.trim_end_matches('\n'));
    let (found, steps) = check_counted(&p);
    let spent = |class: &str| {
        steps[&(
            "store targets".to_owned(),
            Some(format!("{class}.__setstate__")),
        )]
            .spent
    };
    assert!(spent("Spent") && spent("WalkLeft") && !spent("Within"));
    let blocking: Vec<&str> = found
        .iter()
        .filter(|d| d["rule_code"] == "EFF101")
        .map(|d| d["qualname"].as_str().unwrap())
        .collect();
    assert_eq!(blocking, vec!["Within.handle"], "{found:#?}");
}

/// A class whose `__init__` binds `pairs` pairs of attributes to clients, a `reset` binding
/// each first one to its second (`self.a0 = self.d0`), and an `async def` calling the client's
/// blocking method through the first; with `touched`, another module stores into `d0`.
fn one_function_storing_what_it_reads(pairs: usize, touched: bool) -> Project {
    let p = Project::new(&format!("bounds_store_dependencies_{pairs}_{touched}"));
    let mut out = vec![
        "import httpx".to_owned(),
        String::new(),
        String::new(),
        "class Holder:".to_owned(),
        "    def __init__(self):".to_owned(),
    ];
    for k in 0..pairs {
        out.push(format!("        self.d{k} = httpx.Client()"));
        out.push(format!("        self.a{k} = httpx.Client()"));
    }
    out.push(String::new());
    out.push("    def reset(self):".to_owned());
    out.extend((0..pairs).map(|k| format!("        self.a{k} = self.d{k}")));
    out.push(String::new());
    out.push("    async def handle(self):".to_owned());
    out.push("        self.a0.get(\"https://example.com\")".to_owned());
    p.write("m.py", &(out.join("\n") + "\n"));
    if touched {
        let other = "import httpx\n\nfrom m import Holder\n\n\ndef touch(holder: Holder):\n    holder.d0 = httpx.Client(timeout=1)\n";
        p.write("other.py", other);
    }
    p
}

/// What the stores of each attribute read is kept once per storing function, not once per
/// attribute: a function storing many attributes, each from another one, keeps its reads once,
/// and the attributes whose types another module's store may change are found in one walk over
/// the functions. The store into `d0` elsewhere makes the types of every attribute `reset`
/// stores those of the first round, which do not type `a0`.
#[test]
fn the_names_a_function_stores_and_reads_are_kept_once() {
    let blocking = |found: Vec<Value>| found.iter().filter(|d| d["rule_code"] == "EFF101").count();
    let alone = |pairs: usize| one_function_storing_what_it_reads(pairs, false);
    assert_eq!(blocking(check_linear(2000, alone)), 1);
    let touched = |pairs: usize| one_function_storing_what_it_reads(pairs, true);
    assert_eq!(blocking(check_linear(2000, touched)), 0);
}

/// A class whose `__init__` binds `links` attributes to clients, a method per attribute after
/// the first binding it to the one before (`def m1(self): self.a1 = self.a0`), and an
/// `async def` calling the client's blocking method through the last.
fn methods_storing_down_a_chain(links: usize) -> String {
    let mut out = vec![
        "import httpx".to_owned(),
        String::new(),
        String::new(),
        "class Holder:".to_owned(),
        "    def __init__(self):".to_owned(),
    ];
    out.extend((0..links).map(|k| format!("        self.a{k} = httpx.Client()")));
    for k in 1..links {
        out.push(String::new());
        out.push(format!("    def m{k}(self):"));
        out.push(format!("        self.a{k} = self.a{}", k - 1));
    }
    out.push(String::new());
    out.push("    async def handle(self):".to_owned());
    out.push(format!(
        "        self.a{}.get(\"https://example.com\")",
        links - 1
    ));
    out.join("\n") + "\n"
}

/// Methods each storing an attribute from the one before keep one dependency each, however
/// long the chain of their reads.
#[test]
fn a_chain_of_stores_across_methods_keeps_one_dependency_per_method() {
    let shape = |links: usize| {
        let p = Project::new(&format!("bounds_store_chain_{links}"));
        p.write("m.py", &methods_storing_down_a_chain(links));
        p
    };
    let blocking = |found: Vec<Value>| found.iter().filter(|d| d["rule_code"] == "EFF101").count();
    assert_eq!(blocking(check_linear(2000, shape)), 1);
}

/// A class whose `__init__` stores an attribute, with a chain of two thousand subclasses, and a
/// thousand functions reading the attribute on an instance of it: the classes whose code may
/// store into the instance (the subclasses and the bases of each) are walked once, each class
/// at most twice, not along the bases of each subclass in turn.
#[test]
fn the_classes_storing_into_a_deep_subclass_chain_are_walked_once() {
    let shape = |k: usize| {
        let (depth, functions) = (250 * k, 125 * k);
        let mut lines = vec![
            "import httpx".to_owned(),
            String::new(),
            String::new(),
            "class C0:".to_owned(),
            "    def __init__(self) -> None:".to_owned(),
            "        self.client = httpx.Client()".to_owned(),
        ];
        for i in 1..depth {
            lines.push(String::new());
            lines.push(String::new());
            lines.push(format!("class C{i}(C{}):", i - 1));
            lines.push("    pass".to_owned());
        }
        for i in 0..functions {
            lines.push(String::new());
            lines.push(String::new());
            lines.push(format!("async def use{i}(node: C0) -> None:"));
            lines.push("    node.client.get(\"https://example.com\")".to_owned());
        }
        let p = Project::new(&format!("bounds_store_family_{k}"));
        p.write("m.py", &(lines.join("\n") + "\n"));
        p
    };
    let blocking = |found: Vec<Value>| found.iter().filter(|d| d["rule_code"] == "EFF101").count();
    assert_eq!(blocking(check_linear(SCALE, shape)), 1);
}

/// A class whose module stores a shared object over an inherited getter and whose `__setstate__`
/// restores the namespace, with many subclasses, and as many functions reading it on a value of
/// the class, and on one of each subclass: what the instances may hold of their own is found once
/// per class read (`ProjectDecls::held_on_instances`), not over every subclass for every read.
#[test]
fn what_the_instances_of_a_wide_family_hold_is_found_once_per_class() {
    let shape = |k: usize| {
        let n = 100 * k;
        let mut lines = vec![
            "import time\n\n\nclass Remote:\n    def send(self) -> None:\n        time.sleep(1)"
                .to_owned(),
            "\n\nclass Service:\n    @property\n    def client(self) -> Remote:\n        return Remote()"
                .to_owned(),
            "\n\nclass Shared(Service):\n    def __setstate__(self, state):\n        self.__dict__.update(state)\n\n\nShared.client = Remote()".to_owned(),
        ];
        for i in 0..n {
            lines.push(format!("\n\nclass Handler{i}(Shared):\n    pass"));
        }
        for i in 0..n {
            for (name, class) in [
                ("base", "Shared".to_owned()),
                ("own", format!("Handler{i}")),
            ] {
                lines.push(format!(
                    "\n\nasync def {name}{i}(s: {class}) -> None:\n    s.client.send()"
                ));
            }
        }
        let p = Project::new(&format!("bounds_held_on_instances_{k}"));
        p.write("m.py", &(lines.join("\n") + "\n"));
        p
    };
    let blocking = |found: Vec<Value>| found.iter().filter(|d| d["rule_code"] == "EFF101").count();
    assert_eq!(blocking(check_linear(SCALE, shape)), 1);
}

/// A base whose `__init__` assigns `self.__class__`, with many subclasses whose async methods
/// each call a method of their own through `self`: runtime `__class__` mutations are outside R1
/// and add no per-lookup subclass walk.
#[test]
fn the_family_of_a_class_swap_is_walked_once() {
    let shape = |k: usize| {
        let n = 50 * k;
        let mut lines = vec![
            "import time".to_owned(),
            String::new(),
            String::new(),
            "class Skill:".to_owned(),
            "    def __init__(self, name: str) -> None:".to_owned(),
            "        self.__class__ = type(name, (type(self),), {})".to_owned(),
        ];
        for i in 0..n {
            lines.extend([
                String::new(),
                String::new(),
                format!("class Sub{i}(Skill):"),
                "    def helper(self) -> None:".to_owned(),
                "        time.sleep(1)".to_owned(),
                String::new(),
                "    async def run(self) -> None:".to_owned(),
                "        self.helper()".to_owned(),
            ]);
        }
        let p = Project::new(&format!("bounds_class_swap_family_{k}"));
        p.write("m.py", &(lines.join("\n") + "\n"));
        p
    };
    let blocking = |found: Vec<Value>| found.iter().filter(|d| d["rule_code"] == "EFF101").count();
    assert_eq!(blocking(check_linear(SCALE, shape)), 50 * SCALE);
}

/// A base whose method many subclasses override, and as many functions that each rule out a
/// different subclass with a failed `isinstance` test before calling the method: the subclasses
/// are walked once per method (`ProjectDecls::overriding_definitions`), and each call filters
/// that answer by the classes it rules out, instead of a walk per set of classes ruled out.
#[test]
fn calls_ruling_out_different_subclasses_share_one_walk() {
    let shape = |k: usize| {
        let n = 125 * k;
        let mut lines = vec![
            "import time".to_owned(),
            String::new(),
            String::new(),
            "class Base:".to_owned(),
            "    def fetch(self) -> None:".to_owned(),
            "        pass".to_owned(),
        ];
        for i in 0..n {
            lines.extend([
                String::new(),
                String::new(),
                format!("class Sub{i}(Base):"),
                "    def fetch(self) -> None:".to_owned(),
                "        time.sleep(1)".to_owned(),
            ]);
        }
        for i in 0..n {
            lines.extend([
                String::new(),
                String::new(),
                format!("async def use{i}(b: Base) -> None:"),
                format!("    if isinstance(b, Sub{i}):"),
                "        return".to_owned(),
                "    b.fetch()".to_owned(),
            ]);
        }
        let p = Project::new(&format!("bounds_ruled_out_subclasses_{k}"));
        p.write("m.py", &(lines.join("\n") + "\n"));
        p
    };
    check_linear(SCALE, shape);
}

/// Many classes deriving from both a declared class and a tested one, and as many functions that
/// each test a value of the declared class with the tested one: the subclasses are walked once
/// per declared and tested class (`ProjectDecls::first_subclasses_of_both`), instead of a walk
/// per test.
#[test]
fn tests_of_one_class_on_one_declared_class_share_one_walk() {
    let shape = |k: usize| {
        let n = 125 * k;
        let mut lines = vec![
            "import time".to_owned(),
            String::new(),
            String::new(),
            "class Storage:".to_owned(),
            "    pass".to_owned(),
            String::new(),
            String::new(),
            "class Flushing:".to_owned(),
            "    def flush(self) -> None:".to_owned(),
            "        time.sleep(1)".to_owned(),
        ];
        for i in 0..n {
            lines.extend([
                String::new(),
                String::new(),
                format!("class Both{i}(Storage, Flushing):"),
                "    pass".to_owned(),
            ]);
        }
        for i in 0..n {
            lines.extend([
                String::new(),
                String::new(),
                format!("async def use{i}(s: Storage) -> None:"),
                "    if isinstance(s, Flushing):".to_owned(),
                "        s.flush()".to_owned(),
            ]);
        }
        let p = Project::new(&format!("bounds_intersection_subclasses_{k}"));
        p.write("m.py", &(lines.join("\n") + "\n"));
        p
    };
    check_linear(SCALE, shape);
}

/// [`tests_of_one_class_on_one_declared_class_share_one_walk`] through a protocol that one class
/// implements: the shared subclasses are walked once, and each test reads only as many of them
/// as one type holds before the protocol counts whole.
#[test]
fn protocol_tests_on_one_declared_class_share_one_walk() {
    let shape = |k: usize| {
        let n = 125 * k;
        let mut lines: Vec<String> = [
            "import time",
            "from typing import Protocol, runtime_checkable",
            "",
            "",
            "class Storage:",
            "    pass",
            "",
            "",
            "@runtime_checkable",
            "class Flusher(Protocol):",
            "    def flush(self) -> None: ...",
            "",
            "",
            "class Provider:",
            "    def flush(self) -> None:",
            "        time.sleep(1)",
        ]
        .map(str::to_owned)
        .to_vec();
        for i in 0..n {
            lines.extend([
                String::new(),
                String::new(),
                format!("class Both{i}(Storage, Provider):"),
                "    pass".to_owned(),
            ]);
        }
        for i in 0..n {
            lines.extend([
                String::new(),
                String::new(),
                format!("async def use{i}(s: Storage) -> None:"),
                "    if isinstance(s, Flusher):".to_owned(),
                "        s.flush()".to_owned(),
            ]);
        }
        let p = Project::new(&format!("bounds_intersection_protocol_{k}"));
        p.write("m.py", &(lines.join("\n") + "\n"));
        p
    };
    check_linear(SCALE, shape);
}

/// Calls on a union of three protocols, each implemented by as many classes as a call follows
/// (`CHA_CANDIDATE_LIMIT`), each implementer overridden by many subclasses, and a fourth
/// protocol implemented by more: each call dispatches on the implementers of every protocol
/// member, and on the fourth protocol's own class, as on the protocol alone, never on more
/// classes than the protocols list.
#[test]
fn calls_on_a_union_of_protocols_dispatch_on_the_listed_implementers() {
    let shape = |k: usize| {
        let (subclasses, functions) = (5 * k, 125 * k);
        let mut lines: Vec<String> = ["import time", "from typing import Protocol"]
            .map(str::to_owned)
            .to_vec();
        for p in 0..4 {
            lines.extend([
                String::new(),
                String::new(),
                format!("class P{p}(Protocol):"),
                "    def get_stats(self) -> dict: ...".to_owned(),
                String::new(),
                format!("    def tag{p}(self) -> None: ..."),
            ]);
            let implementers = if p == 3 { 9 } else { 8 };
            for i in 0..implementers {
                lines.extend([
                    String::new(),
                    String::new(),
                    format!("class I{p}x{i}:"),
                    "    def get_stats(self) -> dict:".to_owned(),
                    "        return {}".to_owned(),
                    String::new(),
                    format!("    def tag{p}(self) -> None:"),
                    "        pass".to_owned(),
                ]);
                for j in 0..subclasses {
                    lines.extend([
                        String::new(),
                        String::new(),
                        format!("class S{p}x{i}x{j}(I{p}x{i}):"),
                        "    def get_stats(self) -> dict:".to_owned(),
                        "        time.sleep(1)".to_owned(),
                        "        return {}".to_owned(),
                    ]);
                }
            }
        }
        for i in 0..functions {
            lines.extend([
                String::new(),
                String::new(),
                format!("async def use{i}(v: P0 | P1 | P2 | P3) -> None:"),
                "    v.get_stats()".to_owned(),
            ]);
        }
        let p = Project::new(&format!("bounds_union_of_protocols_{k}"));
        p.write("m.py", &(lines.join("\n") + "\n"));
        p
    };
    check_linear(SCALE, shape);
}

/// [`protocol_tests_on_one_declared_class_share_one_walk`] after a test that rules out the class
/// every shared subclass derives from, for a protocol and for a class: each test reads no more
/// of the shared subclasses than one type holds, whatever the value rules out.
#[test]
fn tests_after_a_ruled_out_common_base_read_a_bounded_part() {
    let shape = |k: usize| {
        let n = 125 * k;
        let mut lines: Vec<String> = [
            "import time",
            "from typing import Protocol, runtime_checkable",
            "",
            "",
            "class Storage:",
            "    pass",
            "",
            "",
            "class Group(Storage):",
            "    pass",
            "",
            "",
            "@runtime_checkable",
            "class Flusher(Protocol):",
            "    def flush(self) -> None: ...",
            "",
            "",
            "class Provider:",
            "    def flush(self) -> None:",
            "        time.sleep(1)",
        ]
        .map(str::to_owned)
        .to_vec();
        for i in 0..n {
            lines.extend([
                String::new(),
                String::new(),
                format!("class Both{i}(Group, Provider):"),
                "    pass".to_owned(),
            ]);
        }
        for (i, tested) in (0..n).flat_map(|i| [(i, "Flusher"), (i, "Provider")]) {
            lines.extend([
                String::new(),
                String::new(),
                format!("async def use_{tested}_{i}(s: Storage) -> None:"),
                "    if isinstance(s, Group):".to_owned(),
                "        return".to_owned(),
                format!("    if isinstance(s, {tested}):"),
                "        s.flush()".to_owned(),
            ]);
        }
        let p = Project::new(&format!("bounds_intersection_ruled_out_base_{k}"));
        p.write("m.py", &(lines.join("\n") + "\n"));
        p
    };
    check_linear(SCALE, shape);
}

/// A getter returning an attribute of `self` that `__init__` binds after a long chain of
/// branches, on a class with a few dozen subclasses and called from a thousand functions, and the
/// same getter on a class with two thousand subclasses: the classes whose code may store into
/// the attribute are walked once per class and attribute (`ProjectDecls::held_attr`), the
/// branches once per store (`may_be_none`), and past `DISPATCH_CLASS_LIMIT` subclasses the
/// definitions a call may run are not listed.
#[test]
fn getters_returning_an_attribute_of_self_decide_its_class_once() {
    let shape = |k: usize| {
        let (branches, callers, subclasses) = (125 * k, 125 * k, 250 * k);
        let mut lines = vec![
            "import time".to_owned(),
            String::new(),
            String::new(),
            "class Waiter:".to_owned(),
            "    def wait(self) -> None:".to_owned(),
            "        time.sleep(1)".to_owned(),
        ];
        for (class, children) in [("Few", 40), ("Many", subclasses)] {
            lines.extend([
                String::new(),
                String::new(),
                format!("class {class}:"),
                "    def __init__(self, flags) -> None:".to_owned(),
                "        waiter = Waiter()".to_owned(),
            ]);
            for i in 0..branches {
                lines.push(format!("        if flags[{i}]:"));
                lines.push("            waiter = Waiter()".to_owned());
            }
            lines.extend([
                "        self._waiter = waiter".to_owned(),
                String::new(),
                "    def waiter(self):".to_owned(),
                "        return self._waiter".to_owned(),
            ]);
            for i in 0..children {
                lines.extend([
                    String::new(),
                    String::new(),
                    format!("class {class}{i}({class}):"),
                    "    pass".to_owned(),
                ]);
            }
            for i in 0..callers {
                lines.extend([
                    String::new(),
                    String::new(),
                    format!("async def use_{class}{i}(node: {class}) -> None:"),
                    "    node.waiter().wait()".to_owned(),
                ]);
            }
        }
        let p = Project::new(&format!("bounds_held_attr_{k}"));
        p.write("m.py", &(lines.join("\n") + "\n"));
        p
    };
    let found = check_linear(SCALE, shape);
    let blocking: Vec<&str> = found
        .iter()
        .filter(|d| d["rule_code"] == "EFF101")
        .map(|d| d["qualname"].as_str().unwrap())
        .collect();
    assert_eq!(blocking, ["use_Few0"]);
}

/// A function binding `names` variables in turn `bindings` times in all, each binding followed
/// by a generator expression reading every variable: closure cells bound many times, each read
/// by as many scopes. The values are of a wide container type, so that joining them costs more
/// than the rest of the work per binding. The function returns `_given` of a `Model` that a last
/// generator expression takes out of each variable. With `declared`, each variable is annotated
/// once.
fn cells_read_after_each_binding(bindings: usize, names: usize, declared: bool) -> String {
    let ty = format!("dict[str, list[tuple[{}]]]", vec!["Model"; 32].join(", "));
    let mut lines = vec![
        "class Model:".to_owned(),
        "    def __init__(self):".to_owned(),
        "        self._given = 1".to_owned(),
        String::new(),
        String::new(),
        format!("def load(i) -> {ty}:"),
        "    return {}".to_owned(),
        String::new(),
        String::new(),
        "def shape(xs, out):".to_owned(),
    ];
    if declared {
        lines.extend((0..names).map(|k| format!("    x{k}: {ty} = load({k})")));
    }
    let all: Vec<String> = (0..names).map(|k| format!("x{k}")).collect();
    for i in 0..bindings {
        lines.push(format!("    x{} = load({i})", i % names));
        lines.push(format!(
            "    out.append(sum(1 for _ in xs if {}))",
            all.join(" and ")
        ));
    }
    let given: Vec<String> = (0..names)
        .map(|k| format!("next(x{k}[\"k\"][0][0] for _ in xs)._given"))
        .collect();
    lines.push(format!("    return {}", given.join(", ")));
    lines.join("\n") + "\n"
}

/// The scopes created between the bindings of a closure cell read the values bound to it so far
/// as one joined fact, kept as the bindings are computed, not folded from every binding again per
/// scope. The cells keep their types: a forbidden read of `Model._given` per variable.
#[test]
fn scopes_reading_a_cell_bound_many_times_read_its_joined_fact() {
    let config = "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT203\"]\n\n\
                  [[tool.heki.read-owners]]\nname = \"given\"\ntargets = [\"m.Model._given\"]\n\
                  forbidden-readers = [\"m.shape\"]\n";
    for (names, declared) in [(1, false), (4, true)] {
        let found = check_linear(3_000, |bindings| {
            let p = Project::new(&format!("bounds_cells_{names}_{bindings}"));
            p.write("pyproject.toml", config).write(
                "m.py",
                &cells_read_after_each_binding(bindings, names, declared),
            );
            p
        });
        assert_eq!(
            found.iter().filter(|d| d["rule_code"] == "MUT203").count(),
            names
        );
    }
}

/// A list comprehension that stores `names` variables with assignment expressions, one per
/// condition, and reads them all in its element; the function then reads each one. Before
/// Python 3.12 the comprehension has a scope of its own, so each variable is a closure cell that
/// scope alone stores.
fn walrus_stores_in_one_comprehension(names: usize) -> String {
    let stores: Vec<String> = (0..names).map(|k| format!("if (v{k} := make())")).collect();
    let reads: Vec<String> = (0..names).map(|k| format!("v{k}._given")).collect();
    let lines = [
        "class Model:".to_owned(),
        "    def __init__(self):".to_owned(),
        "        self._given = 1".to_owned(),
        String::new(),
        String::new(),
        "def make() -> Model:".to_owned(),
        "    return Model()".to_owned(),
        String::new(),
        String::new(),
        "def shape(xs):".to_owned(),
        format!(
            "    out = [({},) for _ in xs {}]",
            reads.join(", "),
            stores.join(" ")
        ),
        format!("    return out, {}", reads.join(", ")),
    ];
    lines.join("\n") + "\n"
}

/// `reads` reads of one method, each bound to the same name on a branch of its own, so that each
/// reaches every join after it; the function then only names the method.
fn method_reads_into_one_name(reads: usize) -> String {
    let mut lines = vec![
        "from functools import cache\n\n\nclass Store:\n    @cache\n    def rows(self, key):"
            .to_owned(),
        "        return [key]\n\n    def export(self):\n        self.rows(1).append(2)".to_owned(),
        "\n\ndef pick(flags):\n    export = Store.export".to_owned(),
    ];
    for i in 0..reads {
        lines.push(format!("    if flags[{i}]:\n        export = Store.export"));
    }
    lines.push("    return export.__name__\n".to_owned());
    lines.join("\n")
}

/// Who runs a method read off a class is found once per variable the method goes through, however
/// many reads reach it: nothing runs it here, and the report of the method stays exact.
#[test]
fn reads_of_a_method_off_its_class_are_followed_once_per_variable() {
    let shape = |reads: usize| {
        let p = Project::new(&format!("bounds_taken_reads_{reads}"));
        p.write("pyproject.toml", "[project]\nname = \"t\"\n")
            .write("m.py", &method_reads_into_one_name(reads));
        p
    };
    let found = check_linear(2048, shape);
    let reports: Vec<&Value> = (found.iter().filter(|d| d["rule_code"] == "MUT114"))
        .map(|d| &d["certainty"])
        .collect();
    assert_eq!(reports, ["exact"]);
}

/// A function copying a member of one class to each of `classes` classes under a name it is handed
/// reads the values it infers once, not once per copy.
#[test]
fn members_copied_under_computed_names_are_read_in_linear_time() {
    let timed = |classes: usize| {
        let p = Project::new(&format!("bounds_copied_members_{classes}"));
        let adapters: String = (0..classes)
            .map(|i| format!("class Adapter{i}:\n    pass\n\n\n"))
            .collect();
        let copies: String = (0..classes)
            .map(|i| format!("    setattr(Adapter{i}, \"run\", getattr(Store, names[{i}]))\n"))
            .collect();
        let store = "from functools import cache\n\n\nclass Store:\n    @cache\n    \
                     def rows(self, key):\n        return [key]\n\n    \
                     def export(self):\n        self.rows(1).append(2)\n\n\n";
        p.write("pyproject.toml", "[project]\nname = \"t\"\n")
            .write(
                "m.py",
                &format!("{store}{adapters}def install(names):\n{copies}"),
            );
        let started = std::time::Instant::now();
        let args = [
            "check",
            "--select",
            "MUT114",
            "--output-format",
            "json",
            ".",
        ];
        let out = run(&p, &args, &[0]);
        let elapsed = started.elapsed();
        let found: Vec<Value> = serde_json::from_slice(&out).unwrap();
        let reports: Vec<String> = (found.iter())
            .map(|d| d["certainty"].as_str().unwrap().to_owned())
            .collect();
        (reports, elapsed)
    };
    let heuristic = || vec!["heuristic".to_owned()];
    assert_eq!(timed_linear(300, 3_000, timed), (heuristic(), heuristic()));
}

/// `methods` methods, each handing its `self` on to the one before it, the last one bound by
/// another class: that class's instances run the first, whose report is heuristic.
#[test]
fn methods_handing_their_self_on_are_followed_once_each() {
    let shape = |methods: usize| {
        let p = Project::new(&format!("bounds_handed_on_{methods}"));
        let steps: String = (1..=methods)
            .map(|i| {
                let before = i - 1;
                format!("\n    def step{i}(self):\n        Store.step{before}(self)\n")
            })
            .collect();
        let store = "from functools import cache\n\n\nclass Store:\n    @cache\n    \
                     def rows(self, key):\n        return [key]\n\n    \
                     def step0(self):\n        self.rows(1).append(2)\n";
        let live = format!("class Live:\n    step = Store.step{methods}\n");
        p.write("pyproject.toml", "[project]\nname = \"t\"\n")
            .write("m.py", &format!("{store}{steps}\n\n{live}"));
        p
    };
    let found = check_linear(512, shape);
    let reports: Vec<&Value> = (found.iter().filter(|d| d["rule_code"] == "MUT114"))
        .map(|d| &d["certainty"])
        .collect();
    assert_eq!(reports, ["heuristic"]);
}

/// A method handing its `self` to the methods of `classes` classes, which as many classes bind,
/// and as many classes calling a member of their own under a computed name: no pair of classes is
/// kept, and a computed name is looked up along the class it is read off alone, and not where
/// only classes deriving from that one run the member, however many methods they inherit.
#[test]
fn methods_many_classes_borrow_hand_their_self_on_in_linear_time() {
    const STORE: &str = "from functools import cache\n\n\nclass Store:\n    @cache\n    \
                         def rows(self, key):\n        return [key]\n\n    \
                         def validate(self):\n        self.rows(1).append(2)\n";
    let each = |classes: usize, text: &dyn Fn(usize) -> String| -> String {
        (0..classes).map(text).collect()
    };
    let borrowed = |classes: usize| {
        let fields = each(classes, &|i| {
            format!("class Field{i}:\n    def validate(self):\n        pass\n")
        });
        let calls = each(classes, &|i| format!("        Field{i}.validate(self)\n"));
        let records = each(classes, &|i| {
            format!("class Record{i}:\n    validate = Schema.validate\n")
        });
        format!(
            "{STORE}{fields}class Schema(Store):\n    def validate(self):\n        \
             Store.validate(self)\n{calls}{records}"
        )
    };
    let computed = |classes: usize| {
        let handlers = each(classes, &|i| {
            format!(
                "class Handler{i}(Base):\n    def handle{i}(self):\n        \
                 Root.run(self)\n\n    def dispatch(self, name):\n        \
                 getattr(Handler{i}, name)(self)\n"
            )
        });
        let shared = each(classes / 10, &|i| {
            format!("    def shared{i}(self):\n        Root.run(self)\n")
        });
        format!(
            "{STORE}class Root:\n    def run(self):\n        pass\nclass Base(Root):\n\
             {shared}{handlers}"
        )
    };
    let timed = |label: &str, text: &dyn Fn(usize) -> String, classes: usize| {
        let p = Project::new(&format!("bounds_borrowed_{label}_{classes}"));
        p.write("pyproject.toml", "[project]\nname = \"t\"\n")
            .write("m.py", &text(classes));
        let args = [
            "check",
            "--select",
            "MUT114",
            "--output-format",
            "json",
            ".",
        ];
        let started = std::time::Instant::now();
        let out = run(&p, &args, &[0, 1]);
        let elapsed = started.elapsed();
        let found: Vec<Value> = serde_json::from_slice(&out).unwrap();
        let reports: Vec<String> = (found.iter())
            .map(|d| d["certainty"].as_str().unwrap().to_owned())
            .collect();
        (reports, elapsed)
    };
    let both = |certainty: &str| (vec![certainty.to_owned()], vec![certainty.to_owned()]);
    let found = timed_linear(300, 3_000, |n| timed("shared", &borrowed, n));
    assert_eq!(found, both("heuristic"));
    let found = timed_linear(300, 3_000, |n| timed("computed", &computed, n));
    assert_eq!(found, both("exact"));
}

/// The store of its own each read of such a cell sees is found with a fact per block and cell,
/// within the budget of the comprehension: past it a read sees every value the cell may hold,
/// here still a `Model`. Each read in the function is of `Model._given`, and so are those of the
/// element, reported once at the comprehension.
#[test]
fn reads_of_cells_a_comprehension_stores_stay_within_its_budget() {
    let config = "[project]\nname = \"t\"\nrequires-python = \">=3.11\"\n\n\
                  [tool.heki.lint]\nselect = [\"MUT203\"]\n\n[[tool.heki.read-owners]]\n\
                  name = \"given\"\ntargets = [\"m.Model._given\"]\nforbidden-readers = [\"m\"]\n";
    let names = 256;
    let found = check_past_budgets(names, &["cell stores"], |names| {
        let p = Project::new(&format!("bounds_walrus_stores_{names}"));
        p.write("pyproject.toml", config)
            .write("m.py", &walrus_stores_in_one_comprehension(names));
        p
    });
    assert_eq!(
        found.iter().filter(|d| d["rule_code"] == "MUT203").count(),
        names + 1
    );
}

/// A class whose `__init__` stores `attrs` clients, `attrs` subclasses of it, a function deleting
/// an attribute of one of them under a computed name and then one by name, and a read of the
/// first client on the event loop.
fn deletions_through_a_wide_family(attrs: usize) -> String {
    let mut lines = vec![
        "import httpx".to_owned(),
        String::new(),
        String::new(),
        "class Wide:".to_owned(),
        "    def __init__(self) -> None:".to_owned(),
    ];
    lines.extend((0..attrs).map(|k| format!("        self.a{k} = httpx.Client()")));
    for k in 0..attrs {
        lines.extend([String::new(), String::new(), format!("class Sub{k}(Wide):")]);
        lines.push("    pass".to_owned());
    }
    lines.extend([
        String::new(),
        String::new(),
        "def drop(item: Wide, name: str) -> None:".to_owned(),
        "    delattr(item, name)".to_owned(),
        "    del item.a0".to_owned(),
        String::new(),
        String::new(),
        "async def fetch(item: Wide) -> None:".to_owned(),
        "    item.a0.get(\"https://example.com\")".to_owned(),
    ]);
    lines.join("\n") + "\n"
}

/// A deletion under a computed name deletes each name a class-level binding of the receiver's
/// classes may give, one step per name and class asked, within the budget of the function: past
/// it the deletion may delete any attribute, so the client the read finds is unknown.
#[test]
fn a_deletion_under_a_computed_name_stays_within_the_budget_of_its_function() {
    let found = check_past_budgets(64, &["store targets"], |attrs| {
        let p = Project::new(&format!("bounds_computed_deletions_{attrs}"));
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF101\"]\n",
        )
        .write("m.py", &deletions_through_a_wide_family(attrs));
        p
    });
    assert!(
        found.iter().all(|d| d["rule_code"] != "EFF101"),
        "{found:?}"
    );
}

/// A `__getstate__` that returns one of `copies` names of one dict from each of
/// [`STATE_RETURNS`] branches, and a `__setstate__` that restores it. The keys of each return's
/// state walk the dict's copies again, within one budget for the method.
fn state_returned_through_copies(copies: usize) -> String {
    let mut lines = vec![
        "import httpx".to_owned(),
        String::new(),
        String::new(),
        "class Restoring:".to_owned(),
        "    def __init__(self) -> None:".to_owned(),
        "        self.client = httpx.Client()".to_owned(),
        String::new(),
        "    def __getstate__(self):".to_owned(),
        "        s0 = {\"client\": self.client}".to_owned(),
    ];
    lines.extend((1..copies).map(|k| format!("        s{k} = s{}", k - 1)));
    for r in 0..STATE_RETURNS {
        lines.push(format!("        if self.flag{r}:"));
        lines.push(format!(
            "            return s{}",
            r * copies / STATE_RETURNS
        ));
    }
    lines.extend([
        format!("        return s{}", copies - 1),
        String::new(),
        "    def __setstate__(self, state) -> None:".to_owned(),
        "        self.__dict__.update(state)".to_owned(),
        String::new(),
        "    async def handle(self) -> None:".to_owned(),
        "        self.client.get(\"https://example.com\")".to_owned(),
    ]);
    lines.join("\n") + "\n"
}

const STATE_RETURNS: usize = 200;

/// The keys of the states a `__getstate__` returns share one budget: past it a state's keys are
/// open, so the restore may give `client` any value and EFF101 claims nothing.
#[test]
fn the_keys_of_returned_states_stay_within_the_budget_of_the_method() {
    let found = check_past_budgets(2_400, &["store targets"], |copies| {
        let p = Project::new(&format!("bounds_state_copies_{copies}"));
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF101\"]\n",
        )
        .write("m.py", &state_returned_through_copies(copies));
        p
    });
    assert!(
        found.iter().all(|d| d["rule_code"] != "EFF101"),
        "{found:?}"
    );
}

/// A `__getstate__` whose loop over the instance's namespace stores each entry under
/// `filters` branches on its key (`if k != "f1": state[k] = v`), and a `__setstate__` that
/// restores the state. Each store reads every filter of the method.
fn state_stored_under_filters(filters: usize) -> String {
    let mut lines = vec![
        "import httpx".to_owned(),
        String::new(),
        String::new(),
        "class Restoring:".to_owned(),
        "    def __init__(self) -> None:".to_owned(),
        "        self.client = httpx.Client()".to_owned(),
        String::new(),
        "    def __getstate__(self):".to_owned(),
        "        state = {}".to_owned(),
        "        for k, v in self.__dict__.items():".to_owned(),
    ];
    for f in 0..filters {
        lines.push(format!("            if k != \"f{f}\":"));
        lines.push("                state[k] = v".to_owned());
    }
    lines.extend([
        "        return state".to_owned(),
        String::new(),
        "    def __setstate__(self, state) -> None:".to_owned(),
        "        self.__dict__.update(state)".to_owned(),
        String::new(),
        "    async def handle(self) -> None:".to_owned(),
        "        self.client.get(\"https://example.com\")".to_owned(),
    ]);
    lines.join("\n") + "\n"
}

/// The filters each store of a namespace entry reads are taken from the method's budget: past
/// it the state's keys are open, so the restore may give `client` any value and EFF101 claims
/// nothing.
#[test]
fn the_filters_of_stored_entries_stay_within_the_budget_of_the_method() {
    let found = check_past_budgets(2_400, &["store targets"], |filters| {
        let p = Project::new(&format!("bounds_state_filters_{filters}"));
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF101\"]\n",
        )
        .write("m.py", &state_stored_under_filters(filters));
        p
    });
    assert!(
        found.iter().all(|d| d["rule_code"] != "EFF101"),
        "{found:?}"
    );
}

/// A list comprehension that stores `names` variables with assignment expressions in its
/// element, and the function reads each one: a single block in the comprehension's scope, so the
/// walks over its cells grow with the number of cells alone.
fn walrus_stores_in_one_element(names: usize) -> String {
    let stores: Vec<String> = (0..names).map(|k| format!("(v{k} := make())")).collect();
    let reads: Vec<String> = (0..names).map(|k| format!("v{k}._given")).collect();
    let lines = [
        "class Model:".to_owned(),
        "    def __init__(self):".to_owned(),
        "        self._given = 1".to_owned(),
        String::new(),
        String::new(),
        "def make() -> Model:".to_owned(),
        "    return Model()".to_owned(),
        String::new(),
        String::new(),
        "def shape(xs):".to_owned(),
        format!("    out = [({},) for _ in xs]", stores.join(", ")),
        format!("    return out, {}", reads.join(", ")),
    ];
    lines.join("\n") + "\n"
}

/// The facts a comprehension stores in the cells of its function are collected in one pass over
/// its instructions, charged to the budget of the cell stores: the steps grow with the
/// comprehension, not with its instructions times its variables.
#[test]
fn the_cells_a_comprehension_stores_are_collected_in_one_pass() {
    let config = "[project]\nname = \"t\"\nrequires-python = \">=3.11\"\n\n\
                  [tool.heki.lint]\nselect = [\"MUT203\"]\n\n[[tool.heki.read-owners]]\n\
                  name = \"given\"\ntargets = [\"m.Model._given\"]\nforbidden-readers = [\"m\"]\n";
    let names = 400;
    let found = check_linear(names, |names| {
        let p = Project::new(&format!("bounds_walrus_one_pass_{names}"));
        p.write("pyproject.toml", config)
            .write("m.py", &walrus_stores_in_one_element(names));
        p
    });
    assert_eq!(
        found.iter().filter(|d| d["rule_code"] == "MUT203").count(),
        names
    );
}

/// A list comprehension with `filters` conditions `gate() or (m := make())`, each storing the same
/// variable, and `reads` reads of it in its element: different stores reach the element, so every
/// read sees what the cell may hold.
fn walrus_stores_of_one_cell_read_many_times(filters: usize, reads: usize) -> String {
    let stores = vec!["if gate() or (m := make())"; filters];
    let reads = vec!["m._given"; reads];
    let lines = [
        "class Model:".to_owned(),
        "    def __init__(self):".to_owned(),
        "        self._given = 1".to_owned(),
        String::new(),
        String::new(),
        "def make() -> Model:".to_owned(),
        "    return Model()".to_owned(),
        String::new(),
        String::new(),
        "def gate() -> bool:".to_owned(),
        "    return False".to_owned(),
        String::new(),
        String::new(),
        "def shape(xs):".to_owned(),
        format!(
            "    out = [({},) for _ in xs {}]",
            reads.join(", "),
            stores.join(" ")
        ),
        "    return out, m".to_owned(),
    ];
    lines.join("\n") + "\n"
}

/// Reads of a cell no single store of the comprehension reaches take its joined fact, kept once
/// for the cell from the facts of its stores: the work grows with the stores and the reads
/// added, not with their product.
#[test]
fn many_reads_of_a_cell_many_stores_reach_take_one_joined_fact() {
    let config = "[project]\nname = \"t\"\nrequires-python = \">=3.11\"\n\n\
                  [tool.heki.lint]\nselect = [\"MUT203\"]\n\n[[tool.heki.read-owners]]\n\
                  name = \"given\"\ntargets = [\"m.Model._given\"]\nforbidden-readers = [\"m\"]\n";
    let n = 400;
    let found = check_linear(n, |n| {
        let p = Project::new(&format!("bounds_walrus_one_join_{n}"));
        p.write("pyproject.toml", config)
            .write("m.py", &walrus_stores_of_one_cell_read_many_times(n, n));
        p
    });
    assert_eq!(
        found.iter().filter(|d| d["rule_code"] == "MUT203").count(),
        1
    );
}

/// A nested function an initializer calls writes a name chosen at run time on the last of a long
/// chain of copies (`s1 = s0`, `s2 = s1`, ...) of each of two closure cells: the initializer's
/// `self`, and another of its parameters. The parameter each chain holds is read from the copy
/// roots of the function at any length, so the write on the initializer's own object is part of
/// its initialization, and only the other one is reported (`MUT205`).
#[test]
fn a_long_copy_chain_of_a_closure_cell_holds_the_enclosing_parameter() {
    let config = "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT205\"]\n\n\
                  [[tool.heki.write-owners]]\nname = \"imports\"\ntargets = [\"m.Model.imports\"]\n\
                  unresolved = \"report\"\n";
    let copies = 2_000;
    let found = check_linear(copies, |copies| {
        let mut lines = vec![
            "class Model:".to_owned(),
            "    def __init__(self, names, peer):".to_owned(),
            "        self.imports = []".to_owned(),
            String::new(),
            "        def add(name):".to_owned(),
            "            s0 = self".to_owned(),
            "            p0 = peer".to_owned(),
        ];
        for i in 1..=copies {
            lines.push(format!("            s{i} = s{}", i - 1));
            lines.push(format!("            p{i} = p{}", i - 1));
        }
        lines.push(format!("            setattr(s{copies}, name, None)"));
        lines.push(format!("            setattr(p{copies}, name, None)"));
        lines.push(String::new());
        lines.push("        for name in names:".to_owned());
        lines.push("            add(name)".to_owned());
        let p = Project::new(&format!("bounds_captured_copy_chain_{copies}"));
        p.write("pyproject.toml", config)
            .write("m.py", &(lines.join("\n") + "\n"));
        p
    });
    let reported: Vec<u64> = found
        .iter()
        .filter(|d| d["rule_code"] == "MUT205")
        .map(|d| d["line"].as_u64().unwrap())
        .collect();
    // The write on the other parameter's copy, after both chains.
    assert_eq!(reported, vec![2 * copies as u64 + 9], "{found:#?}");
}

/// A display changed in place by a long chain of augmented assignments (`items += []`,
/// `items *= 1`, ...) before an item is appended and the items are written: each result is the
/// display, decided once from the result before it at any length, so the appended item keeps its
/// class (`MUT201`).
#[test]
fn a_long_chain_of_in_place_operators_gives_the_display_back() {
    let config = "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT201\"]\n\n\
                  [[tool.heki.write-owners]]\nname = \"fields\"\ntargets = [\"Model.fields\"]\n\
                  allowed-writers = [\"m.Model.*\"]\n";
    let found = check_linear(4_000, |operators| {
        let mut lines = vec![
            "class Model:".to_owned(),
            "    def __init__(self) -> None:".to_owned(),
            "        self.fields: list[str] = []".to_owned(),
            String::new(),
            String::new(),
            "def extend(model: Model) -> None:".to_owned(),
            "    items = []".to_owned(),
        ];
        for i in 0..operators {
            let op = if i % 2 == 0 { "+= []" } else { "*= 1" };
            lines.push(format!("    items {op}"));
        }
        lines.push("    items.append(model)".to_owned());
        lines.push("    for each in items:".to_owned());
        lines.push("        each.fields = []".to_owned());
        let p = Project::new(&format!("bounds_in_place_chain_{operators}"));
        p.write("pyproject.toml", config)
            .write("m.py", &(lines.join("\n") + "\n"));
        p
    });
    let reported: Vec<&str> = found
        .iter()
        .filter(|d| d["rule_code"] == "MUT201")
        .map(|d| d["qualname"].as_str().unwrap())
        .collect();
    assert_eq!(reported, vec!["extend"], "{found:#?}");
}

/// A helper handed a `write-owners` target's container of entries of unknown class, with a long
/// chain of values each an attribute or an item of the one before (`e{i + 1} = e{i}.child if
/// flags[i] else e{i}[0]`), each with an attribute written (`MUT201` at the call): every
/// value's entries are one closure over the chain, each value expanded once, not one walk per
/// path or per write.
#[test]
fn entries_down_a_long_chain_of_items_and_attributes_are_one_closure() {
    let config = "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT201\"]\n\n\
                  [[tool.heki.write-owners]]\nname = \"box\"\ntargets = [\"m.Holder.box\"]\n\
                  allowed-writers = [\"m.Holder.*\"]\n";
    let links = 800;
    let found = check_linear(links, |links| {
        let mut lines = vec![
            "class Holder:".to_owned(),
            "    def __init__(self) -> None:".to_owned(),
            "        self.box: list = []".to_owned(),
            String::new(),
            String::new(),
            "def fill(rows: list, flags: list[bool]) -> None:".to_owned(),
            "    e0 = rows[0]".to_owned(),
        ];
        for i in 0..links {
            lines.push(format!(
                "    e{} = e{i}.child if flags[{i}] else e{i}[0]",
                i + 1
            ));
            lines.push(format!("    e{}.mark = {i}", i + 1));
        }
        lines.extend([
            String::new(),
            String::new(),
            "def use(holder: Holder) -> None:".to_owned(),
            "    fill(holder.box, [])".to_owned(),
        ]);
        let p = Project::new(&format!("bounds_entry_attr_chain_{links}"));
        p.write("pyproject.toml", config)
            .write("m.py", &(lines.join("\n") + "\n"));
        p
    });
    let reported: Vec<(&str, u64)> = found
        .iter()
        .filter(|d| d["rule_code"] == "MUT201")
        .map(|d| (d["qualname"].as_str().unwrap(), d["line"].as_u64().unwrap()))
        .collect();
    assert_eq!(reported, vec![("use", 2 * links as u64 + 11)], "{found:#?}");
}

/// `n` subclasses of a class whose `__init__` stores an attribute, each with a method that
/// constructs the base by its name under a `write-owners` contract: whether the stores of the
/// constructor keep their values is judged on the base's MRO, not on every subclass once per
/// method constructing it.
#[test]
fn constructions_of_a_class_with_many_subclasses_read_them_once() {
    let config = "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT201\"]\n\n\
                  [[tool.heki.write-owners]]\nname = \"rack\"\ntargets = [\"m.Rack.items\"]\n\
                  allowed-writers = [\"m.Rack.*\"]\n";
    let classes = 800;
    let found = check_linear(classes, |classes| {
        let mut lines = vec![
            "class Rack:".to_owned(),
            "    def __init__(self) -> None:".to_owned(),
            "        self.items: list[int] = []".to_owned(),
            String::new(),
            String::new(),
            "OUTBOX: list[Rack] = []".to_owned(),
        ];
        for i in 0..classes {
            lines.extend([
                String::new(),
                String::new(),
                format!("class Device{i}(Rack):"),
                "    def enqueue(self) -> None:".to_owned(),
                "        OUTBOX.append(Rack())".to_owned(),
            ]);
        }
        lines.extend([
            String::new(),
            String::new(),
            "def use(rack: Rack) -> None:".to_owned(),
            "    rack.items.append(1)".to_owned(),
        ]);
        let p = Project::new(&format!("bounds_constructions_of_a_wide_base_{classes}"));
        p.write("pyproject.toml", config)
            .write("m.py", &(lines.join("\n") + "\n"));
        p
    });
    let reported: Vec<(&str, u64)> = found
        .iter()
        .filter(|d| d["rule_code"] == "MUT201")
        .map(|d| (d["qualname"].as_str().unwrap(), d["line"].as_u64().unwrap()))
        .collect();
    assert_eq!(
        reported,
        vec![("use", 5 * classes as u64 + 10)],
        "{found:#?}"
    );
}

/// `n` modules each deriving a class from one base whose `__init__` stores an attribute, and
/// constructing the base by its name, also through its module (`node.Node()`), under a
/// `write-owners` contract: the call makes an instance of exactly the base, so the stores of its
/// constructor are judged on the classes along the base's MRO, not on the subclasses the other
/// modules define.
#[test]
fn constructions_of_a_base_subclassed_in_many_modules_read_its_own_line() {
    let config = "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT201\"]\n\n\
                  [[tool.heki.write-owners]]\nname = \"node\"\ntargets = [\"node.Node.items\"]\n\
                  allowed-writers = [\"node.Node.*\"]\n";
    let base = "class Node:\n    def __init__(self) -> None:\n        self.items: list[int] = []\n\n\n\
                def use(node: Node) -> None:\n    node.items.append(1)\n";
    let found = check_linear(400, |modules| {
        let p = Project::new(&format!("bounds_constructions_across_modules_{modules}"));
        p.write("pyproject.toml", config).write("node.py", base);
        for i in 0..modules {
            p.write(
                &format!("child{i}.py"),
                &format!(
                    "import node\nfrom node import Node\n\nNODES: list[Node] = []\n\n\nclass \
                     Child{i}(Node):\n    pass\n\n\ndef make() -> None:\n    NODES.append(Node())\n\n\n\
                     def make_qualified() -> None:\n    NODES.append(node.Node())\n"
                ),
            );
        }
        p
    });
    let reported: Vec<(&str, &str, u64)> = found
        .iter()
        .filter(|d| d["rule_code"] == "MUT201")
        .map(|d| {
            let path = d["path"].as_str().unwrap();
            (
                path,
                d["qualname"].as_str().unwrap(),
                d["line"].as_u64().unwrap(),
            )
        })
        .collect();
    assert_eq!(reported, vec![("node.py", "use", 7)], "{found:#?}");
}

/// The chain of [`entries_down_a_long_chain_of_items_and_attributes_are_one_closure`] with the
/// attribute of its last value written in many blocks one `isinstance` check guards (`if
/// flags[i]: e{n}.mark = i`): the checks give every value the same types in those blocks, so
/// they share one narrowing scope, and the walks of the entries go down the chain once in it,
/// not once per block.
#[test]
fn writes_in_the_blocks_one_check_guards_walk_the_entries_once() {
    let config = "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT201\"]\n\n\
                  [[tool.heki.write-owners]]\nname = \"box\"\ntargets = [\"m.Holder.box\"]\n\
                  allowed-writers = [\"m.Holder.*\"]\n";
    let links = 800;
    let found = check_linear(links, |links| {
        let mut lines = vec![
            "class Holder:".to_owned(),
            "    def __init__(self) -> None:".to_owned(),
            "        self.box: list = []".to_owned(),
            String::new(),
            String::new(),
            "def fill(rows: list, flags: list[bool], other: object) -> None:".to_owned(),
            "    e0 = rows[0]".to_owned(),
        ];
        for i in 0..links {
            lines.push(format!(
                "    e{} = e{i}.child if flags[{i}] else e{i}[0]",
                i + 1
            ));
        }
        lines.push("    if isinstance(other, Holder):".to_owned());
        for i in 0..links {
            lines.push(format!("        if flags[{i}]:"));
            lines.push(format!("            e{links}.mark = {i}"));
        }
        lines.extend([
            String::new(),
            String::new(),
            "def use(holder: Holder) -> None:".to_owned(),
            "    fill(holder.box, [], None)".to_owned(),
        ]);
        let p = Project::new(&format!("bounds_entry_scope_writes_{links}"));
        p.write("pyproject.toml", config)
            .write("m.py", &(lines.join("\n") + "\n"));
        p
    });
    let reported: Vec<(&str, u64)> = found
        .iter()
        .filter(|d| d["rule_code"] == "MUT201")
        .map(|d| (d["qualname"].as_str().unwrap(), d["line"].as_u64().unwrap()))
        .collect();
    assert_eq!(reported, vec![("use", 3 * links as u64 + 12)], "{found:#?}");
}

/// A function with a long chain of entries of a `write-owners` target's container that a loop
/// over `values()` carries in reverse (`e{i} = e{i + 1}`, the last one the loop's entry), then
/// many aliases of the container, each with a loop over its `values()` or `items()` that may
/// rebind the first entry, and a change of the first entry (`MUT201`): the entries are decided
/// by one fixpoint that visits a value again only when a fact it reads grows, not by a pass over
/// the function per link.
#[test]
fn entries_down_a_long_chain_of_views_and_aliases_are_found_in_one_fixpoint() {
    let config = "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT201\"]\n\n\
                  [[tool.heki.write-owners]]\nname = \"box\"\ntargets = [\"m.Holder.box\"]\n\
                  allowed-writers = [\"m.Holder.*\"]\n";
    // The largest chain whose function the IR budget still models.
    let links = 800;
    let found = check_linear(links, |links| {
        let mut lines = vec![
            "class Holder:".to_owned(),
            "    def __init__(self) -> None:".to_owned(),
            "        self.box: dict[str, set[str]] = {}".to_owned(),
            String::new(),
            String::new(),
            "def scan(holder: Holder) -> None:".to_owned(),
        ];
        for i in 0..=links {
            lines.push(format!("    e{i} = holder.box[\"k\"]"));
        }
        lines.push("    for v in holder.box.values():".to_owned());
        for i in 0..links {
            lines.push(format!("        e{i} = e{}", i + 1));
        }
        lines.push(format!("        e{links} = v"));
        for i in 0..links {
            lines.push(format!("    c{i} = holder.box"));
            if i % 2 == 0 {
                lines.push(format!("    for v{i} in c{i}.values():"));
            } else {
                lines.push(format!("    for _k{i}, v{i} in c{i}.items():"));
            }
            lines.push(format!("        e0 = v{i} if v{i} else e0"));
        }
        lines.push("    e0.discard(\"v\")".to_owned());
        let p = Project::new(&format!("bounds_entry_view_chain_{links}"));
        p.write("pyproject.toml", config)
            .write("m.py", &(lines.join("\n") + "\n"));
        p
    });
    let reported: Vec<(&str, u64)> = found
        .iter()
        .filter(|d| d["rule_code"] == "MUT201")
        .map(|d| (d["qualname"].as_str().unwrap(), d["line"].as_u64().unwrap()))
        .collect();
    assert_eq!(
        reported,
        vec![("scan", 5 * links as u64 + 10)],
        "{found:#?}"
    );
}

/// A function with a long chain of values sharing the entries of a `write-owners` target's list
/// (`s{i + 1}` a slice, `list(...)`, `sorted(...)`, or `reversed(...)` of `s{i}`), a loop over
/// the last one, and a change of its step (`MUT201`): the entries go down the chain in the same
/// fixpoint, each value visited again only when a fact it reads grows.
#[test]
fn entries_down_a_long_chain_of_slices_and_copies_are_found_in_one_fixpoint() {
    let config = "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT201\"]\n\n\
                  [[tool.heki.write-owners]]\nname = \"rows\"\ntargets = [\"m.Holder.rows\"]\n\
                  allowed-writers = [\"m.Holder.*\"]\n";
    let links = 800;
    let found = check_linear(links, |links| {
        let mut lines = vec![
            "class Holder:".to_owned(),
            "    def __init__(self) -> None:".to_owned(),
            "        self.rows: list[set[str]] = []".to_owned(),
            String::new(),
            String::new(),
            "def scan(holder: Holder) -> None:".to_owned(),
            "    s0 = holder.rows".to_owned(),
        ];
        for i in 0..links {
            let shared = match i % 4 {
                0 => format!("s{i}[1:]"),
                1 => format!("list(s{i})"),
                2 => format!("sorted(s{i}, key=len)"),
                _ => format!("reversed(s{i})"),
            };
            lines.push(format!("    s{} = {shared}", i + 1));
        }
        lines.push(format!("    for row in s{links}:"));
        lines.push("        row.discard(\"v\")".to_owned());
        let p = Project::new(&format!("bounds_entry_shared_chain_{links}"));
        p.write("pyproject.toml", config)
            .write("m.py", &(lines.join("\n") + "\n"));
        p
    });
    let reported: Vec<(&str, u64)> = found
        .iter()
        .filter(|d| d["rule_code"] == "MUT201")
        .map(|d| (d["qualname"].as_str().unwrap(), d["line"].as_u64().unwrap()))
        .collect();
    assert_eq!(reported, vec![("scan", links as u64 + 9)], "{found:#?}");
}

/// A function creating `children` child scopes, each over a value it binds just before and
/// opening a session per item, then one over a display of two items: comprehensions, which are
/// functions of their own before 3.12, or generator expressions.
fn child_scopes_over_bound_values(children: usize, comprehension: bool) -> String {
    let child = |iterable: &str| {
        if comprehension {
            format!("[requests.Session() for _ in {iterable}]")
        } else {
            format!("list(requests.Session() for _ in {iterable})")
        }
    };
    let mut lines = vec![
        "import requests".to_owned(),
        String::new(),
        String::new(),
        "def load(i):".to_owned(),
        "    return [i]".to_owned(),
        String::new(),
        String::new(),
        "def shape(out):".to_owned(),
    ];
    for i in 0..children {
        lines.push(format!("    rows = load({i})"));
        lines.push(format!("    out.append({})", child("rows")));
    }
    lines.push(format!("    out.append({})", child("[1, 2]")));
    lines.join("\n") + "\n"
}

/// The iterable a child scope receives is sized where the function creating it evaluates it, on
/// one index of that function for all its child scopes, both when the IR's loop bounds are
/// refined and when a rule asks whether a loop is data-sized: a session per item of every child
/// scope but the one over the display.
fn assert_child_scopes_sized_on_one_index(comprehension: bool, children: usize) {
    let config = "[project]\nname = \"t\"\n\n[tool.heki]\ntarget-version = \"py311\"\n\n\
                  [tool.heki.lint]\nselect = [\"EFF102\"]\n";
    let found = check_linear(children, |children| {
        let p = Project::new(&format!("bounds_child_scopes_{comprehension}_{children}"));
        p.write("pyproject.toml", config).write(
            "m.py",
            &child_scopes_over_bound_values(children, comprehension),
        );
        p
    });
    assert_eq!(
        found.iter().filter(|d| d["rule_code"] == "EFF102").count(),
        children
    );
}

#[test]
fn comprehension_scopes_size_their_iterables_on_one_index_of_their_creator() {
    assert_child_scopes_sized_on_one_index(true, 8_000);
}

#[test]
fn generator_scopes_size_their_iterables_on_one_index_of_their_creator() {
    assert_child_scopes_sized_on_one_index(false, 5_000);
}

/// An `async def` handing a buffer it keeps in a loop to a reader that downloads only what has
/// no `read` method, after the loop passes a value back through `links` assignments, one link
/// per pass of the fixpoint of the values' classes.
fn chain_before_buffer_read(links: usize) -> String {
    let mut out = vec![
        "from io import BytesIO".to_owned(),
        "from urllib.request import urlopen".to_owned(),
        String::new(),
        String::new(),
        "def fetch(src):".to_owned(),
        "    if hasattr(src, \"read\"):".to_owned(),
        "        return src.read()".to_owned(),
        "    return urlopen(src).read()".to_owned(),
        String::new(),
        String::new(),
        "async def chain(items):".to_owned(),
        "    buf = BytesIO()".to_owned(),
    ];
    for k in 0..=links {
        out.push(format!("    v{k} = None"));
    }
    out.push("    for i in items:".to_owned());
    out.push("        if i:".to_owned());
    out.push("            buf = BytesIO()".to_owned());
    for k in 0..links {
        out.push(format!("        v{k} = v{}", k + 1));
    }
    out.push(format!("        v{links} = 1"));
    out.push("    fetch(buf)".to_owned());
    out.push("    return v0".to_owned());
    out.join("\n") + "\n"
}

/// The classes of the values a function merges take a bounded number of passes: past them no
/// merged value has a class, so the buffer the loop keeps no longer decides the reader's test.
#[test]
fn classes_past_the_pass_bound_are_unknown() {
    let shape = |links: usize| {
        let p = Project::new(&format!("bounds_classes_{links}"));
        p.write("m.py", &chain_before_buffer_read(links));
        p
    };
    let blocking = |found: Vec<Value>| {
        (found.iter())
            .filter(|d| common::tiered_code(d) == "EFF101 [heuristic]")
            .count()
    };
    assert_eq!(blocking(check(&shape(4))), 0);
    assert_eq!(blocking(check_linear(12, shape)), 1);
}

/// A loop after a `return` has only its back edge: the names it passes around through copies
/// keep their header phi, so no walk along copies runs in a cycle.
#[test]
fn copies_around_a_loop_no_path_enters_form_no_cycle() {
    let src = "def f(x):\n    return\n    while True:\n        y = x\n        x = y\n        if y:\n            y()\n";
    let p = Project::new("bounds_dead_copies");
    p.write("m.py", src);
    let (code, stdout, stderr) = p.heki(&["dump-ir", "m.py"]);
    assert_eq!(code, 0, "{stderr}");
    let ir: Value = serde_json::from_str(&stdout).unwrap();
    let f = ir["functions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["qualname"] == "f")
        .unwrap();
    let copies: std::collections::HashMap<u64, u64> = f["blocks"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|b| b["insts"].as_array().unwrap())
        .filter_map(|i| {
            let c = i["kind"].get("Copy")?;
            Some((c["dst"].as_u64()?, c["src"].as_u64()?))
        })
        .collect();
    assert!(!copies.is_empty());
    for &start in copies.keys() {
        let mut cur = start;
        for _ in 0..=copies.len() {
            match copies.get(&cur) {
                Some(&src) => cur = src,
                None => break,
            }
        }
        assert!(
            !copies.contains_key(&cur),
            "a cycle of copies through {start}: {copies:?}"
        );
    }
    check(&p);
}

/// `MUT112` selected (it reads the `is` tests of a function's branches).
const MUT112_CONFIG: &str =
    "[project]\nname = \"t\"\n\n[tool.heki.lint]\nextend-select = [\"MUT112\"]\n";

/// A handler raising a value that is the caught exception on one path (`wrap` returns its
/// argument for a `Wrapped`) from behind a thousand `is` tests of it, each test followed by a
/// raise: each raise reads the tests of its value from one index and asks the dominator tree once
/// for each, and the tests the raises read spend the function's budget, past which a raise is not
/// reported. (A thousand: at three thousand the handler passes the lowering's unit budget and is
/// left unmodeled, so no raise of it would be read.)
#[test]
fn raises_behind_many_identity_tests_of_the_raised_value_read_an_index() {
    let found = check_past_budgets(1_000, &["MUT112 erased causes"], |n| {
        let mut lines = vec![
            "class Wrapped(Exception):".to_owned(),
            "    pass".to_owned(),
            String::new(),
            String::new(),
            "def wrap(e: Exception) -> Exception:".to_owned(),
            "    if isinstance(e, Wrapped):".to_owned(),
            "        return e".to_owned(),
            "    return Wrapped(\"wrapped\")".to_owned(),
            String::new(),
            String::new(),
            "def shape(cb, c):".to_owned(),
            "    try:".to_owned(),
            "        return cb()".to_owned(),
            "    except Exception as error:".to_owned(),
            "        failure = wrap(error)".to_owned(),
            "        if c == -1:".to_owned(),
            "            raise failure from None".to_owned(),
        ];
        for i in 0..n {
            lines.push("        if failure is error:".to_owned());
            lines.push("            raise".to_owned());
            lines.push(format!("        if c == {i}:"));
            lines.push("            raise failure from None".to_owned());
        }
        let p = Project::new(&format!("bounds_raise_identity_tests_{n}"));
        p.write("pyproject.toml", MUT112_CONFIG)
            .write("m.py", &(lines.join("\n") + "\n"));
        p
    });
    let lines: Vec<u64> = (found.iter())
        .filter(|d| d["rule_code"] == "MUT112")
        .map(|d| d["line"].as_u64().unwrap())
        .collect();
    // The first raise reads its tests within the budget (the budget is past one read of every
    // test) and is reported. Every later raise is behind an `is` test that found the value is not
    // the caught exception, so it is not reported, whether its tests were read or the budget was
    // spent before it.
    assert_eq!(lines, vec![17]);
}

/// A `try` with three thousand `except` clauses binding the exception, each naming a class of
/// its own: the classes of the earlier clauses are kept once for the `try`, so they take room
/// in proportion to the clauses.
#[test]
fn many_named_clauses_of_one_try_keep_their_classes_once() {
    check_linear(3_000, |n| {
        let mut lines = Vec::new();
        for i in 0..n {
            lines.push(format!("class E{i}(Exception):"));
            lines.push("    pass".to_owned());
        }
        lines.extend(
            [
                "def wrap(e):",
                "    if isinstance(e, E0):",
                "        return e",
                "    return RuntimeError()",
                "def shape(cb):",
                "    try:",
                "        return cb()",
            ]
            .map(str::to_owned),
        );
        for i in 0..n {
            lines.push(format!("    except E{i} as e{i}:"));
            lines.push(format!("        raise wrap(e{i}) from None"));
        }
        let p = Project::new(&format!("bounds_many_named_clauses_{n}"));
        p.write("pyproject.toml", MUT112_CONFIG)
            .write("m.py", &(lines.join("\n") + "\n"));
        p
    });
}

/// Functions whose branches all test the last of a long chain of copies of one `is` test
/// (`c3000 = c2999`, `if c3000:`): the test each copy is, through the chain, is found once per
/// value for all the branches.
#[test]
fn branches_on_a_long_copy_chain_of_an_is_test_read_it_once() {
    check_linear(3_000, |links| {
        let mut lines = Vec::new();
        for k in 0..4 {
            lines.push(format!("def chain{k}(x):"));
            lines.push("    c0 = x is None".to_owned());
            for i in 1..=links {
                lines.push(format!("    c{i} = c{}", i - 1));
            }
            for _ in 0..links {
                lines.push(format!("    if c{links}:"));
                lines.push("        x = []".to_owned());
            }
            lines.push(String::new());
            lines.push(String::new());
        }
        let p = Project::new(&format!("bounds_is_test_copy_chain_{links}"));
        p.write("pyproject.toml", MUT112_CONFIG)
            .write("m.py", &(lines.join("\n") + "\n"));
        p
    });
}

/// A helper changing its read-only parameter through each copy of a long chain bound under an
/// `isinstance` test of it (`a1 = a0`, then `a1.append(0)`): whether a type checker narrows the
/// name a change goes through is walked once per copy, not down the chain at every change.
#[test]
fn changes_through_a_long_chain_of_narrowed_copies_walk_each_copy_once() {
    let found = check_linear(5_000, |copies| {
        let mut lines = vec![
            "from collections.abc import Sequence".to_owned(),
            String::new(),
            String::new(),
            "def tidy(items: Sequence[int]) -> None:".to_owned(),
            "    if isinstance(items, list):".to_owned(),
            "        a0 = items".to_owned(),
        ];
        for i in 0..copies {
            lines.push(format!("        a{} = a{i}", i + 1));
            lines.push(format!("        a{}.append({i})", i + 1));
        }
        lines.extend([
            String::new(),
            String::new(),
            "def caller(values: Sequence[int]) -> None:".to_owned(),
            "    tidy(values)".to_owned(),
        ]);
        let p = Project::new(&format!("bounds_narrowed_copy_chain_{copies}"));
        p.write("m.py", &(lines.join("\n") + "\n"));
        p
    });
    let codes: Vec<&str> = (found.iter())
        .map(|d| d["rule_code"].as_str().unwrap())
        .collect();
    assert_eq!(codes, ["MUT110"], "{found:#?}");
}

/// A function returning the last of a long chain of conditional expressions, each choosing
/// between a new list and the previous value under a test of a parameter: the returned phis are
/// expanded once each into the values their edges bring, grouped by the tests holding there,
/// and a call passing a constant takes only the new lists.
#[test]
fn returns_grouped_by_parameter_tests_down_a_long_phi_chain_stay_linear() {
    let found = check_linear(2_000, |links| {
        let mut lines = vec![
            "def chain(items, fresh, copy):".to_owned(),
            "    x0 = items".to_owned(),
        ];
        for i in 1..=links {
            let test = if i % 2 == 0 { "fresh" } else { "copy" };
            lines.push(format!("    x{i} = [] if {test} else x{}", i - 1));
        }
        lines.push(format!("    return x{links}"));
        lines.push(String::new());
        lines.push(String::new());
        lines.push("def decided(items):".to_owned());
        lines.push("    out = chain(items, True, True)".to_owned());
        lines.push("    out.append(1)".to_owned());
        lines.push(String::new());
        lines.push(String::new());
        lines.push("def open_flags(items, flag):".to_owned());
        lines.push("    out = chain(items, flag, flag)".to_owned());
        lines.push("    out.append(1)".to_owned());
        let p = Project::new(&format!("bounds_return_ways_{links}"));
        p.write("pyproject.toml", MUT112_CONFIG)
            .write("m.py", &(lines.join("\n") + "\n"));
        p
    });
    let reported: Vec<&str> = found
        .iter()
        .filter(|d| d["rule_code"] == "MUT112")
        .map(|d| d["qualname"].as_str().unwrap())
        .collect();
    assert_eq!(reported, vec!["open_flags"]);
}

/// A function storing in an item of a global the last of `n` copies of a reference to a new list
/// and returning the item, a caller changing the result once it removed the item, and one
/// keeping the item: whether the object the item holds is new is asked once per value of the
/// chain, not once per value it copies. The walk budgets do not count these steps: it is timed.
#[test]
fn a_long_chain_of_copies_into_a_cache_item_is_followed_once() {
    let source = |n: usize| {
        let mut lines = vec![
            "_cache = {}".to_owned(),
            String::new(),
            String::new(),
            "def build(path):".to_owned(),
            "    if not path:".to_owned(),
            "        return []".to_owned(),
            "    a0 = []".to_owned(),
        ];
        lines.extend((1..n).map(|i| format!("    a{i} = a{}", i - 1)));
        lines.extend([
            format!("    _cache[\"k\"] = a{}", n - 1),
            "    return _cache[\"k\"]".to_owned(),
            String::new(),
            String::new(),
            "def use(path):".to_owned(),
            "    rows = build(path)".to_owned(),
            "    _cache.pop(\"k\", None)".to_owned(),
            "    rows.append(1)".to_owned(),
            String::new(),
            String::new(),
            "def keep(path):".to_owned(),
            "    rows = build(path)".to_owned(),
            "    rows.append(1)".to_owned(),
        ]);
        lines.join("\n") + "\n"
    };
    let (small, large) = timed_linear(2_000, 20_000, |n| {
        let name = format!("bounds_cache_item_copies_{n}");
        let p = module_project(&name, MUT112_CONFIG, &source(n));
        let ((_, stdout, _), took) = common::timed(|| p.check(&["--output-format", "json"]));
        let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
        let reported: Vec<String> = (diags.iter())
            .filter(|d| d["rule_code"] == "MUT112")
            .map(|d| d["qualname"].as_str().unwrap().to_owned())
            .collect();
        (reported, took)
    });
    assert_eq!(small, vec!["keep".to_owned()]);
    assert_eq!(large, small);
}

/// A caller removing the cache item a call returns after `n` branches that each bind the result
/// to a new name on both sides, and changing the result then: the values that may hold the result
/// (its copies and phis) and the blocks between the call and the removal are each walked once.
/// A caller changing the result without the removal is reported.
#[test]
fn the_values_and_blocks_between_a_cached_call_and_its_removal_are_walked_once() {
    let found = check_linear(400, |n| {
        let mut lines = vec![
            "_cache = {}".to_owned(),
            String::new(),
            String::new(),
            "def build(path):".to_owned(),
            "    if not path:".to_owned(),
            "        return []".to_owned(),
            "    return _cache.get(\"k\", [])".to_owned(),
            String::new(),
            String::new(),
            "def use(path, flags):".to_owned(),
            "    rows = build(path)".to_owned(),
            "    r0 = rows".to_owned(),
        ];
        for i in 0..n {
            lines.extend([
                format!("    if flags[{i}]:"),
                format!("        r{} = r{i}", i + 1),
                "    else:".to_owned(),
                format!("        r{} = r{i}", i + 1),
            ]);
        }
        lines.extend([
            "    _cache.pop(\"k\", None)".to_owned(),
            "    rows.append(1)".to_owned(),
            String::new(),
            String::new(),
            "def keep(path):".to_owned(),
            "    rows = build(path)".to_owned(),
            "    rows.append(1)".to_owned(),
        ]);
        let name = format!("bounds_cache_removal_{n}");
        module_project(&name, MUT112_CONFIG, &(lines.join("\n") + "\n"))
    });
    let reported: Vec<&str> = (found.iter())
        .filter(|d| d["rule_code"] == "MUT112")
        .map(|d| d["qualname"].as_str().unwrap())
        .collect();
    assert_eq!(reported, vec!["keep"]);
}

/// A module whose cache item a caller removes after the call, beside a function storing a value
/// that `n` branches may replace with a read of the cache under a key of their own, `n`
/// functions each returning a read of the cache under one key, `n` new lists stored under keys
/// of their own, and one list stored under `n` other keys: what each function does with the
/// cache is walked once per function, each stored object once however many stores hold it,
/// and the reads of other keys, stored or returned, the new lists, and the list held under
/// other keys leave the removal freeing the object. A caller changing the result without the
/// removal is reported.
#[test]
fn what_the_functions_of_a_module_do_with_a_cache_is_walked_once() {
    let found = check_linear(200, |n| {
        let mut lines = vec![
            "_cache = {}".to_owned(),
            "_saved = []".to_owned(),
            String::new(),
            String::new(),
            "def build(path):".to_owned(),
            "    if not path:".to_owned(),
            "        return []".to_owned(),
            "    return _cache.get(\"k\", [])".to_owned(),
            String::new(),
            String::new(),
            "def scan(flags):".to_owned(),
            "    v = None".to_owned(),
        ];
        for i in 0..n {
            lines.extend([
                format!("    if flags[{i}]:"),
                format!("        v = _cache.get(\"k{i}\")"),
            ]);
        }
        lines.extend([
            "    _saved.append(v)".to_owned(),
            String::new(),
            String::new(),
            "def fill():".to_owned(),
            "    shared = []".to_owned(),
        ]);
        lines.extend((0..n).map(|i| format!("    _cache[\"a{i}\"] = []")));
        lines.extend((0..n).map(|i| format!("    _cache[\"s{i}\"] = shared")));
        for i in 0..n {
            lines.extend([
                String::new(),
                String::new(),
                format!("def read_{i}():"),
                format!("    return _cache[\"b{i}\"]"),
            ]);
        }
        lines.extend([
            String::new(),
            String::new(),
            "def use(path):".to_owned(),
            "    rows = build(path)".to_owned(),
            "    _cache.pop(\"k\", None)".to_owned(),
            "    rows.append(1)".to_owned(),
            String::new(),
            String::new(),
            "def keep(path):".to_owned(),
            "    rows = build(path)".to_owned(),
            "    rows.append(1)".to_owned(),
        ]);
        let name = format!("bounds_cache_module_{n}");
        module_project(&name, MUT112_CONFIG, &(lines.join("\n") + "\n"))
    });
    let reported: Vec<&str> = (found.iter())
        .filter(|d| d["rule_code"] == "MUT112")
        .map(|d| d["qualname"].as_str().unwrap())
        .collect();
    assert_eq!(reported, vec!["keep"]);
}

/// A function returning a new list under each of many comparisons of a parameter with literals,
/// all inside one test of a flag, and a value it keeps otherwise: a return under more than
/// `heki_effect::MAX_GIVEN_TESTS` tests is grouped by the tests of the outermost branches around
/// it, found once per block. A call leaving the flag false takes only the kept value, and a call
/// passing an open flag takes the new lists too.
#[test]
fn returns_past_the_given_tests_keep_the_outermost_down_a_long_chain() {
    let found = check_linear(1_000, |n| {
        let mut lines = vec![
            "CACHE = {}".to_owned(),
            String::new(),
            String::new(),
            "def pick(kind, fresh=False):".to_owned(),
            "    if fresh:".to_owned(),
        ];
        for i in 0..n {
            lines.push(format!("        if kind == \"k{i}\":"));
            lines.push("            return [kind]".to_owned());
        }
        lines.extend(
            [
                "    return CACHE[kind]",
                "",
                "",
                "def decided():",
                "    out = pick(\"z\")",
                "    out.append(1)",
                "",
                "",
                "def open_flag(flag):",
                "    out = pick(\"z\", flag)",
                "    out.append(1)",
            ]
            .map(str::to_owned),
        );
        let p = Project::new(&format!("bounds_return_ways_past_the_tests_{n}"));
        p.write("pyproject.toml", MUT112_CONFIG)
            .write("m.py", &(lines.join("\n") + "\n"));
        p
    });
    let reported: Vec<&str> = found
        .iter()
        .filter(|d| d["rule_code"] == "MUT112")
        .map(|d| d["qualname"].as_str().unwrap())
        .collect();
    assert_eq!(reported, vec!["open_flag"]);
}

/// A function storing a value new on one path and the caller's on another at each of the 64 keys
/// of one dict it follows, over and over in branches, and changing the key after each store: the
/// keys are a data flow over the blocks whose fact is a word per key. Each key is reported once.
#[test]
fn constant_keys_stored_in_many_branches_are_followed_linearly() {
    let found = check_linear(1_024, |stores| {
        let mut lines = vec![
            "def build(flag, headers):".to_owned(),
            "    kwargs = {}".to_owned(),
        ];
        for i in 0..stores {
            let key = i % 64;
            lines.push("    if flag:".to_owned());
            lines.push(format!("        kwargs[\"k{key}\"] = headers or {{}}"));
            lines.push(format!("    kwargs[\"k{key}\"][\"x\"] = {i}"));
        }
        lines.push("    return kwargs".to_owned());
        let p = Project::new(&format!("bounds_constant_keys_{stores}"));
        p.write("pyproject.toml", MUT112_CONFIG)
            .write("m.py", &(lines.join("\n") + "\n"));
        p
    });
    let reported = found.iter().filter(|d| d["rule_code"] == "MUT112").count();
    assert_eq!(reported, 64);
}

/// A function testing one value against `None` before each of many conditional expressions over
/// the last of a long chain of its copies: each phi input finds the tests it is on a side of by
/// the walk up the dominator tree from its edge, once per edge, and the value a copy copies
/// once per chain.
#[test]
fn phi_inputs_after_many_is_tests_find_their_sides_once_per_edge() {
    let tests = 600;
    let found = check_linear(tests, |tests| {
        let mut lines = vec!["def guards(x, flag):".to_owned(), "    a0 = x".to_owned()];
        for i in 1..=tests {
            lines.push(format!("    a{i} = a{}", i - 1));
        }
        for k in 0..tests {
            lines.push("    if x is None:".to_owned());
            lines.push("        raise ValueError(\"x is required\")".to_owned());
            lines.push(format!("    y{k} = [] if flag else a{tests}"));
        }
        lines.push(format!("    y{}.append(1)", tests - 1));
        let p = Project::new(&format!("bounds_is_test_sides_{tests}"));
        p.write("pyproject.toml", MUT112_CONFIG)
            .write("m.py", &(lines.join("\n") + "\n"));
        p
    });
    let lines: Vec<u64> = found
        .iter()
        .filter(|d| d["rule_code"] == "MUT112")
        .map(|d| d["line"].as_u64().unwrap())
        .collect();
    assert_eq!(lines, vec![2 + tests as u64 + 3 * tests as u64 + 1]);
}

/// A helper comparing its parameter with many literals (`if kind == "k1": n = 1`, then `"k2"`,
/// and on) that waits only under the first comparison (`time.sleep`) and under the last
/// (`urlopen`), called with a literal none of them equals: the comparisons past the atoms the
/// guard facts track (`heki_effect::guards::ATOMS`) are no facts, so the call reaches a wait on a
/// heuristic report. With fewer comparisons both are ruled out.
#[test]
fn comparisons_with_literals_past_the_tracked_atoms_decide_nothing() {
    let source = |n: usize| {
        let mut text =
            "import time\nfrom urllib.request import urlopen\n\n\ndef pick(kind):\n    n = -1\n"
                .to_owned();
        text += "    if kind == \"k0\":\n        time.sleep(1)\n";
        for i in 1..n - 1 {
            text += &format!("    if kind == \"k{i}\":\n        n = {i}\n");
        }
        text += &format!("    if kind == \"k{}\":\n        urlopen(\"u\")\n", n - 1);
        text + "    return n\n\n\nasync def other():\n    pick(\"z\")\n"
    };
    let shape = |n: usize| {
        let p = Project::new(&format!("bounds_literal_comparisons_{n}"));
        p.write("m.py", &source(n));
        p
    };
    let reported = |found: Vec<Value>| -> Vec<(u64, String)> {
        let mut out: Vec<(u64, String)> = (found.iter())
            .filter(|d| d["rule_code"] == "EFF101")
            .map(|d| {
                (
                    d["line"].as_u64().unwrap(),
                    common::tiered_code(d).to_owned(),
                )
            })
            .collect();
        out.dedup();
        out
    };
    assert_eq!(reported(check(&shape(8))), Vec::<(u64, String)>::new());
    let n = 800;
    let call = source(n).lines().count() as u64;
    assert_eq!(
        reported(check_linear(n, shape)),
        [(call, "EFF101 [heuristic]".to_owned())]
    );
}

/// A helper sleeping in many branches, each under a test of one of its parameters (`if p3 is
/// not None: time.sleep(1)`), called with every parameter omitted: the guards keep the tests of
/// each way to the sleep up to the bound of `EffectGuards::paths` (four), so the call rules all
/// of them out and does not wait. Past the bound they fold into the tests every way needs, here
/// none, and the call waits on a heuristic report. Each branch is one more occurrence joined
/// once, so the cost grows with the branches.
#[test]
fn ways_to_one_effect_past_the_paths_bound_fold_into_their_common_tests() {
    let source = |params: usize, branches: usize| {
        let names: Vec<String> = (0..params).map(|i| format!("p{i}=None")).collect();
        let mut text = format!("import time\n\n\ndef pause({}):\n", names.join(", "));
        for i in 0..branches {
            text += &format!(
                "    if p{} is not None:\n        time.sleep(1)\n",
                i % params
            );
        }
        text + "\n\nasync def other():\n    pause()\n"
    };
    let shape = |params: usize, branches: usize| {
        let p = Project::new(&format!("bounds_guarded_ways_{params}_{branches}"));
        p.write("m.py", &source(params, branches));
        p
    };
    let reported = |found: Vec<Value>| -> Vec<String> {
        (found.iter())
            .filter(|d| d["rule_code"] == "EFF101")
            .map(|d| common::tiered_code(d).to_owned())
            .collect()
    };
    assert_eq!(reported(check(&shape(4, 4))), Vec::<String>::new());
    assert_eq!(reported(check(&shape(5, 5))), ["EFF101 [heuristic]"]);
    // A way under more than four tests folds the same way.
    let tests = |n: usize| {
        let p = Project::new(&format!("bounds_guarded_way_tests_{n}"));
        let all: Vec<String> = (0..n).map(|i| format!("p{i} is not None")).collect();
        p.write("m.py", &source(n + 1, 0).replace(
            "\n\n\nasync",
            &format!(
                "\n    if {}:\n        time.sleep(1)\n    if p{n} is not None:\n        time.sleep(2)\n\n\nasync",
                all.join(" and ")
            ),
        ));
        p
    };
    assert_eq!(reported(check(&tests(4))), Vec::<String>::new());
    assert_eq!(reported(check(&tests(5))), ["EFF101 [heuristic]"]);
    let found = check_linear(800, |branches| shape(8, branches));
    assert_eq!(reported(found), ["EFF101 [heuristic]"]);
}

/// A function returning the last of a long chain of conditional expressions, each choosing
/// between a call of the previous value and the previous value itself
/// (`x1000 = identity(x999) if flag else x999`): each phi is walked once and referred to by the
/// walks that meet it, instead of every argument walking all the phis before it. The calls each
/// argument may be the result of are those of every link before it, so the iterations' facts
/// grow with the square of the chain: they pass their budget instead, and so do the origins of
/// the returned value's items that the function's return fact follows (each link adds a call).
#[test]
fn returned_phis_of_calls_on_the_previous_value_are_walked_once() {
    let owners = ["consumption::IterFlow", "heki_effect::resolver::returns"];
    let found = check_past_budgets(1_000, &owners, |links| {
        let mut lines = vec![
            "def identity(x):".to_owned(),
            "    return x".to_owned(),
            String::new(),
            String::new(),
            "def chain(x0, flag, other):".to_owned(),
        ];
        for i in 1..=links {
            let prev = i - 1;
            lines.push(format!("    x{i} = identity(x{prev}) if flag else x{prev}"));
        }
        lines.push(format!("    return x{links} if other else []"));
        lines.extend(
            [
                "",
                "",
                "def use(shared, flag, other):",
                "    x = chain(shared, flag, other)",
                "    x.append(1)",
            ]
            .map(str::to_owned),
        );
        let p = Project::new(&format!("bounds_returned_phi_chain_{links}"));
        p.write("pyproject.toml", MUT112_CONFIG)
            .write("m.py", &(lines.join("\n") + "\n"));
        p
    });
    assert_eq!(
        found
            .iter()
            .filter(|d| d["rule_code"] == "MUT112")
            .map(|d| d["qualname"].as_str().unwrap())
            .collect::<Vec<_>>(),
        vec!["use"]
    );
}

/// A loop over the end of a long chain of values each fed through a project function returning
/// its argument's items (`x1000 = same(x999) if flag else x999`): reading each call's argument
/// charges the loop's budget and goes at most four such calls deep, so the origins of the loop
/// pass the budget instead of reading the arguments of every call before each link again.
#[test]
fn origins_through_calls_returning_their_argument_pass_the_budget() {
    let owners = [
        "consumption::IterFlow",
        "heki_rules::eff_rules::established_loop_calls",
    ];
    let found = check_past_budgets(1_000, &owners, |links| {
        let mut lines = vec![
            "import sqlite3".to_owned(),
            String::new(),
            String::new(),
            "def same(xs):".to_owned(),
            "    return list(xs)".to_owned(),
            String::new(),
            String::new(),
            "def chain(conn: sqlite3.Connection, x0, flag):".to_owned(),
        ];
        for i in 1..=links {
            let prev = i - 1;
            lines.push(format!("    x{i} = same(x{prev}) if flag else x{prev}"));
        }
        lines.push(format!("    for i in x{links}:"));
        lines.push("        conn.execute(\"SELECT ?\", (i,))".to_owned());
        let p = Project::new(&format!("bounds_passed_items_chain_{links}"));
        p.write("m.py", &(lines.join("\n") + "\n"));
        p
    });
    let certainties: Vec<&str> = (found.iter())
        .filter(|d| d["rule_code"] == "EFF103")
        .map(|d| d["certainty"].as_str().unwrap())
        .collect();
    assert_eq!(certainties, vec!["heuristic"]);
}

/// A function binding one of `n` imported project functions in each branch, then a chain of `n`
/// displays, each holding the one before, handed to a call: the walk from each import to the
/// uses taking it follows the whole chain, so past the budget of `summary::reference_sites` the
/// function lists no reference site and its module's references are open. `gen` holds a task
/// scope, and nothing refers to it. `lint` is the project's `[tool.heki.lint]` and what follows.
fn references_past_their_budget(n: usize, name: &str, lint: &str) -> Project {
    let funcs: Vec<String> = (0..n)
        .map(|i| format!("def f{i}():\n    return {i}\n"))
        .collect();
    let mut lines: Vec<String> = [
        "import asyncio",
        "",
        "",
        "async def gen():",
        "    async with asyncio.timeout(1):",
        "        yield 1",
        "",
        "",
        "def register(f):",
        "    return f",
        "",
        "",
        "def build(c):",
    ]
    .map(str::to_owned)
    .into();
    for i in 0..n {
        let keyword = if i == 0 { "if" } else { "elif" };
        lines.push(format!("    {keyword} c == {i}:"));
        lines.push(format!("        from pkg.funcs import f{i} as x"));
    }
    lines.extend(["    else:", "        return None", "    y0 = [x]"].map(str::to_owned));
    lines.extend((1..n).map(|i| format!("    y{i} = [y{}]", i - 1)));
    lines.push(format!("    return register(y{})", n - 1));
    let p = Project::new(&format!("bounds_reference_budget_{name}_{n}"));
    p.write(
        "pyproject.toml",
        &format!("[project]\nname = \"t\"\n\n[tool.heki.lint]\n{lint}"),
    )
    .write("pkg/__init__.py", "")
    .write("pkg/funcs.py", &funcs.join("\n\n"))
    .write("pkg/m.py", &(lines.join("\n") + "\n"));
    p
}

/// Past its budget a function's references hand nothing on: a call-owners contract counting
/// them reports none from it, and does within the budget.
#[test]
fn a_function_past_its_reference_budget_lists_no_reference_site() {
    let lint = "select = [\"MUT204\"]\n\n[[tool.heki.call-owners]]\nname = \"funcs\"\n\
                targets = [\"pkg.funcs.f*\"]\nallowed-callers = [\"pkg.funcs.f0\"]\n\
                references = \"calls\"\n";
    let shape = |n| references_past_their_budget(n, "calls", lint);
    let n = 400;
    let found = check_past_budgets(n, &["summary::reference_sites"], shape);
    assert!(
        found.iter().all(|d| d["rule_code"] != "MUT204"),
        "{found:#?}"
    );
    let small = check(&shape(n / SCALE));
    let handed: Vec<&Value> = small
        .iter()
        .filter(|d| d["rule_code"] == "MUT204")
        .collect();
    assert_eq!(handed.len(), 1, "{small:#?}");
}

/// One returned call handed the last 256 of a long chain of item reads (`z2000 = z1999[0]`) as
/// the arguments of its 256 parameters: each argument walks the chain, so past the budget of
/// walked values proportional to the source what the function returns is unknown, and nothing
/// is reported from it.
#[test]
fn origin_walks_past_their_budget_return_unknown() {
    // 2,000 links and 256 arguments at the full size.
    let found = check_linear(SCALE, |k| {
        let (links, args) = (250 * k, 32 * k);
        let params: Vec<String> = (0..args).map(|i| format!("r{i}")).collect();
        let mut lines = vec![
            format!("def pick({}):", params.join(", ")),
            "    return r0".to_owned(),
            String::new(),
            String::new(),
            "def deep(z0, flag):".to_owned(),
        ];
        for i in 1..=links {
            lines.push(format!("    z{i} = z{}[0]", i - 1));
        }
        let picked: Vec<String> = (links - args + 1..=links)
            .map(|i| format!("z{i}"))
            .collect();
        let picked = picked.join(", ");
        lines.push(format!("    return pick({picked}) if flag else []"));
        lines.extend(
            [
                "",
                "",
                "def use(shared, flag):",
                "    x = deep(shared, flag)",
                "    x.append(1)",
            ]
            .map(str::to_owned),
        );
        let p = Project::new(&format!("bounds_origin_walk_budget_{k}"));
        p.write("pyproject.toml", MUT112_CONFIG)
            .write("m.py", &(lines.join("\n") + "\n"));
        p
    });
    assert!(
        found.iter().all(|d| d["rule_code"] != "MUT112"),
        "{found:#?}"
    );
}

/// A loop carrying a long chain of assignments in reverse (`v0 = v1`, ..., `v1499 = shared or []`,
/// the names bound to `None` before it): the value moves one link per iteration, and the
/// ownership fixpoint follows it in one sweep along the chain, visiting what a value grows
/// into instead of every instruction again for each link.
#[test]
fn ownership_through_a_long_chain_a_loop_carries_in_reverse_is_found_in_one_sweep() {
    let links = 1_500;
    let found = check_linear(links, |links| {
        let mut lines = vec!["def carry(shared, items):".to_owned()];
        for i in 0..=links {
            lines.push(format!("    v{i} = None"));
        }
        lines.push("    for _ in items:".to_owned());
        for i in 0..links {
            lines.push(format!("        v{i} = v{}", i + 1));
        }
        lines.push(format!("        v{links} = shared or []"));
        lines.push("    v0.append(1)".to_owned());
        let p = Project::new(&format!("bounds_reverse_loop_chain_{links}"));
        p.write("pyproject.toml", MUT112_CONFIG)
            .write("m.py", &(lines.join("\n") + "\n"));
        p
    });
    assert_eq!(
        found
            .iter()
            .filter(|d| d["rule_code"] == "MUT112")
            .map(|d| d["line"].as_u64().unwrap())
            .collect::<Vec<_>>(),
        vec![2 * links as u64 + 5]
    );
}

/// A function appending each alias of a long chain to a list (one list for all of them, or a new
/// list per alias) and returning the last alias or its parameter, and a caller changing what it
/// returns.
fn alias_chain_stores(aliases: usize, one_list: bool) -> String {
    let mut lines = vec![
        "def keep(x, shared, flag):".to_owned(),
        "    a0 = x".to_owned(),
    ];
    for i in 1..=aliases {
        lines.push(format!("    a{i} = a{}", i - 1));
        if one_list {
            lines.push(format!("    shared.append(a{i})"));
        } else {
            lines.push(format!("    t{i} = []"));
            lines.push(format!("    t{i}.append(a{i})"));
        }
    }
    // Through the list's stores, or the parameter itself.
    let returned = if one_list {
        format!("a{aliases}")
    } else {
        "x".to_owned()
    };
    lines.push(format!("    return {returned} if flag else []"));
    lines.extend(
        [
            "",
            "",
            "def use(given, shared, flag):",
            "    x = keep(given, shared, flag)",
            "    x.append(1)",
        ]
        .map(str::to_owned),
    );
    lines.join("\n") + "\n"
}

/// Each alias of a long chain appended to one list: what the function returns follows the
/// stores of every alias in one walk, each value and place once, and the caller's change of the
/// result (an element of `shared` on one path, new on the other) is reported.
#[test]
fn stores_of_a_long_alias_chain_into_one_list_keep_each_value_once() {
    let found = check_linear(12_000, |aliases| {
        let p = Project::new(&format!("bounds_alias_chain_one_list_{aliases}"));
        p.write("pyproject.toml", MUT112_CONFIG)
            .write("m.py", &alias_chain_stores(aliases, true));
        p
    });
    assert_eq!(
        found
            .iter()
            .filter(|d| d["rule_code"] == "MUT112")
            .map(|d| d["qualname"].as_str().unwrap())
            .collect::<Vec<_>>(),
        vec!["use"]
    );
}

/// Each alias of a long chain appended to a new list of its own: the pairs of value and place
/// grow with the square of the chain, so past the budget proportional to the source what the
/// function returns (its parameter, or a new list) is unknown, and nothing is reported from it.
#[test]
fn stores_of_a_long_alias_chain_into_many_lists_past_the_budget_return_unknown() {
    let found = check_linear(8_000, |aliases| {
        let p = Project::new(&format!("bounds_alias_chain_many_lists_{aliases}"));
        p.write("pyproject.toml", MUT112_CONFIG)
            .write("m.py", &alias_chain_stores(aliases, false));
        p
    });
    assert!(
        found.iter().all(|d| d["rule_code"] != "MUT112"),
        "{found:#?}"
    );
}

/// A function reading attributes down a chain ten thousand deep (`x = x.child`) under `MUT112`:
/// whether each receiver holds an object the function makes is read from its own definition,
/// not again through every read before it, which took a walk as deep as the chain (and the
/// stack) per read and pass.
#[test]
fn attribute_reads_down_a_long_chain_decide_each_receiver_once() {
    let shape = |links: usize| {
        let mut lines = vec![
            "def walk(node):".to_owned(),
            "    extra = node or []".to_owned(),
            "    extra.append(1)".to_owned(),
            "    x = node".to_owned(),
        ];
        lines.extend((0..links).map(|_| "    x = x.child".to_owned()));
        lines.push("    x.append(1)".to_owned());
        let p = Project::new(&format!("bounds_attribute_chain_{links}"));
        p.write("pyproject.toml", MUT112_CONFIG)
            .write("m.py", &(lines.join("\n") + "\n"));
        p
    };
    let found: Vec<u64> = check_linear(10_000, shape)
        .iter()
        .filter(|d| d["rule_code"] == "MUT112")
        .map(|d| d["line"].as_u64().unwrap())
        .collect();
    assert_eq!(found, vec![3]);
}

/// A function returning the last of a long chain of calls, each handed the previous call's
/// result as two of its arguments (`x40 = choose(x39, x39, flag)`), with `choose` returning
/// either: what each call returns is resolved once, not once per path down the chain.
#[test]
fn returned_calls_handed_the_previous_result_twice_resolve_each_call_once() {
    let calls = 40;
    let found = check_linear(calls, |calls| {
        let mut lines = vec![
            "def choose(a, b, flag):".to_owned(),
            "    return a if flag else b".to_owned(),
            String::new(),
            String::new(),
            "def chain(x0, flag):".to_owned(),
        ];
        for i in 1..=calls {
            lines.push(format!("    x{i} = choose(x{}, x{}, flag)", i - 1, i - 1));
        }
        lines.push(format!("    return x{calls}"));
        lines.extend(
            [
                "",
                "",
                "def use(shared, flag):",
                "    x = chain(shared, flag) if flag else []",
                "    x.append(1)",
            ]
            .map(str::to_owned),
        );
        let p = Project::new(&format!("bounds_returned_call_chain_{calls}"));
        p.write("pyproject.toml", MUT112_CONFIG)
            .write("m.py", &(lines.join("\n") + "\n"));
        p
    });
    let lines: Vec<u64> = found
        .iter()
        .filter(|d| d["rule_code"] == "MUT112")
        .map(|d| d["line"].as_u64().unwrap())
        .collect();
    assert_eq!(lines, vec![6 + calls as u64 + 5]);
}

/// A function of twelve thousand calls, each handed the previous call's result (`v1 = g(v0)`),
/// about as many as its IR budget models, with every rule selected: where each argument may come
/// from (the caller's parameters, objects it constructs) is decided once per value of the
/// function, not by a walk back down the chain at every call.
#[test]
fn calls_each_handed_the_previous_result_find_each_origin_once() {
    let (_, rules, _) =
        Project::new("bounds_call_chain_rules").heki(&["rule", "--all", "--output-format", "json"]);
    let codes: Vec<Value> = serde_json::from_str::<Vec<Value>>(&rules)
        .unwrap()
        .into_iter()
        .map(|rule| rule["code"].clone())
        .collect();
    let config = format!(
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = {}\n",
        Value::from(codes)
    );
    let shape = |calls: usize| {
        let mut lines = vec![
            "def g(x):".to_owned(),
            "    return x".to_owned(),
            String::new(),
            String::new(),
            "def f(p, session):".to_owned(),
            "    v0 = p".to_owned(),
        ];
        for i in 1..=calls {
            lines.push(format!("    v{i} = g(v{})", i - 1));
        }
        lines.push(format!("    return v{calls}"));
        let p = Project::new(&format!("bounds_call_chain_{calls}"));
        p.write("pyproject.toml", &config)
            .write("m.py", &(lines.join("\n") + "\n"));
        p
    };
    let calls = 12_400;
    // The function stays modeled, so that its calls are analyzed at all.
    let (_, hazards, _) = shape(calls).heki(&["assumptions", "--json", "m.py"]);
    let hazards: Vec<Value> = serde_json::from_str(&hazards).unwrap();
    assert!(
        hazards.iter().all(|h| h["kind"] != "unmodeled"),
        "{hazards:#?}"
    );
    assert!(check_linear(calls, shape).is_empty());
}

/// A client made lazily (`Conn.get`) on an object built before `depth` nested loops over the
/// data, reached through a thousand calls handing the object on (`c1 = wrap(c0)`, with `wrap`
/// typed to return a `Conn`) in the innermost loop.
fn lazy_client_under_nested_loops(depth: usize) -> String {
    let links = 1_000;
    let mut lines: Vec<String> = [
        "import requests",
        "",
        "",
        "class Conn:",
        "    def __init__(self):",
        "        self._session = None",
        "",
        "    def get(self, url):",
        "        if self._session is None:",
        "            self._session = requests.Session()",
        "        return self._session.get(url)",
        "",
        "",
        "def wrap(c: Conn) -> Conn:",
        "    return c",
        "",
        "",
        "def scan(urls):",
        "    c0 = Conn()",
    ]
    .map(str::to_owned)
    .into();
    for d in 0..depth {
        lines.push(format!("{}for u{d} in urls:", " ".repeat(4 + d)));
    }
    let indent = " ".repeat(4 + depth);
    for i in 1..=links {
        lines.push(format!("{indent}c{i} = wrap(c{})", i - 1));
    }
    lines.push(format!("{indent}c{links}.get(u0)"));
    lines.join("\n") + "\n"
}

/// Where a value comes from inside nested loops is decided once per loop around it, so the walks
/// grow with the depth of the loops: thirty loops deep (deeper than CPython compiles) they pass
/// the function's budget, and the object then counts as one the loops may construct, as `EFF102`
/// counts a call as running on every iteration unless heki shows that it runs once. In one loop
/// the client is made once per object.
#[test]
fn origins_past_the_walk_budget_count_as_made_in_every_loop() {
    let shape = |depth: usize| {
        let p = Project::new(&format!("bounds_nested_origins_{depth}"));
        p.write("m.py", &lazy_client_under_nested_loops(depth));
        p
    };
    let eff102 = |found: Vec<Value>| found.iter().filter(|d| d["rule_code"] == "EFF102").count();
    assert_eq!(eff102(check(&shape(1))), 0);
    assert_eq!(eff102(check_past_budgets(30, &["guards"], shape)), 1);
}

/// Comparisons whose two operands are one value (`b1 = b0 == b0`), under an invalidation
/// contract: whether a branch depends on a flag, and the flag values on each edge, are decided
/// once per value instead of once per path to it.
#[test]
fn comparisons_sharing_operands_decide_each_value_once() {
    check_linear(30, |depth| {
        let mut lines = vec![
            "class Model:".to_owned(),
            "    def __init__(self):".to_owned(),
            "        self.value = 0".to_owned(),
            String::new(),
            String::new(),
            "def notify():".to_owned(),
            "    pass".to_owned(),
            String::new(),
            String::new(),
            "def chain(model: Model, z):".to_owned(),
            "    model.value = 1".to_owned(),
            "    b0 = True".to_owned(),
        ];
        for i in 1..=depth {
            lines.push(format!("    b{i} = b{} == b{}", i - 1, i - 1));
        }
        lines.push(format!("    if b{depth}:"));
        lines.push("        notify()".to_owned());
        let p = Project::new(&format!("bounds_shared_comparisons_{depth}"));
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[[tool.heki.invalidation]]\nname = \"m\"\ntargets = [\"Model.value\"]\ninvalidators = [\"m.notify\"]\n",
        )
        .write("m.py", &(lines.join("\n") + "\n"));
        p
    });
}

/// Every case of each `match` slices the list the one before made: the objects a loop's
/// iterable may hold are collected once per variable instead of once per path to it.
#[test]
fn slices_of_slices_collect_each_origin_once() {
    let found = check_linear(10, |matches| {
        let mut lines = vec![
            "import httpx".to_owned(),
            String::new(),
            String::new(),
            "def sizes(p):".to_owned(),
            "    x = [1, 2]".to_owned(),
        ];
        for _ in 0..matches {
            lines.push("    match p:".to_owned());
            for c in 0..6 {
                lines.push(format!("        case {c}:"));
                lines.push(format!("            x = x[{c}:]"));
            }
            lines.push("        case _:".to_owned());
            lines.push("            x = x[:1]".to_owned());
        }
        lines.push("    for _ in x:".to_owned());
        lines.push("        httpx.Client()".to_owned());
        let p = Project::new(&format!("bounds_slice_origins_{matches}"));
        p.write("m.py", &(lines.join("\n") + "\n"));
        p
    });
    // Two items at most: the client is made a fixed number of times.
    assert!(found.is_empty(), "{found:#?}");
}

/// Subscripts whose object and index are one value (`t1 = t0[t0]`) in a loop: whether the
/// receiver of `t30.index(x)` outlives an iteration is decided once per variable.
#[test]
fn subscripts_sharing_operands_decide_each_lifetime_once() {
    check_linear(30, |depth| {
        let mut lines = vec![
            "def scan(items, s, x):".to_owned(),
            "    for i in items:".to_owned(),
            "        t0 = s[0]".to_owned(),
        ];
        for i in 1..=depth {
            lines.push(format!("        t{i} = t{}[t{}]", i - 1, i - 1));
        }
        lines.push(format!("        t{depth}.index(x)"));
        // An object made in the iteration does not outlive it, whatever its index.
        lines.extend(
            [
                "",
                "",
                "def fresh(items, make, x):",
                "    for i in items:",
                "        t0 = make(i)",
                "        t1 = t0[t0]",
                "        t1.index(x)",
            ]
            .map(str::to_owned),
        );
        let p = Project::new(&format!("bounds_shared_subscripts_{depth}"));
        p.write("m.py", &(lines.join("\n") + "\n"));
        p
    });
}

/// Eight `match` statements of sixteen cases that pass a value through unchanged: whether a
/// branch on it is exact on every path is decided once per value and depth, not once per
/// path through the cases.
#[test]
fn a_branch_on_a_value_many_cases_pass_through_is_decided_once_per_depth() {
    let found = check_linear(8, |matches| {
        let mut lines = vec!["def decide(p, items):".to_owned(), "    x = 0".to_owned()];
        for _ in 0..matches {
            lines.push("    match p:".to_owned());
            for c in 0..16 {
                lines.push(format!("        case {c}:"));
                // The comment keeps the function's proof state within its budget.
                lines.push(format!(
                    "            # {}",
                    "the value passes through unchanged ".repeat(5)
                ));
                lines.push("            pass".to_owned());
            }
            lines.push("        case _:".to_owned());
            lines.push("            x = 's'".to_owned());
        }
        lines.extend(
            [
                "    acc = []",
                "    for i in items:",
                "        if x:",
                "            acc = acc + [i]",
                "    return acc",
            ]
            .map(str::to_owned),
        );
        let p = Project::new(&format!("bounds_exact_paths_{matches}"));
        p.write("m.py", &(lines.join("\n") + "\n"));
        p
    });
    assert_eq!(
        found.iter().filter(|d| d["rule_code"] == "OPT101").count(),
        1,
        "{found:#?}"
    );
}

/// Operators whose two operands are one value (`t1 = t0 + t0`), thirty deep, in a loop that
/// reallocates the result: whether each operand is computed entry by entry from the previous
/// value, and so whether `DATA101` reads the previous value through it, is decided once per
/// value.
#[test]
fn operators_sharing_operands_decide_each_derivation_once() {
    let found = check_linear(30, |depth| {
        let mut lines = vec!["import numpy as np".to_owned()];
        for (name, first, last) in [
            ("rebuilt", "acc[1:]", format!("(t{depth}, row)")),
            ("grown", "[acc]", format!("t{depth}")),
        ] {
            lines.extend(["", ""].map(str::to_owned));
            lines.push(format!("def {name}(rows):"));
            lines.push("    acc = np.empty(0)".to_owned());
            lines.push("    for row in rows:".to_owned());
            lines.push(format!("        t0 = {first}"));
            for i in 1..=depth {
                lines.push(format!("        t{i} = t{} + t{}", i - 1, i - 1));
            }
            lines.push(format!("        acc = np.concatenate({last})"));
            lines.push("    return acc".to_owned());
        }
        let p = Project::new(&format!("bounds_shared_operators_{depth}"));
        p.write("m.py", &(lines.join("\n") + "\n"));
        p
    });
    // Arithmetic on a slice of the previous array builds a new one; a list doubled thirty times
    // holds the previous array.
    let reported: Vec<&str> = found
        .iter()
        .filter(|d| d["rule_code"] == "DATA101")
        .map(|d| d["qualname"].as_str().unwrap())
        .collect();
    assert_eq!(reported, vec!["grown"], "{found:#?}");
}

/// An item of a display taken at a constant index far past its end (`[acc][10**12]`): the
/// display's own length bounds the look for starred elements before the index.
#[test]
fn an_index_past_a_display_is_read_without_counting_up_to_it() {
    let p = Project::new("bounds_display_index");
    p.write(
        "m.py",
        "import numpy as np\n\n\ndef grown(rows):\n    acc = np.empty(0)\n    for row in rows:\n        acc = np.concatenate(([acc][1000000000000] + [row],))\n    return acc\n",
    );
    let found = check(&p);
    let reported: Vec<&str> = found
        .iter()
        .filter(|d| d["rule_code"] == "DATA101")
        .map(|d| d["qualname"].as_str().unwrap())
        .collect();
    assert_eq!(reported, vec!["grown"], "{found:#?}");
}

/// A function of `loops` loops one after another, each with its own first-iteration flag.
fn flagged_loops(loops: usize) -> String {
    let mut lines = vec![
        "import requests".to_owned(),
        String::new(),
        String::new(),
        "def scan(urls):".to_owned(),
    ];
    for _ in 0..loops {
        lines.extend(
            [
                "    first = True",
                "    for u in urls:",
                "        if first:",
                "            requests.get(u)",
                "            first = False",
            ]
            .map(str::to_owned),
        );
    }
    lines.join("\n") + "\n"
}

/// Each lazy initialization keeps the blocks it covers, a cell per block of the function: the
/// cells a function's lazy initializations take are bounded by its source size, and past the
/// bound none of them is recognized, so every loop's call is reported again.
#[test]
fn lazy_initializations_past_their_budget_are_not_recognized() {
    let shape = |loops: usize| {
        let p = Project::new(&format!("bounds_flags_{loops}"));
        p.write("m.py", &flagged_loops(loops));
        p
    };
    let eff102 = |found: Vec<Value>| found.iter().filter(|d| d["rule_code"] == "EFF102").count();
    assert_eq!(eff102(check(&shape(4))), 0);
    assert_eq!(eff102(check_linear(600, shape)), 600);
}

/// A function initializing `n` globals lazily, each under a condition reading one flag that
/// forces it and the global before it, and loops calling it with and without the flag.
fn forced_lazy_globals(n: usize) -> String {
    let names: Vec<String> = (0..n).map(|i| format!("_s{i}")).collect();
    let mut lines = vec!["import requests".to_owned(), String::new()];
    lines.extend(names.iter().map(|name| format!("{name} = None")));
    lines.extend([
        String::new(),
        String::new(),
        "def connect(force=False):".to_owned(),
        format!("    global {}", names.join(", ")),
        "    if _s0 is None or force:".to_owned(),
        "        _s0 = requests.Session()".to_owned(),
    ]);
    for i in 1..n {
        lines.extend([
            format!("    if _s{i} is None or force or _s{} is None:", i - 1),
            format!("        _s{i} = requests.Session()"),
        ]);
    }
    lines.extend(
        [
            "    return _s0",
            "",
            "",
            "def run(urls):",
            "    for u in urls:",
            "        connect().get(u)",
            "",
            "",
            "def run_forced(urls):",
            "    for u in urls:",
            "        connect(True).get(u)",
        ]
        .map(str::to_owned),
    );
    lines.join("\n") + "\n"
}

/// The conditions of a function's lazy initializations are read once per value: a flag every
/// condition tests and the values each condition shares with the next are followed once, so
/// the steps grow with the conditions. Only the loop passing the flag makes a session per item.
/// The size stays below the cells of the lazy initializations' blocks, past which none is
/// recognized ([`lazy_initializations_past_their_budget_are_not_recognized`]).
#[test]
fn conditions_sharing_a_forcing_flag_are_read_once_per_value() {
    let shape = |n: usize| {
        let p = Project::new(&format!("bounds_forced_lazy_{n}"));
        p.write("m.py", &forced_lazy_globals(n));
        p
    };
    let lines = |found: Vec<Value>| -> BTreeSet<u64> {
        (found.iter())
            .filter(|d| d["rule_code"] == "EFF102")
            .map(|d| d["line"].as_u64().unwrap())
            .collect()
    };
    let n = 48;
    let forced_call = 3 * n as u64 + 17;
    assert_eq!(lines(check_linear(n, shape)), BTreeSet::from([forced_call]));
}

/// A chain of `n` tests, each calling a project function and then resetting one attribute, set
/// again at the end: whether a reset or a call's drops last until the function returns is
/// asked at each of them, and the walks behind the answers run once per function.
#[test]
fn resets_between_calls_share_the_search_for_a_later_store() {
    let shape = |n: usize| {
        let p = Project::new(&format!("bounds_resets_between_calls_{n}"));
        let mut text = String::from("def set_value(k):\n    return k\n\ndef reset(obj, k):\n");
        for j in 0..n {
            text.push_str(&format!(
                "    if k == {j}:\n        set_value({j})\n    obj.conn = None\n"
            ));
        }
        text.push_str("    obj.conn = set_value(0)\n");
        p.write("m.py", &text);
        p
    };
    assert!(check_linear(400, shape).is_empty());
}

/// `n` attributes in one function, each set on one arm of an `if` and reset on the other: the
/// search for a store that may follow a reset of an attribute walks from that attribute's
/// stores only down to its resets, so the searches of all the attributes stay linear.
#[test]
fn resets_on_other_arms_search_down_to_their_own_resets() {
    let shape = |n: usize| {
        let p = Project::new(&format!("bounds_resets_other_arms_{n}"));
        let mut text = String::from("def reset(obj, k):\n");
        for j in 0..n {
            text.push_str(&format!(
                "    if k == {j}:\n        obj.a{j} = k\n    else:\n        obj.a{j} = None\n"
            ));
        }
        p.write("m.py", &text);
        p
    };
    assert!(check_linear(400, shape).is_empty());
}

/// `n` pairs of objects in one loop, each pair's first reset by a helper: only the lookup on
/// the reset object makes a connection on each iteration, and the loop's resets are indexed
/// once.
#[test]
fn loop_resets_share_the_receiver_index() {
    let source = |n: usize| {
        let mut text = String::from(
            "import sqlite3\n\nclass Pool:\n    def __init__(self):\n        self.conn = None\n    def reset(self):\n        self.conn = None\n    def get(self):\n        if self.conn is None:\n            self.conn = sqlite3.connect(':memory:')\n        return self.conn\n\ndef run(jobs):\n",
        );
        for i in 0..n {
            text.push_str(&format!("    a{i} = Pool()\n    b{i} = Pool()\n"));
        }
        text.push_str("    for job in jobs:\n");
        for i in 0..n {
            text.push_str(&format!(
                "        a{i}.reset()\n        b{i}.get().execute(job)\n        a{i}.get().execute(job)  # EFF102\n"
            ));
        }
        text
    };
    let shape = |n: usize| {
        let p = Project::new(&format!("bounds_loop_resets_{n}"));
        p.write("m.py", &source(n));
        p
    };
    let n = 400;
    let clients: Vec<u64> = (check_linear(n, shape).iter())
        .filter(|d| d["rule_code"] == "EFF102")
        .map(|d| d["line"].as_u64().unwrap())
        .collect();
    let marked: Vec<u64> = (source(n).lines().enumerate())
        .filter(|(_, line)| line.ends_with("# EFF102"))
        .map(|(i, _)| i as u64 + 1)
        .collect();
    assert_eq!(marked.len(), n);
    assert_eq!(clients, marked);
}

/// `n` loops in one function, each with a handler resetting a lazy initialization through a
/// helper and a branch that continues, every other one leaving the loop after the reset: the
/// blocks from which a loop goes round again are walked once per loop, and only the loops that go
/// round after the reset make a connection on each iteration.
#[test]
fn blocks_going_round_are_walked_once_per_loop() {
    let source = |n: usize| {
        let mut text = String::from(
            "import sqlite3\n\nclass Store:\n    def __init__(self):\n        self._conn = None\n    def conn(self):\n        if self._conn is None:\n            self._conn = sqlite3.connect(':memory:')\n        return self._conn\n    def drop(self):\n        self._conn = None\n\ndef run(store: Store, groups):\n",
        );
        for i in 0..n {
            let (mark, leave) = if i % 2 == 1 {
                ("  # EFF102", "")
            } else {
                ("", "\n            break")
            };
            text.push_str(&format!(
                "    for job in groups.g{i}:\n        try:\n            store.conn().execute(job){mark}\n        except sqlite3.Error:\n            store.drop(){leave}\n        if job.skip:\n            continue\n"
            ));
        }
        text
    };
    let shape = |n: usize| {
        let p = Project::new(&format!("bounds_going_round_{n}"));
        p.write("m.py", &source(n));
        p
    };
    let n = 400;
    let clients: Vec<u64> = (check_linear(n, shape).iter())
        .filter(|d| d["rule_code"] == "EFF102")
        .map(|d| d["line"].as_u64().unwrap())
        .collect();
    let marked: Vec<u64> = (source(n).lines().enumerate())
        .filter(|(_, line)| line.ends_with("# EFF102"))
        .map(|(i, _)| i as u64 + 1)
        .collect();
    assert_eq!(marked.len(), n / 2);
    assert_eq!(clients, marked);
}

/// A chain of `n` functions, each resetting a global of its own and calling the next, two
/// lazy initializations keeping the second global and the last one, and forced calls resetting
/// through the chain before calling each.
fn resets_through_a_chain(n: usize) -> String {
    let mut lines = vec!["import requests".to_owned(), String::new()];
    lines.extend((0..n).map(|i| format!("_g{i} = None")));
    for i in 0..n {
        lines.extend([
            String::new(),
            String::new(),
            format!("def f{i}():"),
            format!("    global _g{i}"),
            format!("    _g{i} = None"),
        ]);
        if i + 1 < n {
            lines.push(format!("    f{}()", i + 1));
        }
    }
    for (name, global) in [("near", 1), ("far", n - 1)] {
        lines.extend([
            String::new(),
            String::new(),
            format!("def inner_{name}():"),
            format!("    global _g{global}"),
            format!("    if _g{global} is None:"),
            format!("        _g{global} = requests.Session()"),
            format!("    return _g{global}"),
            String::new(),
            String::new(),
            format!("def outer_{name}(force=False):"),
            "    if force:".to_owned(),
            "        f0()".to_owned(),
            format!("    return inner_{name}()"),
        ]);
    }
    lines.extend(
        [
            "",
            "",
            "def run(urls):",
            "    for u in urls:",
            "        outer_near(True)",
            "        outer_far(True)",
        ]
        .map(str::to_owned),
    );
    lines.join("\n") + "\n"
}

/// A function keeps at most `DROPS_LIMIT` resets, its own and then those of its calls in their
/// order, so the resets a chain of helpers makes grow with the chain, not with its square. A
/// reset past the limit is not seen: the forced call resetting the last global keeps the guard
/// of the lazy initialization keeping it, and the one resetting the second global reports.
#[test]
fn resets_through_calls_are_kept_up_to_a_limit() {
    let shape = |n: usize| {
        let p = Project::new(&format!("bounds_reset_chain_{n}"));
        p.write("m.py", &resets_through_a_chain(n));
        p
    };
    let n = 400;
    let text = resets_through_a_chain(n);
    let line_of = |call: &str| (text.lines().position(|l| l == call)).map(|i| i as u64 + 1);
    let found: BTreeSet<u64> = (check_linear(n, shape).iter())
        .filter(|d| d["rule_code"] == "EFF102")
        .map(|d| d["line"].as_u64().unwrap())
        .collect();
    let near = line_of("        outer_near(True)").unwrap();
    assert_eq!(found, BTreeSet::from([near]));
}

/// A ladder of `n` mixins, each deriving from the two before it, under a pydantic model with a
/// look-around pattern.
fn model_config_ladder(n: usize) -> String {
    let mut lines = vec![
        "from pydantic import BaseModel, Field".to_owned(),
        String::new(),
        String::new(),
        "class L0:".to_owned(),
        "    pass".to_owned(),
        String::new(),
        String::new(),
        "class L1(L0):".to_owned(),
        "    pass".to_owned(),
    ];
    for i in 2..n {
        lines.extend([
            String::new(),
            String::new(),
            format!("class L{i}(L{}, L{}):", i - 1, i - 2),
            "    pass".to_owned(),
        ]);
    }
    lines.extend([
        String::new(),
        String::new(),
        format!("class Model(L{}, BaseModel):", n - 1),
        "    x: str = Field(pattern=r\"(?=a)a\")".to_owned(),
    ]);
    lines.join("\n") + "\n"
}

/// `DATA104` reads the merged `regex_engine` of a model along its bases, each base once: the
/// ladder's bases are shared, and a walk taking each path would grow exponentially with it. No
/// class sets one, so the pattern is reported.
#[test]
fn the_regex_engine_over_a_ladder_of_shared_bases_is_read_per_base_once() {
    let shape = |n: usize| {
        let p = Project::new(&format!("bounds_model_config_{n}"));
        p.write(
            "pyproject.toml",
            "[tool.heki.lint]\nselect = [\"DATA104\"]\n",
        )
        .write("m.py", &model_config_ladder(n));
        p
    };
    let found = check_linear(400, shape);
    let data104 = found.iter().filter(|d| d["rule_code"] == "DATA104").count();
    assert_eq!(data104, 1);
}

/// A function of `loops` loops one after another, each making a session per item only where a
/// module dict does not hold one for it yet.
fn keyed_loops(loops: usize) -> String {
    let mut lines = vec![
        "import requests".to_owned(),
        String::new(),
        "_SESSIONS = {}".to_owned(),
        String::new(),
        String::new(),
        "def scan(urls):".to_owned(),
    ];
    for _ in 0..loops {
        lines.extend(
            [
                "    for u in urls:",
                "        if u not in _SESSIONS:",
                "            _SESSIONS[u] = requests.Session()",
            ]
            .map(str::to_owned),
        );
    }
    lines.join("\n") + "\n"
}

/// The lazy initializations of items of containers take their cells from the same budget: past
/// it none of them is recognized, so every loop's call is reported again.
#[test]
fn keyed_lazy_initializations_past_their_budget_are_not_recognized() {
    let shape = |loops: usize| {
        let p = Project::new(&format!("bounds_keyed_{loops}"));
        p.write("m.py", &keyed_loops(loops));
        p
    };
    let eff102 = |found: Vec<Value>| found.iter().filter(|d| d["rule_code"] == "EFF102").count();
    assert_eq!(eff102(check(&shape(4))), 0);
    assert_eq!(eff102(check_linear(600, shape)), 600);
}

/// A coroutine waiting `waits` times on one future, then awaiting its completion as many times,
/// then waiting once more.
fn waits_then_awaits(waits: usize) -> String {
    let mut lines = vec![
        "import asyncio".to_owned(),
        "from concurrent.futures import Future".to_owned(),
        String::new(),
        String::new(),
        "async def drain(f: Future):".to_owned(),
    ];
    lines.extend((0..waits).map(|_| "    f.result()".to_owned()));
    lines.extend((0..waits).map(|_| "    await asyncio.wrap_future(f)".to_owned()));
    lines.push("    return f.result()".to_owned());
    lines.join("\n") + "\n"
}

/// Each wait on a future looks up once whether an `await` before it in its block saw the future
/// finish: only the waits before the first `await` block (reported as one root cause past ten).
#[test]
fn waits_on_a_future_look_up_the_awaits_before_them_once() {
    let shape = |waits: usize| {
        let p = Project::new(&format!("bounds_waits_{waits}"));
        p.write("m.py", &waits_then_awaits(waits));
        p
    };
    for waits in [4, 400] {
        let found = if waits > 10 {
            check_linear(waits, shape)
        } else {
            check(&shape(waits))
        };
        let lines: Vec<u64> = found
            .iter()
            .filter(|d| common::tiered_code(d) == "EFF101 [heuristic]")
            .map(|d| d["line"].as_u64().unwrap())
            .collect();
        let expected: Vec<u64> = if waits > 10 {
            vec![6]
        } else {
            (6..6 + waits as u64).collect()
        };
        assert_eq!(lines, expected, "{waits} waits");
        if waits > 10 {
            let more = format!("(+{} more async call sites", waits - 1);
            assert!(found[0]["message"].as_str().unwrap().contains(&more));
        }
    }
}

/// A statement rebuilt `steps` times, each time one of two ways, then run; and a flag set
/// through `steps` assignments each `|` of the one before with itself.
fn rebuilt_statement_and_flags(steps: usize) -> String {
    let mut lines = vec![
        "import socket".to_owned(),
        "import sqlite3".to_owned(),
        String::new(),
        String::new(),
        "def migrate(conn: sqlite3.Connection, ids, flag):".to_owned(),
        "    sql = \"CREATE TABLE t (x)\"".to_owned(),
    ];
    for _ in 0..steps {
        lines.push("    sql = sql.upper() if flag else sql.lower()".to_owned());
    }
    lines.push("    for i in ids:".to_owned());
    lines.push("        conn.execute(sql)".to_owned());
    lines.extend(["".to_owned(), "".to_owned()]);
    lines.push("async def resolve(ip):".to_owned());
    lines.push("    f0 = socket.AI_NUMERICHOST".to_owned());
    for i in 1..=steps {
        lines.push(format!("    f{i} = f{} | f{}", i - 1, i - 1));
    }
    lines.push(format!(
        "    return socket.getaddrinfo(ip, 0, flags=f{steps})"
    ));
    lines.join("\n") + "\n"
}

/// The DDL walk decides each value once, and the flags of an argument visit each value once:
/// both are linear in the steps, not exponential.
#[test]
fn statements_and_flags_rebuilt_from_shared_values_are_decided_once() {
    let shape = |steps: usize| {
        let p = Project::new(&format!("bounds_rebuilt_{steps}"));
        p.write("m.py", &rebuilt_statement_and_flags(steps));
        p
    };
    // The statement stays DDL and the host numeric.
    for diags in [check(&shape(4)), check_linear(40, shape)] {
        assert!(diags.is_empty(), "{diags:#?}");
    }
}

/// Task factories at the end of a long chain of copies of one coroutine (`EFF107`): what each
/// call's argument is, and the values its task reaches, are indexed once per function instead of
/// searched once per call.
#[test]
fn task_factories_at_the_end_of_a_copy_chain_take_linear_time() {
    // 4,000 copies and 400 calls at the full size.
    let found = check_linear(SCALE, |k| {
        let (copies, calls) = (500 * k, 50 * k);
        let mut lines = vec![
            "import asyncio".to_owned(),
            String::new(),
            String::new(),
            "async def work():".to_owned(),
            "    pass".to_owned(),
            String::new(),
            String::new(),
            "async def spawn(background):".to_owned(),
            "    v0 = work()".to_owned(),
        ];
        lines.extend((1..=copies).map(|i| format!("    v{i} = v{}", i - 1)));
        lines.extend((0..calls).map(|j| format!("    t{j} = asyncio.create_task(v{copies})")));
        // Every task but the first is kept, so that one report shows the rule ran.
        lines.extend((1..calls).map(|j| format!("    background.add(t{j})")));
        let p = Project::new(&format!("bounds_task_copies_{k}"));
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nextend-select = [\"EFF107\"]\n",
        )
        .write("m.py", &(lines.join("\n") + "\n"));
        p
    });
    let tasks: Vec<&Value> = found
        .iter()
        .filter(|d| d["rule_code"] == "EFF107")
        .collect();
    assert_eq!(tasks.len(), 1, "{tasks:?}");
    assert_eq!(tasks[0]["target"], "asyncio.create_task->t0");
}

/// A shared value copied along a long chain of assignments (`v1 = v0`, `v2 = v1`, ...) before
/// `MUT114` reads which object each copy is: each copy's origin is found once.
#[test]
fn a_long_copy_chain_of_a_shared_value_finds_each_origin_once() {
    let found = check_linear(4000, |copies| {
        let mut lines = vec![
            "from functools import lru_cache".to_owned(),
            String::new(),
            String::new(),
            "@lru_cache(maxsize=None)".to_owned(),
            "def rows(name):".to_owned(),
            "    return [[name]]".to_owned(),
            String::new(),
            String::new(),
            "def extend(name):".to_owned(),
            "    v0 = rows(name)".to_owned(),
        ];
        for i in 1..=copies {
            lines.push(format!("    v{i} = v{}", i - 1));
        }
        lines.push(format!("    v{copies}.append([name])"));
        let p = Project::new(&format!("bounds_shared_copy_chain_{copies}"));
        p.write("m.py", &(lines.join("\n") + "\n"));
        p
    });
    let reported: Vec<&str> = found
        .iter()
        .filter(|d| d["rule_code"] == "MUT114")
        .map(|d| d["qualname"].as_str().unwrap())
        .collect();
    assert_eq!(reported, vec!["extend"], "{found:#?}");
}

/// Many attributes read from one shared value, each a value of its own, and changed after: the
/// memo and lazy-initialization writes of all of them are read in one walk of the function.
#[test]
fn many_shared_values_read_their_memo_writes_in_one_walk() {
    let found = check_linear(3000, |values| {
        let mut lines = vec![
            "from functools import lru_cache".to_owned(),
            String::new(),
            String::new(),
            "@lru_cache(maxsize=None)".to_owned(),
            "def config(name):".to_owned(),
            "    return object()".to_owned(),
            String::new(),
            String::new(),
            "def touch(name):".to_owned(),
            "    root = config(name)".to_owned(),
        ];
        for i in 0..values {
            lines.push(format!("    a{i} = root.a{i}"));
            lines.push(format!("    a{i}.cache_size = {i}"));
        }
        let p = Project::new(&format!("bounds_many_shared_values_{values}"));
        p.write("m.py", &(lines.join("\n") + "\n"));
        p
    });
    let reported = found.iter().filter(|d| d["rule_code"] == "MUT114").count();
    assert_eq!(reported, 3000, "{found:#?}");
}

/// A helper initializing thousands of attributes of its argument lazily, each under its own
/// test (`if p.a0 is None: p.a0 = 0`), also filling another attribute there (`p.b0 = 0`): the
/// walks that find what each test guards and whether every way out of it sets the attribute
/// share the function's budget, past which no lazy initialization is recognized and the changes
/// count.
#[test]
fn lazy_initializations_past_the_budget_count_as_changes() {
    for fills in [false, true] {
        let found = check_linear(3000, |attributes| {
            let mut lines = vec![
                "from functools import lru_cache".to_owned(),
                String::new(),
                String::new(),
                "@lru_cache(maxsize=None)".to_owned(),
                "def config(name):".to_owned(),
                "    return object()".to_owned(),
                String::new(),
                String::new(),
                "def fill(p):".to_owned(),
            ];
            for i in 0..attributes {
                lines.push(format!("    if p.a{i} is None:"));
                if fills {
                    lines.push(format!("        p.b{i} = {i}"));
                }
                lines.push(format!("        p.a{i} = {i}"));
            }
            lines.extend(["", "", "def use(name):", "    fill(config(name))"].map(str::to_owned));
            let p = Project::new(&format!(
                "bounds_many_lazy_initializations_{fills}_{attributes}"
            ));
            p.write("m.py", &(lines.join("\n") + "\n"));
            p
        });
        let reported: Vec<&str> = found
            .iter()
            .filter(|d| d["rule_code"] == "MUT114")
            .map(|d| d["qualname"].as_str().unwrap())
            .collect();
        assert_eq!(reported, vec!["use"], "{fills}: {found:#?}");
    }
}

/// Each list copies the one before (`x1 = list(x0)`): the size of the last is not followed
/// past a few constructors, and each is decided once.
#[test]
fn chains_of_builtin_constructors_are_followed_a_bounded_depth() {
    let diags = check_linear(3000, |copies| {
        let mut lines = vec![
            "import httpx".to_owned(),
            String::new(),
            String::new(),
            "def copies():".to_owned(),
            "    x0 = [1, 2]".to_owned(),
        ];
        for i in 1..=copies {
            lines.push(format!("    x{i} = list(x{})", i - 1));
        }
        lines.push("    for _ in x4:".to_owned());
        lines.push("        httpx.Client()".to_owned());
        lines.push(format!("    for _ in x{copies}:"));
        lines.push("        httpx.Client()".to_owned());
        let p = Project::new(&format!("bounds_constructor_chain_{copies}"));
        p.write("m.py", &(lines.join("\n") + "\n"));
        p
    });
    // Four copies keep two items; three thousand are past the depth the sizes follow.
    let lines: Vec<u64> = diags.iter().map(|d| d["line"].as_u64().unwrap()).collect();
    assert_eq!(lines, [3009], "{diags:#?}");
}

/// Two lists that extend each other: the size of each asks for the other's at the same store,
/// and the question is answered once, as not fixed, instead of recursing until the stack ends.
#[test]
fn lists_that_extend_each_other_are_not_fixed() {
    let p = Project::new("bounds_mutual_extend");
    p.write(
        "m.py",
        "import sqlite3\n\n\ndef f(conn: sqlite3.Connection):\n    a = []\n    b = []\n    a.extend(b)\n    b.extend(a)\n    for x in a:\n        conn.execute(\"SELECT ?\", (x,))\n",
    );
    let found = check(&p);
    let queries: Vec<&Value> = found
        .iter()
        .filter(|d| common::tiered_code(d) == "EFF103 [heuristic]")
        .collect();
    assert_eq!(queries.len(), 1, "{found:#?}");
}

/// A thousand lists, each extending the next: the size of each asks for the size of the next, a
/// thousand questions deep, a stack frame for each when each is decided inside the one asking
/// it. The sizes are decided a bounded depth at a time, with the answers of the whole recursion:
/// the chain, followed to its end, holds one item, and closed into a cycle, its sizes depend on
/// themselves and are not fixed. The loop copying the chain's items into the
/// queried list runs as many times as the chain holds: its count is asked under the waits too.
#[test]
fn a_chain_of_lists_extending_each_other_is_followed_to_its_end() {
    const LISTS: usize = 1000;
    let p = Project::new("bounds_extend_chain");
    for (module, closed) in [("chain.py", false), ("cycle.py", true)] {
        let mut lines = vec![
            "import sqlite3".to_owned(),
            String::new(),
            String::new(),
            "def f(conn: sqlite3.Connection):".to_owned(),
        ];
        lines.extend((0..LISTS - 1).map(|i| format!("    a{i} = []")));
        let last = LISTS - 1;
        lines.push(format!("    a{last} = [{}]", if closed { "" } else { "1" }));
        lines.extend((0..last).map(|i| format!("    a{i}.extend(a{})", i + 1)));
        if closed {
            lines.push(format!("    a{last}.extend(a0)"));
        }
        lines.extend(
            [
                "    queried = []",
                "    for x in a0:",
                "        queried.append(x)",
                "    for x in queried:",
                "        conn.execute(\"SELECT ?\", (x,))",
            ]
            .map(str::to_owned),
        );
        p.write(module, &(lines.join("\n") + "\n"));
    }
    let found = check(&p);
    let queries: Vec<&str> = found
        .iter()
        .filter(|d| common::tiered_code(d) == "EFF103 [heuristic]")
        .map(|d| d["path"].as_str().unwrap())
        .collect();
    assert_eq!(queries, ["cycle.py"], "{found:#?}");
}

/// A list extending `chains` chains of lists, each 66 deep, one more than the size facts decide
/// nested at a time: the list's size is decided again after each chain, and every decision from
/// the first wait on takes its steps from one budget of the function's size facts, which they
/// share with every chain. The chains are empty, so the loop over the list runs no query.
#[test]
fn a_list_extending_many_deep_chains_is_decided_again_on_one_budget() {
    const DEPTH: usize = 66;
    let shape = |chains: usize| {
        let p = Project::new(&format!("bounds_extend_chains_{chains}"));
        let mut lines = vec![
            "import sqlite3".to_owned(),
            String::new(),
            String::new(),
            "def f(conn: sqlite3.Connection):".to_owned(),
            "    acc = []".to_owned(),
        ];
        for c in 0..chains {
            lines.extend((0..DEPTH).map(|k| format!("    c{c}_{k} = []")));
            lines.push(format!("    acc.extend(c{c}_0)"));
            lines.extend((1..DEPTH).map(|k| format!("    c{c}_{}.extend(c{c}_{k})", k - 1)));
        }
        lines.push("    for x in acc:".to_owned());
        lines.push("        conn.execute(\"SELECT ?\", (x,))".to_owned());
        p.write("m.py", &(lines.join("\n") + "\n"));
        p
    };
    let (found, steps) = past_budgets(128, &[], shape, |p| {
        let (found, steps) = check_counted(p);
        ((found, steps.clone()), steps)
    });
    assert!(
        found
            .iter()
            .all(|d| common::tiered_code(d) != "EFF103 [heuristic]"),
        "{found:#?}"
    );
    let replays = steps[&("heki_ir::facts::FnIndex::sizes".to_owned(), None)];
    assert!(replays.taken > 0 && !replays.spent, "{replays:?}");
}

/// A length test repeated through `steps` assignments, each `and` of the one before with its
/// double negation: every value implies the same one cap, kept once, so the caps stay one per
/// measured value instead of doubling at each step.
fn repeated_length_test(steps: usize) -> String {
    let mut lines = vec![
        "import sqlite3".to_owned(),
        String::new(),
        String::new(),
        "def f(conn: sqlite3.Connection, xs):".to_owned(),
        "    b0 = len(xs) <= 6".to_owned(),
    ];
    for i in 1..=steps {
        lines.push(format!("    b{i} = b{} and not not b{}", i - 1, i - 1));
    }
    lines.push(format!("    if not b{steps}:"));
    lines.push("        raise ValueError(xs)".to_owned());
    lines.push("    for x in xs:".to_owned());
    lines.push("        conn.execute(\"SELECT ?\", (x,))".to_owned());
    lines.join("\n") + "\n"
}

#[test]
fn length_tests_repeated_through_assignments_keep_one_cap() {
    let shape = |steps: usize| {
        let p = Project::new(&format!("bounds_repeated_len_{steps}"));
        p.write("m.py", &repeated_length_test(steps));
        p
    };
    for found in [check(&shape(4)), check_linear(40, shape)] {
        // The loop runs at most six times, so it is no N+1.
        assert!(
            !found.iter().any(|d| d["rule_code"] == "EFF103"),
            "{found:#?}"
        );
    }
}

/// A query a sort key runs, the key reached through `depth` nested `functools.partial` objects
/// and `copies` copies before the call.
fn partial_chain(depth: usize, copies: usize) -> String {
    let mut out = vec![
        "import functools".to_owned(),
        "import sqlite3".to_owned(),
        String::new(),
        String::new(),
        "def score(conn: sqlite3.Connection, uid):".to_owned(),
        "    return conn.execute(\"SELECT ?\", (uid,))".to_owned(),
        String::new(),
        String::new(),
        "def rank(conn: sqlite3.Connection, ids):".to_owned(),
        "    k0 = functools.partial(score, conn)".to_owned(),
    ];
    for k in 1..=depth {
        out.push(format!("    k{k} = functools.partial(k{})", k - 1));
    }
    out.push(format!("    c0 = k{depth}"));
    for c in 1..=copies {
        out.push(format!("    c{c} = c{}", c - 1));
    }
    out.push(format!("    return sorted(ids, key=c{copies})"));
    out.join("\n") + "\n"
}

/// The callable a builtin calls once per item is followed through at most 16 copies and 16
/// nested partial objects, a walk at every call handing one: past either bound the sort key is
/// not resolved, so its query is not reported.
#[test]
fn callables_past_the_partial_and_copy_bounds_are_not_followed() {
    let shape = |depth: usize, copies: usize| {
        let p = Project::new(&format!("bounds_partials_{depth}_{copies}"));
        p.write("m.py", &partial_chain(depth, copies));
        p
    };
    let queries = |found: Vec<Value>| {
        (found.iter())
            .filter(|d| common::tiered_code(d) == "EFF103 [heuristic]")
            .count()
    };
    assert_eq!(queries(check(&shape(3, 3))), 1);
    assert_eq!(queries(check_linear(30, |depth| shape(depth, 3))), 0);
    assert_eq!(queries(check_linear(30, |copies| shape(3, copies))), 0);
}

/// Thousands of names unpacked from one display of the previous value
/// (`a0, a1, ... = acc, acc, ...`), each rebuilt entry by entry, in a function with as many
/// starred elements elsewhere: where each display starts unpacking is indexed once.
#[test]
fn names_unpacked_from_one_display_find_its_starred_elements_once() {
    let found = check_linear(3000, |n| {
        let names: Vec<String> = (0..n).map(|i| format!("a{i}")).collect();
        let mut lines = vec![
            "import numpy as np".to_owned(),
            String::new(),
            String::new(),
            "def rebuilt(rows):".to_owned(),
            "    acc = np.empty(0)".to_owned(),
            "    for row in rows:".to_owned(),
        ];
        for i in 0..n {
            lines.push(format!("        b{i} = [*row]"));
        }
        lines.push(format!(
            "        {} = {}",
            names.join(", "),
            vec!["acc"; n].join(", ")
        ));
        let scaled: Vec<String> = names.iter().map(|a| format!("{a} * 2")).collect();
        lines.push(format!(
            "        acc = np.concatenate(({}, [row]))",
            scaled.join(", ")
        ));
        lines.push("    return acc".to_owned());
        let p = Project::new(&format!("bounds_unpacked_display_{n}"));
        p.write("m.py", &(lines.join("\n") + "\n"));
        p
    });
    // Every operand is computed entry by entry from the previous array.
    assert!(
        !found.iter().any(|d| d["rule_code"] == "DATA101"),
        "{found:#?}"
    );
}

/// `loops` loops over one tuple display of `loops` starred elements and a plain one, each
/// leaving on its first item, with a blocking call in the body and one in the `else`.
fn loops_over_one_starred_display(loops: usize) -> String {
    let mut lines = vec![
        "import time".to_owned(),
        String::new(),
        String::new(),
        "async def scan(xs):".to_owned(),
        format!("    names = ({}1,)", "*xs, ".repeat(loops)),
    ];
    for _ in 0..loops {
        lines.extend(
            [
                "    for _ in names:",
                "        time.sleep(1)",
                "        break",
                "    else:",
                "        time.sleep(2)",
            ]
            .map(str::to_owned),
        );
    }
    lines.join("\n") + "\n"
}

/// Many loops over one display with as many starred elements before its plain one: whether it
/// yields an item is decided once for the display, not once per loop, so every `else` is dead
/// and only the bodies' calls are reported.
#[test]
fn loops_over_one_display_decide_its_items_once() {
    let found = check_linear(512, |n| {
        let p = Project::new(&format!("bounds_loops_one_display_{n}"));
        p.write("m.py", &loops_over_one_starred_display(n));
        p
    });
    // One report for the function, at the first body: the 512 bodies, no `else`.
    let blocking: Vec<(u64, &str)> = found
        .iter()
        .filter(|d| d["rule_code"] == "EFF101")
        .map(|d| (d["line"].as_u64().unwrap(), d["message"].as_str().unwrap()))
        .collect();
    assert!(
        matches!(blocking[..], [(7, m)] if m.contains("(+511 more async call sites")),
        "{blocking:#?}"
    );
}

/// A string constant of `bytes` bytes and `aliases` names bound one to the next, the last run
/// as a statement in a loop.
fn aliased_schema(bytes: usize, aliases: usize) -> String {
    let mut lines = vec![
        "import sqlite3".to_owned(),
        String::new(),
        format!("S0 = \"CREATE TABLE t (x{})\"", "x".repeat(bytes)),
    ];
    for i in 1..=aliases {
        lines.push(format!("S{i} = S{}", i - 1));
    }
    lines.extend([
        String::new(),
        String::new(),
        "def setup(conn: sqlite3.Connection, rows):".to_owned(),
        "    for row in rows:".to_owned(),
        format!("        conn.execute(S{aliases})"),
    ]);
    lines.join("\n") + "\n"
}

/// The module's string constants keep one copy of each text, however many names alias it: a
/// 1 MiB schema with 1,000 aliases is no gigabyte of copies.
#[test]
fn aliases_of_a_large_string_constant_share_its_text() {
    // A copy per alias costs the text's size times the aliases: both grow with the shape.
    let diags = check_linear(SCALE, |k| {
        let p = Project::new(&format!("bounds_aliased_schema_{k}"));
        p.write("m.py", &aliased_schema(k << 17, 125 * k));
        p
    });
    // The statement is DDL: no query runs per row.
    assert!(diags.is_empty(), "{diags:#?}");
}

/// A helper filling thousands of items of its argument's attribute, each in a branch of its own
/// (`if flag: p.items[0] = 0`): the `not in` tests that would make a store a memo fill are found
/// in one walk of the blocks.
#[test]
fn item_stores_in_many_branches_find_membership_tests_once() {
    let found = check_linear(3000, |stores| {
        let mut lines = vec![
            "from functools import lru_cache".to_owned(),
            String::new(),
            String::new(),
            "@lru_cache(maxsize=None)".to_owned(),
            "def config(name):".to_owned(),
            "    return object()".to_owned(),
            String::new(),
            String::new(),
            "def fill(p, flag):".to_owned(),
        ];
        for i in 0..stores {
            lines.push("    if flag:".to_owned());
            lines.push(format!("        p.items[{i}] = {i}"));
        }
        lines.extend(["", "", "def use(name):", "    fill(config(name), True)"].map(str::to_owned));
        let p = Project::new(&format!("bounds_branch_item_stores_{stores}"));
        p.write("m.py", &(lines.join("\n") + "\n"));
        p
    });
    let reported: Vec<&str> = found
        .iter()
        .filter(|d| d["rule_code"] == "MUT114")
        .map(|d| d["qualname"].as_str().unwrap())
        .collect();
    assert_eq!(reported, vec!["use"], "{found:#?}");
}

/// A function with a long chain of aliases of a class and as many attribute stores through the
/// last one (`a4000.x0 = 0`, ...): whether a store rebinds a class attribute follows each copy
/// once.
#[test]
fn stores_through_a_long_alias_chain_resolve_each_copy_once() {
    let found = check_linear(4_000, |links| {
        let mut lines = vec![
            "class K:".to_owned(),
            "    pass".to_owned(),
            String::new(),
            String::new(),
            "def configure():".to_owned(),
            "    a0 = K".to_owned(),
        ];
        for i in 1..=links {
            lines.push(format!("    a{i} = a{}", i - 1));
        }
        for i in 0..links {
            lines.push(format!("    a{links}.x{i} = 0"));
        }
        let p = Project::new(&format!("bounds_alias_chain_stores_{links}"));
        p.write("m.py", &(lines.join("\n") + "\n"));
        p
    });
    assert!(found.is_empty(), "{found:#?}");
}

/// A strict `read-owners` target on a class with thousands of subclasses and as many functions
/// reading the attribute on an object of unknown class: the classes the target covers are found
/// once per rule and name, not once per read. Every read but one is in an allowed reader.
#[test]
fn strict_reads_of_a_target_with_many_subclasses_find_its_classes_once() {
    let found = check_linear(3_000, |classes| {
        let mut lines = vec![
            "class Base:".to_owned(),
            "    def __init__(self):".to_owned(),
            "        self.secret = 0".to_owned(),
        ];
        for i in 0..classes {
            lines.extend([
                String::new(),
                String::new(),
                format!("class Sub{i}(Base):"),
                "    pass".to_owned(),
            ]);
        }
        for i in 0..=classes {
            let name = if i == classes {
                "peek".to_owned()
            } else {
                format!("allowed{i}")
            };
            lines.extend([
                String::new(),
                String::new(),
                format!("def {name}(obj):"),
                "    return obj.secret".to_owned(),
            ]);
        }
        let p = Project::new(&format!("bounds_strict_reads_{classes}"));
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[[tool.heki.read-owners]]\nname = \"m\"\ntargets = [\"Base.secret\"]\nallowed-readers = [\"m.allowed*\", \"m.Base.*\"]\nunresolved = \"report\"\n",
        )
        .write("m.py", &(lines.join("\n") + "\n"));
        p
    });
    let reported: Vec<&str> = found
        .iter()
        .filter(|d| d["rule_code"] == "MUT206")
        .map(|d| d["qualname"].as_str().unwrap())
        .collect();
    assert_eq!(reported, vec!["peek"]);
}

/// A class with thousands of subclasses and as many functions reading its class constant on an
/// instance (`field.__dict__[keys.KEY]`): whether the constant holds on every class the instance
/// may be is decided once per class and name, not once per read. The contract allows every
/// writer but one, which is reported through the constant.
#[test]
fn class_constant_reads_on_a_class_with_many_subclasses_decide_it_once() {
    let found = check_linear(3_000, |classes| {
        let mut lines = vec![
            "from typing import ClassVar".to_owned(),
            String::new(),
            String::new(),
            "class Field:".to_owned(),
            "    def __init__(self):".to_owned(),
            "        self.public = 0".to_owned(),
            String::new(),
            String::new(),
            "class Keys:".to_owned(),
            "    KEY: ClassVar[str] = \"public\"".to_owned(),
        ];
        for i in 0..classes {
            lines.extend([
                String::new(),
                String::new(),
                format!("class Keys{i}(Keys):"),
                "    pass".to_owned(),
            ]);
        }
        for i in 0..=classes {
            let name = if i == classes {
                "write".to_owned()
            } else {
                format!("allowed{i}")
            };
            lines.extend([
                String::new(),
                String::new(),
                format!("def {name}(keys: Keys, field: Field):"),
                "    field.__dict__[keys.KEY] = 1".to_owned(),
            ]);
        }
        let p = Project::new(&format!("bounds_class_constant_reads_{classes}"));
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[[tool.heki.write-owners]]\nname = \"m\"\ntargets = [\"Field.public\"]\nallowed-writers = [\"m.allowed*\"]\n",
        )
        .write("m.py", &(lines.join("\n") + "\n"));
        p
    });
    let reported: Vec<&Value> = found
        .iter()
        .filter(|d| d["rule_code"] == "MUT201")
        .collect();
    assert_eq!(reported.len(), 1, "{found:#?}");
    assert_eq!(reported[0]["qualname"], "write");
}

/// `MUT119` selected (it reads the new containers functions return).
const MUT119_CONFIG: &str =
    "[project]\nname = \"t\"\n\n[tool.heki.lint]\nextend-select = [\"MUT119\"]\n";

/// A function returning the last of a long chain of copies of a new dict, each copy rebound on a
/// branch and read by a builtin that only inspects it, and a caller changing what it returns
/// (`MUT119`): the walk back to where the dict is made and the walk forward over its uses visit
/// each value once.
#[test]
fn a_new_dict_returned_through_a_long_chain_of_copies_is_walked_once() {
    // The largest chain whose function the IR budget still models.
    let found = check_linear(2_000, |links| {
        let mut lines = vec!["def make(flag):".to_owned(), "    d0 = {}".to_owned()];
        for i in 1..=links {
            lines.push(format!("    d{i} = d{}", i - 1));
            lines.push("    if flag:".to_owned());
            lines.push(format!("        d{i} = d{}", i - 1));
            lines.push(format!("    len(d{i})"));
        }
        lines.push(format!("    return d{links}"));
        lines.push(String::new());
        lines.push(String::new());
        lines.push("def use():".to_owned());
        lines.push("    make(True).update(a=1)".to_owned());
        let p = Project::new(&format!("bounds_fresh_return_chain_{links}"));
        p.write("pyproject.toml", MUT119_CONFIG)
            .write("m.py", &(lines.join("\n") + "\n"));
        p
    });
    let reported = found.iter().filter(|d| d["rule_code"] == "MUT119").count();
    assert_eq!(reported, 1, "{found:#?}");
}

/// A library class with a catalogued attribute, thousands of project subclasses, and as many
/// functions reading the attribute on an instance of it: whether every class the instance may be
/// takes the row is decided once per class and name, over at most `DISPATCH_CLASS_LIMIT`
/// classes, not once per read over every subclass. Past the limit the read stays untyped; on a
/// subclass with no subclasses of its own the row types it.
#[test]
fn catalogued_attribute_reads_on_a_class_with_many_subclasses_decide_it_once() {
    let found = check_linear(3_000, |classes| {
        let mut lines = vec!["from acme import Client".to_owned()];
        for i in 0..classes {
            lines.extend([
                String::new(),
                String::new(),
                format!("class Client{i}(Client):"),
                "    pass".to_owned(),
            ]);
        }
        for i in 0..=classes {
            let (name, class) = if i == classes {
                ("leaf".to_owned(), "Client0")
            } else {
                (format!("read{i}"), "Client")
            };
            lines.extend([
                String::new(),
                String::new(),
                format!("async def {name}(c: {class}) -> None:"),
                "    c.chat.completions.create(model=\"m\")".to_owned(),
            ]);
        }
        let p = Project::new(&format!("bounds_catalogued_attribute_reads_{classes}"));
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[[tool.heki.ecosystem]]\nsymbol = \"acme.Completions.create\"\neffects = [\"blocking_net\"]\n\n[[tool.heki.ecosystem]]\nsymbol = \"acme.Client.chat\"\nattribute-type = \"acme.Chat\"\n\n[[tool.heki.ecosystem]]\nsymbol = \"acme.Chat.completions\"\nattribute-type = \"acme.Completions\"\n",
        )
        .write("m.py", &(lines.join("\n") + "\n"));
        p
    });
    let reported: Vec<&Value> = found
        .iter()
        .filter(|d| d["rule_code"] == "EFF101")
        .collect();
    assert_eq!(reported.len(), 1, "{found:#?}");
    assert_eq!(reported[0]["qualname"], "leaf");
}

/// A dataclass whose field defaults to an `object()` sentinel, with thousands of subclasses,
/// each tested against the sentinel and deep-copied in functions of its own, and the base
/// deep-copied as often (`MUT118`): what a deep copy of each class gives, and which tests read the
/// sentinel on each class holding it, are decided once per class, and a report lists a few tests.
#[test]
fn deep_copies_of_a_sentinel_class_with_many_subclasses_decide_each_class_once() {
    let classes = 3_000;
    let found = check_linear(classes, |classes| {
        let mut lines = vec![
            "import copy".to_owned(),
            "from dataclasses import dataclass".to_owned(),
            String::new(),
            "MISSING = object()".to_owned(),
            String::new(),
            String::new(),
            "@dataclass".to_owned(),
            "class Spec:".to_owned(),
            "    value: object = MISSING".to_owned(),
        ];
        for i in 0..classes {
            lines.extend([
                String::new(),
                String::new(),
                format!("class Spec{i}(Spec):"),
                "    pass".to_owned(),
                String::new(),
                String::new(),
                format!("def given{i}(s: Spec{i}):"),
                "    return s.value is not MISSING".to_owned(),
                String::new(),
                String::new(),
                format!("def isolated{i}(s: Spec{i}):"),
                "    return copy.deepcopy(s)".to_owned(),
                String::new(),
                String::new(),
                format!("def isolated_base{i}(s: Spec):"),
                "    return copy.deepcopy(s)".to_owned(),
            ]);
        }
        let p = Project::new(&format!("bounds_sentinel_subclasses_{classes}"));
        p.write("m.py", &(lines.join("\n") + "\n"));
        p
    });
    let reported: Vec<&Value> = found
        .iter()
        .filter(|d| d["rule_code"] == "MUT118")
        .collect();
    assert_eq!(reported.len(), 2 * classes);
    assert!(
        reported
            .iter()
            .all(|d| d["related"].as_array().unwrap().len() == 5)
    );
}

/// A chain of thousands of classes, each holding the next in a typed attribute and each
/// deep-copied, the last holding a tested `object()` sentinel (`MUT118`): what each class reaches
/// below its attributes is joined once per class (`heki_ir::walk::Closure`), not walked again from
/// each copy, so every copy reports it in linear time.
#[test]
fn deep_copies_along_a_long_chain_of_held_classes_join_one_fact_per_class() {
    let classes = 3_000;
    let found = check_linear(classes, |classes| {
        let mut lines = vec![
            "import copy".to_owned(),
            String::new(),
            "MISSING = object()".to_owned(),
        ];
        for i in 0..classes {
            let init = if i + 1 == classes {
                "        self.mark = MISSING".to_owned()
            } else {
                "        self.next = following".to_owned()
            };
            let params = if i + 1 == classes {
                "self".to_owned()
            } else {
                format!("self, following: \"C{}\"", i + 1)
            };
            lines.extend([
                String::new(),
                String::new(),
                format!("class C{i}:"),
                format!("    def __init__({params}):"),
                init,
                String::new(),
                String::new(),
                format!("def isolated{i}(c: C{i}):"),
                "    return copy.deepcopy(c)".to_owned(),
            ]);
        }
        lines.extend([
            String::new(),
            String::new(),
            format!("def marked(c: C{}):", classes - 1),
            "    return c.mark is MISSING".to_owned(),
        ]);
        let p = Project::new(&format!("bounds_sentinel_chain_{classes}"));
        p.write("m.py", &(lines.join("\n") + "\n"));
        p
    });
    let reported = found.iter().filter(|d| d["rule_code"] == "MUT118").count();
    assert_eq!(reported, classes);
}

/// Functions binding thousands of names each to the one before, from an attribute load, and
/// comparing each with an `object()` sentinel by identity (`MUT118`'s tests): what each operand
/// copies is read from the function's copy-root table, not walked back along the chain per
/// comparison.
#[test]
fn identity_tests_of_a_long_alias_chain_read_each_copy_root_once() {
    check_linear(8_000, |names| {
        let mut lines = vec![
            "MISSING = object()".to_owned(),
            String::new(),
            String::new(),
            "class Node:".to_owned(),
            "    def __init__(self):".to_owned(),
            "        self.mark = MISSING".to_owned(),
        ];
        for f in 0..4 {
            lines.extend([
                String::new(),
                String::new(),
                format!("def scan{f}(node: Node):"),
                "    v0 = node.mark".to_owned(),
            ]);
            lines.extend((1..names).map(|i| format!("    v{i} = v{} ", i - 1)));
            lines.extend((0..names).map(|i| format!("    x{i} = v{i} is MISSING")));
            lines.push("    return node".to_owned());
        }
        let p = Project::new(&format!("bounds_alias_identity_tests_{names}"));
        p.write("m.py", &(lines.join("\n") + "\n"));
        p
    });
}

/// A class with thousands of subclasses whose `reset` a call target naming no class names, and
/// a function calling `Base.reset(obj)` as many times: the class family of each call (the
/// classes defining the method it reaches, with their subclasses) is expanded once per target
/// and defining class, not once per call. Only one call is outside the allowed callers.
#[test]
fn calls_of_a_method_with_many_subclasses_expand_its_family_once() {
    let found = check_linear(5_000, |size| {
        let mut lines = vec![
            "class Base:".to_owned(),
            "    def reset(self):".to_owned(),
            "        pass".to_owned(),
        ];
        for i in 0..size {
            lines.extend([
                String::new(),
                String::new(),
                format!("class Sub{i}(Base):"),
                "    pass".to_owned(),
            ]);
        }
        lines.extend([String::new(), String::new(), "def run(obj):".to_owned()]);
        lines.extend((0..size).map(|_| "    Base.reset(obj)".to_owned()));
        lines.extend(["", "", "def other(obj):", "    Base.reset(obj)"].map(str::to_owned));
        let p = Project::new(&format!("bounds_call_target_families_{size}"));
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT204\"]\n\n[[tool.heki.call-owners]]\nname = \"resets\"\ntargets = [\"reset\"]\nallowed-callers = [\"m.run\"]\n",
        )
        .write("m.py", &(lines.join("\n") + "\n"));
        p
    });
    assert_eq!(found.len(), 1, "{found:#?}");
    assert_eq!(found[0]["qualname"], "other");
}

/// A class whose initializer calls a thousand methods, each running one public helper that
/// writes, reads, and calls on its own `self` a thousand times, under owner contracts judging by
/// the call graph and lexically: whether the helper only runs inside the class's own
/// initialization is decided once per contract and object, not once per access.
#[test]
fn accesses_of_a_helper_only_initialization_runs_ask_its_callers_once() {
    let module = |size: usize| {
        let mut lines = vec![
            "class Model:".to_owned(),
            "    def __init__(self):".to_owned(),
            "        self.items = []".to_owned(),
            "        self.name = \"x\"".to_owned(),
        ];
        lines.extend((0..size).map(|i| format!("        self.step{i}()")));
        lines.extend(
            [
                "",
                "    def seal(self):",
                "        pass",
                "",
                "    def fill(self):",
            ]
            .map(str::to_owned),
        );
        for _ in 0..size {
            lines.push("        self.items.append(self.name)".to_owned());
            lines.push("        self.seal()".to_owned());
        }
        for i in 0..size {
            lines.extend([
                String::new(),
                format!("    def step{i}(self):"),
                "        self.fill()".to_owned(),
            ]);
        }
        lines.join("\n") + "\n"
    };
    for attribution in ["call-graph", "lexical"] {
        let contract = |section: &str, name: &str, target: &str| {
            format!(
                "[[tool.heki.{section}]]\nname = \"{name}\"\ntargets = [\"{target}\"]\nattribution = \"{attribution}\"\n\n"
            )
        };
        let config = format!(
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT201\", \"MUT203\", \"MUT204\"]\n\n{}{}{}",
            contract("write-owners", "items", "Model.items"),
            contract("read-owners", "name", "Model.name"),
            contract("call-owners", "seal", "Model.seal"),
        );
        let found = check_linear(1_000, |size| {
            let p = Project::new(&format!(
                "bounds_initialization_helper_{}_{size}",
                attribution.len()
            ));
            p.write("pyproject.toml", &config)
                .write("m.py", &module(size));
            p
        });
        assert!(found.is_empty(), "{attribution}: {found:#?}");
    }
}

/// A boundary's scope constructing a thousand classes whose initializers hand their `self` and
/// another node to a chain of a thousand helpers, half of them in each order, the last helper
/// writing its first parameter: a helper has at most two nodes in the scope's reach, one binding
/// no initializer's `self` and one binding the parameters of the first path that binds some, so
/// the chain is walked twice, not once per initializer or order. The write of the node handed
/// over stays reported.
#[test]
fn initializers_handing_self_down_a_helper_chain_reach_each_helper_at_most_twice() {
    let module = |size: usize| {
        let mut lines = vec![
            "class Node:".to_owned(),
            "    def __init__(self):".to_owned(),
            "        self.optional = False".to_owned(),
        ];
        for c in 0..size {
            let args = if c % 2 == 0 {
                "self, other"
            } else {
                "other, self"
            };
            lines.extend([
                String::new(),
                String::new(),
                format!("class C{c}(Node):"),
                "    def __init__(self, other: Node):".to_owned(),
                "        super().__init__()".to_owned(),
                format!("        _h0({args})"),
            ]);
        }
        for h in 0..size {
            lines.extend([
                String::new(),
                String::new(),
                format!("def _h{h}(a: Node, b: Node):"),
                format!("    _h{}(a, b)", h + 1),
            ]);
        }
        lines.extend([
            String::new(),
            String::new(),
            format!("def _h{size}(a: Node, b: Node):"),
            "    a.optional = True".to_owned(),
            String::new(),
            String::new(),
            "def build(other: Node):".to_owned(),
        ]);
        lines.extend((0..size).map(|c| format!("    C{c}(other)")));
        lines.join("\n") + "\n"
    };
    let found = check_linear(1_000, |size| {
        let p = Project::new(&format!("bounds_initializing_helpers_{size}"));
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF201\"]\n\n[[tool.heki.effect-boundaries]]\nname = \"build\"\nscopes = [\"m.build\"]\nforbid-writes = [\"Node.*\"]\n",
        )
        .write("m.py", &module(size));
        p
    });
    let found: Vec<(&Value, &Value)> = found
        .iter()
        .map(|d| (&d["qualname"], &d["target"]))
        .collect();
    assert_eq!(found, [(&json!("build"), &json!("build:Node.optional"))]);
}

/// A module of two thousand class statements, each class body reading the environment, calling an
/// unknown function, and reading its own namespace (`vars()`, code heki does not model), under a
/// boundary scoping the module: the module body's summary holds the facts of every class body,
/// and each class is a scope searched from the module body. Each fact is given its class once,
/// so the searches take the class's own facts, linear in the classes, never the module's.
#[test]
fn the_class_bodies_of_a_module_are_searched_from_their_own_facts() {
    let module = |size: usize| {
        let mut lines = vec!["import os".to_owned()];
        for c in 0..size {
            lines.extend([
                String::new(),
                String::new(),
                format!("class C{c}:"),
                "    MODE = os.getenv(\"MODE\")".to_owned(),
                "    made = make()".to_owned(),
                "    names = vars()".to_owned(),
            ]);
        }
        lines.join("\n") + "\n"
    };
    let found = check_linear(2_000, |size| {
        let p = Project::new(&format!("bounds_class_bodies_{size}"));
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF201\"]\n\n[[tool.heki.effect-boundaries]]\nname = \"env\"\nscopes = [\"m\"]\nforbid = [\"reads-environment\"]\nunresolved = \"report\"\n",
        )
        .write("m.py", &module(size));
        p
    });
    let classes = |target: &str| -> BTreeSet<&str> {
        (found.iter())
            .filter(|d| d["rule_code"] == "EFF201" && d["target"] == target)
            .map(|d| d["qualname"].as_str().unwrap())
            .collect()
    };
    let all: BTreeSet<String> = (0..2_000).map(|c| format!("C{c}")).collect();
    let all: BTreeSet<&str> = all.iter().map(String::as_str).collect();
    assert_eq!(classes("env:reads-environment"), all);
    assert_eq!(classes("env:unresolved-calls"), all);
}

/// Each attribute needs a walk to prove that its bindings together cover both branches.
/// The whole class body shares one budget. By the last name, `size`, the budget is spent,
/// so the cached property in the next base stays in scope for the write.
#[test]
fn class_attributes_bound_on_both_sides_of_many_branches_stay_within_one_budget() {
    let module = |names: usize| {
        let mut lines = vec![
            "import os".to_owned(),
            "from functools import cached_property".to_owned(),
            String::new(),
            "FLAG = os.environ.get(\"FLAG\") == \"1\"".to_owned(),
            String::new(),
            String::new(),
            "class Base:".to_owned(),
            "    def __init__(self, items):".to_owned(),
            "        self.items = items".to_owned(),
            String::new(),
            "    @cached_property".to_owned(),
            "    def size(self):".to_owned(),
            "        return len(self.items)".to_owned(),
            String::new(),
            String::new(),
            "class Mixin:".to_owned(),
        ];
        let named = (0..names).map(|k| format!("attr{k}"));
        for name in named.chain(["size".to_owned()]) {
            lines.extend([
                "    if FLAG:".to_owned(),
                format!("        {name} = 0"),
                "    else:".to_owned(),
                format!("        {name} = 1"),
            ]);
        }
        lines.extend([
            String::new(),
            String::new(),
            "class Thing(Mixin, Base):".to_owned(),
            "    def reset(self, items):".to_owned(),
            "        self.items = items".to_owned(),
        ]);
        lines.join("\n") + "\n"
    };
    let owner = "heki_effect::resolver::bound_on_every_path";
    let found = check_past_budgets(512, &[owner], |names| {
        let p = Project::new(&format!("bounds_class_attributes_both_sides_{names}"));
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nextend-select = [\"MUT101\"]\n",
        )
        .write("m.py", &module(names));
        p
    });
    let writes: Vec<&Value> = (found.iter())
        .filter(|d| d["rule_code"] == "MUT101")
        .map(|d| &d["qualname"])
        .collect();
    assert_eq!(writes, [&json!("Thing.reset")]);
}

/// The typed read considers every subclass. No method needs a record of the
/// many unrelated class attributes the base can bind.
#[test]
fn a_wide_base_shares_conditional_attributes_among_its_subclasses() {
    let ds = check_linear(1_000, |n| {
        let p = Project::new(&format!("bounds_wide_class_bindings_{n}"));
        let mut module = String::from("import os\n\nclass Wide:\n    if os.environ.get('FLAG'):\n");
        for i in 0..n {
            module.push_str(&format!("        attr{i} = 0\n"));
        }
        for i in 0..n {
            module.push_str(&format!("\nclass Leaf{i}(Wide):\n    pass\n"));
        }
        module.push_str("\ndef show(obj: Wide):\n    return obj.attr0\n");
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT111\"]\n",
        )
        .write("m.py", &module);
        p
    });
    assert!(ds.is_empty(), "{ds:#?}");
}

/// Each arm writes many names, including one half of a getter chain. The declaration
/// stores the two groups without comparing every name on one arm with every name on
/// the other.
#[test]
fn a_wide_mixin_can_replace_either_end_of_a_getter_chain() {
    let ds = check_linear(512, |n| {
        let p = Project::new(&format!("bounds_alternative_bindings_{n}"));
        let mut module = String::from(
            r#"import os
from functools import cached_property

class Base:
    def __init__(self, items):
        self.items = items

    @cached_property
    def size(self):
        return len(self.key)

    @property
    def key(self):
        return self.items

class Mixin:
    if os.environ.get("FLAG"):
        size = 0
"#,
        );
        for i in 0..n {
            module.push_str(&format!("        left{i} = 0\n"));
        }
        module.push_str("    else:\n        key = 'fixed'\n");
        for i in 0..n {
            module.push_str(&format!("        right{i} = 0\n"));
        }
        module.push_str("\nclass Thing(Mixin, Base):\n    def reset(self, items):\n        self.items = items\n    def show(self):\n        return self.size\n");
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nextend-select = [\"MUT101\", \"MUT111\"]\n",
        )
        .write("m.py", &module);
        p
    });
    assert!(
        !ds.iter()
            .any(|d| d["rule_code"] == "MUT101" || d["rule_code"] == "MUT111"),
        "{ds:#?}"
    );
}

/// A boundary's scopes handing a new object down a chain of a thousand public helpers, the last
/// writing its parameter, one of them handing the input down the chain too; and taking a copy
/// from a helper with a thousand returns of elements of its optional table, called without the
/// table. What the calls hand each helper is walked once along the chain, and the elements once
/// per return. The write of the input stays reported, at the call handing it over.
#[test]
fn new_objects_handed_down_a_helper_chain_are_judged_in_one_walk() {
    let module = |size: usize| {
        let mut lines = vec![
            "import copy".to_owned(),
            String::new(),
            String::new(),
            "class Node:".to_owned(),
            "    def __init__(self) -> None:".to_owned(),
            "        self.flag = False".to_owned(),
        ];
        for h in 0..size {
            lines.extend([
                String::new(),
                String::new(),
                format!("def h{h}(a: Node) -> None:"),
                format!("    h{}(a)", h + 1),
            ]);
        }
        lines.extend([
            String::new(),
            String::new(),
            format!("def h{size}(a: Node) -> None:"),
            "    a.flag = True".to_owned(),
            String::new(),
            String::new(),
            "def pick(node: Node, table: dict[int, Node] | None = None, k: int = 0) -> Node:"
                .to_owned(),
        ]);
        for r in 0..size {
            lines.extend([
                format!("    if table and k == {r}:"),
                format!("        return table[{r}]"),
            ]);
        }
        lines.extend([
            "    return copy.copy(node)".to_owned(),
            String::new(),
            String::new(),
            "def build(node: Node) -> Node:".to_owned(),
            "    copied = copy.copy(node)".to_owned(),
            "    h0(copied)".to_owned(),
            "    picked = pick(node)".to_owned(),
            "    picked.flag = True".to_owned(),
            "    return copied".to_owned(),
            String::new(),
            String::new(),
            "def mixed(node: Node) -> None:".to_owned(),
            "    h0(copy.copy(node))".to_owned(),
            "    h0(node)".to_owned(),
        ]);
        lines.join("\n") + "\n"
    };
    let found = check_linear(1_000, |size| {
        let p = Project::new(&format!("bounds_handed_new_{size}"));
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF201\"]\n\n[[tool.heki.effect-boundaries]]\nname = \"build\"\nscopes = [\"m.build\", \"m.mixed\"]\nforbid-writes = [\"Node.*\"]\n",
        )
        .write("m.py", &module(size));
        p
    });
    let found: Vec<(&Value, &Value)> = found
        .iter()
        .filter(|d| d["rule_code"] == "EFF201")
        .map(|d| (&d["qualname"], &d["target"]))
        .collect();
    assert_eq!(found, [(&json!("mixed"), &json!("build:Node.flag"))]);
}

/// A chain of forty helpers, each calling the one below twice: once with its own parameters and
/// once with a choice of its first and its last one (`h(p0 if flag else pk, ...)`), the last
/// helper writing its first parameter. The objects the write may be double at each level (two to
/// the fortieth at the top); past a few, a summary keeps them as one write on an object that may
/// be any of them. The write stays reported.
#[test]
fn objects_doubling_down_a_helper_chain_are_kept_as_one_write() {
    let levels = 40;
    let mut lines = vec![
        "class Node:".to_owned(),
        "    def __init__(self) -> None:".to_owned(),
        "        self.attr = 0".to_owned(),
        String::new(),
        String::new(),
        "def h0(p0: Node, flag: bool) -> None:".to_owned(),
        "    p0.attr = 1".to_owned(),
    ];
    for k in 1..=levels {
        let params: Vec<String> = (0..=k).map(|i| format!("p{i}")).collect();
        let rest = params[1..k]
            .iter()
            .map(|p| format!(", {p}"))
            .collect::<String>();
        lines.extend([
            String::new(),
            String::new(),
            format!(
                "def h{k}({}: Node, flag: bool) -> None:",
                params.join(": Node, ")
            ),
            format!("    h{}({}, flag)", k - 1, params[..k].join(", ")),
            format!("    h{}(p0 if flag else p{k}{rest}, flag)", k - 1),
        ]);
    }
    let args = vec!["n"; levels + 1].join(", ");
    lines.extend([
        String::new(),
        String::new(),
        "def top(n: Node, flag: bool) -> None:".to_owned(),
        format!("    h{levels}({args}, flag)"),
    ]);
    let p = Project::new("bounds_doubling_objects");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF201\"]\n\n[[tool.heki.effect-boundaries]]\nname = \"top\"\nscopes = [\"m.top\"]\nforbid-writes = [\"Node.*\"]\n",
    )
    .write("m.py", &(lines.join("\n") + "\n"));
    let found = check(&p);
    let found: Vec<(&Value, &Value)> = found
        .iter()
        .map(|d| (&d["qualname"], &d["target"]))
        .collect();
    assert_eq!(found, [(&json!("top"), &json!("top:Node.attr"))]);
}

/// Modules binding twelve thousand names, each to an attribute of the one before
/// (`a1 = a0.x`, `a2 = a1.x`, ...), about as many as a module body's IR budget models: whether
/// a binding is a string constant takes a bounded walk of copies and attribute loads, past
/// which it is none, not a walk down the whole chain.
#[test]
fn module_names_bound_along_a_long_attribute_chain_take_a_bounded_walk() {
    let found = check_linear(12_000, |links| {
        let mut lines = vec!["a0 = \"s\"".to_owned()];
        lines.extend((1..=links).map(|i| format!("a{i} = a{}.x", i - 1)));
        let source = lines.join("\n") + "\n";
        let p = Project::new(&format!("bounds_constant_attribute_chain_{links}"));
        for module in ["m0.py", "m1.py", "m2.py", "m3.py"] {
            p.write(module, &source);
        }
        p
    });
    assert!(found.is_empty(), "{found:#?}");
}

/// Six thousand test classes each defining a fixture `fx` that requests `fx`: a fixture's
/// parameter joins every fixture of its name (a test below may see any of them), which the
/// module joins once, not once per fixture, and each lookup finds a class's fixture by its key.
#[test]
fn fixtures_of_one_name_requesting_it_join_once_per_module() {
    let found = check_linear(6_000, |classes| {
        let mut lines = vec![
            "import pytest".to_owned(),
            String::new(),
            "from pkg.db import Db".to_owned(),
        ];
        for i in 0..classes {
            lines.extend([
                String::new(),
                String::new(),
                format!("class Test{i}:"),
                "    @pytest.fixture".to_owned(),
                "    def fx(self, fx) -> Db:".to_owned(),
                "        return fx".to_owned(),
                String::new(),
                "    def test_a(self, fx):".to_owned(),
                "        fx.save()".to_owned(),
            ]);
        }
        let p = Project::new(&format!("bounds_fixture_joins_{classes}"));
        p.write("pkg/__init__.py", "")
            .write("pkg/db.py", "class Db:\n    def save(self) -> None: ...\n")
            .write(
                "tests/conftest.py",
                "import pytest\n\nfrom pkg.db import Db\n\n\n@pytest.fixture\ndef fx() -> Db:\n    return Db()\n",
            )
            .write("tests/test_many.py", &(lines.join("\n") + "\n"));
        p
    });
    assert!(found.is_empty(), "{found:#?}");
}

/// A conftest storing a list in `pytest_plugins` six thousand times: the body is checked for
/// uses of the lists once, for all of them, not once per list.
#[test]
fn many_lists_stored_as_pytest_plugins_are_checked_in_one_pass() {
    let found = check_linear(6_000, |stores| {
        let source = "pytest_plugins = [\"pkg.fixtures\"]\n".repeat(stores);
        let p = Project::new(&format!("bounds_plugin_lists_{stores}"));
        p.write("tests/conftest.py", &source);
        p
    });
    assert!(found.is_empty(), "{found:#?}");
}

/// Six thousand tests requesting a fixture renamed `fx` by `name=`, in a module binding six
/// thousand names by imports: pytest registers a renamed fixture by its `name=` whatever name a
/// module binds it to, so the lookup of `fx` reads the names a module binds, once per module and
/// name, not once per test.
#[test]
fn names_a_module_binds_are_read_once_per_fixture_name() {
    let found = check_linear(6_000, |tests| {
        let mut lines = Vec::new();
        for i in 0..tests {
            lines.push(format!("from pkg.db import Db as D{i}"));
        }
        for i in 0..tests {
            lines.extend([
                String::new(),
                String::new(),
                format!("def test_{i}(fx):"),
                "    fx.save()".to_owned(),
            ]);
        }
        let p = Project::new(&format!("bounds_fixture_bindings_{tests}"));
        p.write("pkg/__init__.py", "")
            .write("pkg/db.py", "class Db:\n    def save(self) -> None: ...\n")
            .write(
                "tests/conftest.py",
                "import pytest\n\nfrom pkg.db import Db\n\n\n@pytest.fixture(name=\"fx\")\ndef _fx() -> Db:\n    return Db()\n",
            )
            .write("tests/test_many.py", &(lines.join("\n") + "\n"));
        p
    });
    assert!(found.is_empty(), "{found:#?}");
}

/// A conftest fixture `client(fx)` while a test module defines six thousand class fixtures `fx`:
/// the join of every fixture of the name a fixture parameter takes is a step per fixture of the
/// conftest's budget, past which `fx` stays open.
#[test]
fn fixtures_joined_for_a_small_module_stop_at_its_budget() {
    let found = check_past_budgets(6_000, &["fixture joins"], |classes| {
        let mut lines = vec![
            "import pytest".to_owned(),
            String::new(),
            "from pkg.db import Db".to_owned(),
        ];
        for i in 0..classes {
            lines.extend([
                String::new(),
                String::new(),
                format!("class Test{i}:"),
                "    @pytest.fixture".to_owned(),
                "    def fx(self) -> Db:".to_owned(),
                "        return Db()".to_owned(),
            ]);
        }
        let p = Project::new(&format!("bounds_fixture_joins_small_{classes}"));
        p.write("pkg/__init__.py", "")
            .write("pkg/db.py", "class Db:\n    def save(self) -> None: ...\n")
            .write(
                "tests/conftest.py",
                "import pytest\n\nfrom pkg.db import Db\n\n\n@pytest.fixture\ndef fx() -> Db:\n    return Db()\n\n\n@pytest.fixture\ndef client(fx):\n    fx.save()\n    return fx\n",
            )
            .write("tests/test_many.py", &(lines.join("\n") + "\n"));
        p
    });
    assert!(found.is_empty(), "{found:#?}");
}

/// Six hundred test modules eight directories deep, below a `conftest.py` in each directory,
/// each importing a fixture `client(fx)` of a small module defining `fx` (which they do not
/// import): the lookup from each module registering the fixture walks its conftests as steps of
/// the small module's budget, past which `fx` stays open.
#[test]
fn modules_binding_a_fixture_stop_at_the_budget_of_its_module() {
    let found = check_past_budgets(600, &["fixture binders"], |modules| {
        let p = Project::new(&format!("bounds_fixture_binders_{modules}"));
        p.write("pkg/__init__.py", "")
            .write("pkg/db.py", "class Db:\n    def save(self) -> None: ...\n")
            .write(
                "pkg/helpers.py",
                "import pytest\n\nfrom pkg.db import Db\n\n\n@pytest.fixture\ndef fx() -> Db:\n    return Db()\n\n\n@pytest.fixture\ndef client(fx):\n    fx.save()\n    return fx\n",
            );
        p.write("conftest.py", "");
        let mut dir = String::new();
        for part in ["tests", "a", "b", "c", "d", "e", "f", "g", "h"] {
            dir = format!("{dir}{part}/");
            p.write(&format!("{dir}conftest.py"), "");
        }
        for i in 0..modules {
            p.write(
                &format!("tests/a/b/c/d/e/f/g/h/test_{i}.py"),
                "from pkg.helpers import client\n\n\ndef test_one(client):\n    pass\n",
            );
        }
        p
    });
    assert!(found.is_empty(), "{found:#?}");
}

/// A test module requesting a fixture renamed `fx` by `name=` from a conftest binding six
/// thousand names: the names a module binds are read for a renamed fixture as steps of the
/// requesting module's budget, past which `fx` stays open.
#[test]
fn names_a_conftest_binds_stop_at_the_budget_of_the_test_module() {
    let found = check_past_budgets(6_000, &["fixture bindings"], |names| {
        let mut lines: Vec<String> = (0..names)
            .map(|i| format!("from pkg.db import Db as D{i}"))
            .collect();
        lines.push("from pkg.fx import _fx".to_owned());
        let p = Project::new(&format!("bounds_fixture_conftest_bindings_{names}"));
        p.write("pkg/__init__.py", "")
            .write("pkg/db.py", "class Db:\n    def save(self) -> None: ...\n")
            .write(
                "pkg/fx.py",
                "import pytest\n\nfrom pkg.db import Db\n\n\n@pytest.fixture(name=\"fx\")\ndef _fx() -> Db:\n    return Db()\n",
            )
            .write("tests/conftest.py", &(lines.join("\n") + "\n"))
            .write("tests/test_one.py", "def test_one(fx):\n    fx.save()\n");
        p
    });
    assert!(found.is_empty(), "{found:#?}");
}

/// Six thousand tests each requesting a fixture of its own name: fixtures renamed by `name=` in
/// the conftest, fixtures requesting fixtures, and fixtures of another module the conftest
/// imports, plain or renamed. Each lookup reads the module's fixtures by the requested name and
/// by function, and the names a module binds by their object once per module, never a scan of
/// the module per name. A call-owners contract on `Db.save` shows every test typed.
#[test]
fn fixtures_of_many_names_are_looked_up_by_name() {
    let fixture = |name: &str, function: &str, params: &str| {
        let renamed = if name == function {
            String::new()
        } else {
            format!("(name=\"{name}\")")
        };
        format!("\n\n@pytest.fixture{renamed}\ndef {function}({params}) -> Db:\n    return Db()\n")
    };
    let head = "import pytest\n\nfrom pkg.db import Db\n";
    for shape in ["renamed", "requesting", "imported", "imported_renamed"] {
        let found = check_linear(6_000, |n| {
            let tests = |param: &str| -> String {
                (0..n)
                    .map(|i| format!("\n\ndef test_{i}({param}{i}):\n    {param}{i}.save()\n"))
                    .collect()
            };
            let p = Project::new(&format!("bounds_fixture_names_{shape}_{n}"));
            p.write("pyproject.toml", FIXTURE_CONTRACT)
                .write("pkg/__init__.py", "")
                .write("pkg/db.py", "class Db:\n    def save(self) -> None: ...\n");
            let defined = |renamed: bool| -> String {
                let fixtures = (0..n).map(|i| {
                    let name = if renamed {
                        format!("f{i}")
                    } else {
                        format!("g{i}")
                    };
                    fixture(&name, &format!("g{i}"), "")
                });
                head.to_owned() + &fixtures.collect::<String>()
            };
            let imports: String = (0..n)
                .map(|i| format!("from pkg.fx import g{i}\n"))
                .collect();
            match shape {
                "renamed" => p
                    .write("tests/conftest.py", &defined(true))
                    .write("tests/test_many.py", &tests("f")),
                "requesting" => {
                    let fixtures = (0..n).map(|i| {
                        fixture(&format!("a{i}"), &format!("a{i}"), "")
                            + &fixture(&format!("b{i}"), &format!("b{i}"), &format!("a{i}"))
                    });
                    p.write(
                        "tests/conftest.py",
                        &(head.to_owned() + &fixtures.collect::<String>()),
                    )
                    .write("tests/test_many.py", &tests("b"))
                }
                renamed => p
                    .write("pkg/fx.py", &defined(renamed == "imported_renamed"))
                    .write("tests/conftest.py", &imports)
                    .write(
                        "tests/test_many.py",
                        &tests(if renamed == "imported" { "g" } else { "f" }),
                    ),
            };
            p
        });
        assert_eq!(found.len(), 6_000, "{shape}");
    }
}

/// A test module renaming an imported module through six thousand copies, then calling a
/// function of it through the last name six thousand times: the name each call reads is walked
/// once per value, not once per call.
#[test]
fn calls_through_a_long_chain_of_names_read_it_once() {
    let found = check_linear(6_000, |n| {
        let mut lines = vec!["import pkg.marks as m0".to_owned()];
        lines.extend((1..=n).map(|i| format!("m{i} = m{}", i - 1)));
        lines.extend((0..n).map(|i| format!("m{n}.params(\"x{i}\", [{i}])")));
        let p = Project::new(&format!("bounds_fixture_alias_chain_{n}"));
        p.write("pkg/__init__.py", "")
            .write(
                "pkg/marks.py",
                "import pytest\n\nparams = pytest.mark.parametrize\n",
            )
            .write("tests/test_chain.py", &(lines.join("\n") + "\n"));
        p
    });
    assert!(found.is_empty(), "{found:#?}");
}

/// A call-owners contract reporting each call of `Db.save` outside `pkg.db`.
const FIXTURE_CONTRACT: &str = r#"[project]
name = "t"

[tool.heki.lint]
select = ["MUT204"]

[[tool.heki.call-owners]]
name = "guarded"
targets = ["pkg.db.Db.save"]
allowed-callers = ["pkg.db.*"]
"#;

/// Seventy plugin modules whose `pytest_plugins` each name all seventy: the entries are read as
/// steps of the requesting module's budget, past which `fx` stays open.
#[test]
fn plugin_entries_stop_at_the_budget_of_the_test_module() {
    let found = check_past_budgets(70, &["fixture plugins"], |plugins| {
        let names: Vec<String> = (0..plugins).map(|i| format!("\"pkg.p{i}\"")).collect();
        let listed = format!("pytest_plugins = [{}]\n", names.join(", "));
        let p = Project::new(&format!("bounds_fixture_plugin_entries_{plugins}"));
        p.write("pkg/__init__.py", "")
            .write("pkg/db.py", "class Db:\n    def save(self) -> None: ...\n")
            .write("tests/test_one.py", "def test_one(fx):\n    fx.save()\n");
        for i in 0..plugins {
            p.write(&format!("pkg/p{i}.py"), &listed);
        }
        p
    });
    assert!(found.is_empty(), "{found:#?}");
}

/// One function making twenty thousand project calls (`Base.reset(obj, ...)` with eight
/// operands each), about as many as its IR budget models: `MUT202` maps each call instruction
/// to its call site and tests its operands' definitions, which it looks up in the function's
/// definitions once built, not by walking the function per operand.
#[test]
fn many_calls_in_one_function_look_up_their_operands_once() {
    let found = check_linear(20_000, |calls| {
        let mut lines = vec![
            "class Base:".to_owned(),
            "    def reset(self, *args):".to_owned(),
            "        pass".to_owned(),
            String::new(),
            String::new(),
            "def run(obj):".to_owned(),
        ];
        lines.extend(
            (0..calls).map(|_| "    Base.reset(obj, obj, obj, obj, obj, obj, obj, obj)".to_owned()),
        );
        let p = Project::new(&format!("bounds_many_call_operands_{calls}"));
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT202\"]\n",
        )
        .write("m.py", &(lines.join("\n") + "\n"));
        p
    });
    assert!(found.is_empty(), "{found:#?}");
}

/// A helper that types nothing making `accesses` times the access `access` of a contract
/// section `owners` on `Guarded` (`read-owners` for `obj.secret`, `call-owners` for
/// `obj.open()`, `write-owners` for `obj.secret = 1`), in strict mode, and a caller handing it
/// an instance of an unrelated class `calls` times.
fn strict_accesses(
    name: &str,
    owners: &str,
    access: &str,
    accesses: usize,
    calls: usize,
) -> Project {
    let target = if owners == "call-owners" {
        "Guarded.open"
    } else {
        "Guarded.secret"
    };
    let contract = format!(
        "[[tool.heki.{owners}]]\nname = \"guarded\"\ntargets = [\"{target}\"]\nunresolved = \"report\"\n"
    );
    let mut lines = Vec::new();
    for class in ["Guarded", "Other"] {
        lines.extend([
            format!("class {class}:"),
            "    def __init__(self):".to_owned(),
            "        self.secret = 0".to_owned(),
            String::new(),
            "    def open(self):".to_owned(),
            "        return None".to_owned(),
            String::new(),
            String::new(),
        ]);
    }
    lines.push("def peek(obj):".to_owned());
    lines.extend((0..accesses).map(|_| format!("    {access}")));
    lines.extend([
        String::new(),
        String::new(),
        "def use(o: Other):".to_owned(),
    ]);
    lines.extend((0..calls).map(|_| "    peek(o)".to_owned()));
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!(
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT205\", \"MUT206\", \"MUT207\"]\n\n{contract}"
        ),
    )
    .write("m.py", &(lines.join("\n") + "\n"));
    p
}

/// Thousands of strict reads in a helper whose caller calls it thousands of times: whether a
/// read is a finding is decided once per rule, function, object, and name, not once per read,
/// each walking the same callers.
#[test]
fn strict_reads_of_one_name_in_a_helper_walk_its_callers_once() {
    let found = check_linear(4_000, |n| {
        strict_accesses(
            &format!("bounds_strict_helper_reads_{n}"),
            "read-owners",
            "obj.secret",
            n,
            n,
        )
    });
    assert!(found.is_empty(), "{found:#?}");
}

/// The same for strict calls (`MUT207`).
#[test]
fn strict_calls_of_one_name_in_a_helper_walk_its_callers_once() {
    let found = check_linear(4_000, |n| {
        strict_accesses(
            &format!("bounds_strict_helper_calls_{n}"),
            "call-owners",
            "obj.open()",
            n,
            n,
        )
    });
    assert!(found.is_empty(), "{found:#?}");
}

/// The same for strict writes (`MUT205`).
#[test]
fn strict_writes_of_one_name_in_a_helper_walk_its_callers_once() {
    let found = check_linear(4_000, |n| {
        strict_accesses(
            &format!("bounds_strict_helper_writes_{n}"),
            "write-owners",
            "obj.secret = 1",
            n,
            n,
        )
    });
    assert!(found.is_empty(), "{found:#?}");
}

/// A value one `if` / `elif` chain of thousands of arms assigns, then tested as many times
/// (`isinstance(src, str)`): the edges the tests of the merged value keep share the function's
/// budget, past which a test is no guard and the effect it guards is kept.
#[test]
fn tests_of_a_wide_merge_keep_their_edges_within_a_budget() {
    let found = check_linear(2000, |n| {
        let mut lines = vec![
            "import io".to_owned(),
            "from urllib.request import urlopen".to_owned(),
            String::new(),
            String::new(),
            "def fetch(src, kind):".to_owned(),
            "    if kind == 0:".to_owned(),
            "        src = io.StringIO()".to_owned(),
        ];
        for i in 1..n {
            lines.push(format!("    elif kind == {i}:"));
            lines.push("        src = io.StringIO()".to_owned());
        }
        for _ in 0..n {
            lines.push("    if isinstance(src, str):".to_owned());
            lines.push("        urlopen(src).close()".to_owned());
        }
        lines.extend(
            [
                "",
                "",
                "async def load(kind):",
                "    fetch(\"https://example.com\", kind)",
            ]
            .map(str::to_owned),
        );
        let p = Project::new(&format!("bounds_wide_merge_tests_{n}"));
        p.write("m.py", &(lines.join("\n") + "\n"));
        p
    });
    let reported: Vec<&str> = found
        .iter()
        .filter(|d| common::tiered_code(d) == "EFF101 [heuristic]")
        .map(|d| d["qualname"].as_str().unwrap())
        .collect();
    assert_eq!(reported, vec!["load"], "{found:#?}");
}

/// `MUT113` selected (it reads the iterations of a method's own containers).
const MUT113_CONFIG: &str =
    "[project]\nname = \"t\"\n\n[tool.heki.lint]\nextend-select = [\"MUT113\"]\n";

/// A class with `containers` dicts, a generator kept on the instance iterating one of them
/// through `body`'s aliases, and a method changing the first.
fn kept_generator_over(containers: usize, body: &[String]) -> String {
    let mut lines = vec![
        "class Holder:".to_owned(),
        "    def __init__(self) -> None:".to_owned(),
    ];
    for i in 0..containers {
        lines.push(format!("        self.d{i}: dict[str, int] = {{}}"));
    }
    lines.push("        self._cursor = self._walk(1)".to_owned());
    lines.push(String::new());
    lines.push("    def _walk(self, n):".to_owned());
    lines.extend(body.iter().cloned());
    lines.push("            yield k".to_owned());
    lines.push(String::new());
    lines.push("    def drop(self, k: str) -> None:".to_owned());
    lines.push("        self.d0.pop(k, None)".to_owned());
    lines.join("\n") + "\n"
}

/// A project of `src` with [`MUT113_CONFIG`].
fn mut113_project(name: &str, src: &str) -> Project {
    let p = Project::new(name);
    p.write("pyproject.toml", MUT113_CONFIG).write("m.py", src);
    p
}

fn mut113_count(found: &[Value]) -> usize {
    found.iter().filter(|d| d["rule_code"] == "MUT113").count()
}

/// `MUT113` reports of `heki check` over `src`.
fn iterated_mutations(name: &str, src: &str) -> usize {
    mut113_count(&check(&mut113_project(name, src)))
}

/// `MUT113` reports of `heki check` over `src(n)`, after checking that its cost grows about
/// linearly from `src(n / SCALE)` ([`check_linear`]).
fn iterated_mutations_linear(name: &str, n: usize, src: impl Fn(usize) -> String) -> usize {
    mut113_count(&check_linear(n, |n| {
        mut113_project(&format!("{name}_{n}"), &src(n))
    }))
}

/// A loop rotating aliases of `containers` dicts (`t = a0; a0 = a1; ...; a599 = t`): the
/// containers a value may iterate reach each alias one pass after another, so finding them takes
/// a pass per alias. Past the pass limit no value iterates a container: no report.
#[test]
fn iterated_containers_past_the_pass_limit_are_unknown() {
    let rotating = |containers: usize| {
        let mut body: Vec<String> = (0..containers)
            .map(|i| format!("        a{i} = self.d{i}"))
            .collect();
        body.push("        while n:".to_owned());
        body.push("            t = a0".to_owned());
        body.extend((0..containers - 1).map(|i| format!("            a{i} = a{}", i + 1)));
        body.push(format!("            a{} = t", containers - 1));
        body.push("            n -= 1".to_owned());
        body.push("        for k in a0:".to_owned());
        kept_generator_over(containers, &body)
    };
    assert_eq!(iterated_mutations("bounds_rotation_3", &rotating(3)), 1);
    // Within the pass limit, and past it within the fact budget.
    assert_eq!(iterated_mutations("bounds_rotation_20", &rotating(20)), 1);
    assert_eq!(iterated_mutations("bounds_rotation_30", &rotating(30)), 0);
    // Past the fact budget too.
    assert_eq!(
        iterated_mutations_linear("bounds_rotation", 600, rotating),
        0
    );
}

/// A chain of `containers` merges (`if n == i: x = self.di`): the merged value after the `i`-th
/// may iterate any of `i` containers, so the facts grow with the square of the chain. Past their
/// budget (proportional to the source) no value iterates a container: no report.
#[test]
fn iterated_containers_past_their_budget_are_unknown() {
    let merging = |containers: usize| {
        let mut body = vec!["        x = self.d0".to_owned()];
        for i in 1..containers {
            body.push(format!("        if n == {i}:"));
            body.push(format!("            x = self.d{i}"));
        }
        body.push("        for k in x:".to_owned());
        kept_generator_over(containers, &body)
    };
    assert_eq!(iterated_mutations("bounds_merges_3", &merging(3)), 1);
    assert_eq!(iterated_mutations_linear("bounds_merges", 2000, merging), 0);
}

/// A loop over a private generator whose body makes `calls` calls of a method changing the
/// container it iterates: what each call runs on (the iterated call's arguments, a method of the
/// family) is looked up by its span once, not by a scan of the function's calls per call.
#[test]
fn a_loop_over_a_generator_looks_up_each_call_of_its_body_once() {
    let src = |calls: usize| {
        let mut lines = vec![
            "class Node:".to_owned(),
            "    def __init__(self) -> None:".to_owned(),
            "        self.items: dict[str, int] = {}".to_owned(),
            String::new(),
            "    def _walk(self):".to_owned(),
            "        for k in self.items:".to_owned(),
            "            yield k".to_owned(),
            String::new(),
            "    def touch(self) -> None:".to_owned(),
            "        self.items.pop(\"x\", None)".to_owned(),
            String::new(),
            String::new(),
            "def visit(n: Node):".to_owned(),
            "    for k in n._walk():".to_owned(),
        ];
        lines.extend((0..calls).map(|_| "        n.touch()".to_owned()));
        lines.join("\n") + "\n"
    };
    assert_eq!(
        iterated_mutations_linear("bounds_loop_calls", 20_000, src),
        1
    );
}

/// Loops over a container of `self` and over a private generator's result whose bodies hold
/// `branches` conditional blocks one after another: the blocks from which each loop goes on to
/// its next step are found by one walk back from its header, not by a walk from every block.
#[test]
fn a_loop_with_many_branches_finds_the_blocks_reaching_its_header_once() {
    let src = |branches: usize| {
        let body = |lines: &mut Vec<String>| {
            for _ in 0..branches {
                lines.push("            if k:".to_owned());
                lines.push("                pass".to_owned());
            }
        };
        let mut lines = vec![
            "class Table:".to_owned(),
            "    def __init__(self) -> None:".to_owned(),
            "        self.items: dict[str, int] = {}".to_owned(),
            String::new(),
            "    def _keys(self):".to_owned(),
            "        yield from self.items".to_owned(),
            String::new(),
            "    def scan(self):".to_owned(),
            "        for k in self.items:".to_owned(),
        ];
        body(&mut lines);
        lines.push(String::new());
        lines.push("    def scan_keys(self):".to_owned());
        lines.push("        for k in self._keys():".to_owned());
        body(&mut lines);
        lines.join("\n") + "\n"
    };
    assert_eq!(
        iterated_mutations_linear("bounds_loop_branches", 8_000, src),
        0
    );
}

/// A function consuming a private generator's result `consumptions` times in a row
/// (`list(node._walk())`): what it does with each call's result (handed on, iterated) is read
/// from one index of its call sites and iterations, not by a scan of the file's call sites per
/// call. Each result is consumed at once, so nothing runs while the generator is suspended.
#[test]
fn repeated_consumptions_of_a_generator_read_each_call_once() {
    let src = |consumptions: usize| {
        let mut lines = vec![
            "class Node:".to_owned(),
            "    def __init__(self) -> None:".to_owned(),
            "        self.items: dict[str, int] = {}".to_owned(),
            String::new(),
            "    def _walk(self):".to_owned(),
            "        for k in self.items:".to_owned(),
            "            yield k".to_owned(),
            String::new(),
            "    def drop(self, k: str) -> None:".to_owned(),
            "        self.items.pop(k, None)".to_owned(),
            String::new(),
            String::new(),
            "def consume(node: Node):".to_owned(),
        ];
        lines.extend((0..consumptions).map(|_| "    list(node._walk())".to_owned()));
        lines.join("\n") + "\n"
    };
    assert_eq!(
        iterated_mutations_linear("bounds_consumptions", 16_000, src),
        0
    );
}

/// A loop over `zip(node._walk(), ...)` of `results` generator calls whose body makes as many
/// calls: the loop is one fact shared by every result it steps, and what it does to them is found
/// once per instruction, not once per result.
#[test]
fn a_loop_over_many_generator_results_is_summarized_once() {
    let src = |results: usize| {
        let mut lines = vec![
            "class Node:".to_owned(),
            "    def __init__(self) -> None:".to_owned(),
            "        self.items: dict[str, int] = {}".to_owned(),
            String::new(),
            "    def _walk(self):".to_owned(),
            "        for k in self.items:".to_owned(),
            "            yield k".to_owned(),
            String::new(),
            "    def touch(self) -> None:".to_owned(),
            "        self.items.pop(\"x\", None)".to_owned(),
            String::new(),
            String::new(),
            "def visit(node: Node):".to_owned(),
            "    for row in zip(".to_owned(),
        ];
        lines.extend((0..results).map(|_| "        node._walk(),".to_owned()));
        lines.push("    ):".to_owned());
        lines.extend((0..results).map(|_| "        node.touch()".to_owned()));
        lines.join("\n") + "\n"
    };
    assert_eq!(
        iterated_mutations_linear("bounds_zipped_results", 8_000, src),
        1
    );
}

/// A loop over `zip(self.d0, ..., self.d1999)` whose body makes as many calls: the loop is one
/// fact for every container it steps, and what each call changes is read once, not once per
/// container.
#[test]
fn a_loop_over_many_self_containers_is_one_fact() {
    let src = |containers: usize| {
        let mut lines = vec![
            "class Table:".to_owned(),
            "    def __init__(self) -> None:".to_owned(),
        ];
        lines.extend((0..containers).map(|i| format!("        self.d{i}: dict[str, int] = {{}}")));
        lines.extend(
            [
                "",
                "    def touch(self) -> None:",
                "        pass",
                "",
                "    def drop(self) -> None:",
                "        self.d0.pop(\"x\", None)",
                "",
                "    def visit(self) -> None:",
            ]
            .map(str::to_owned),
        );
        let zipped: Vec<String> = (0..containers).map(|i| format!("self.d{i}")).collect();
        lines.push(format!("        for row in zip({}):", zipped.join(", ")));
        lines.extend((0..containers).map(|_| "            self.touch()".to_owned()));
        lines.push("            self.drop()".to_owned());
        lines.join("\n") + "\n"
    };
    assert_eq!(
        iterated_mutations_linear("bounds_zipped_containers", 2_000, src),
        1
    );
}

/// One `zip` of `containers` dicts of `self` stepped by as many `yield from`s in a private
/// generator, and a method changing the first dict while the generator is suspended: each
/// `yield from` steps every container, so past ten of them the iterations' facts pass their
/// budget and the generator has none. Ten give ten reports, two thousand none.
#[test]
fn iterations_past_the_fact_budget_are_unknown() {
    let zipped = |containers: usize| {
        let mut lines = vec![
            "class Table:".to_owned(),
            "    def __init__(self) -> None:".to_owned(),
        ];
        lines.extend((0..containers).map(|i| format!("        self.d{i}: dict[str, int] = {{}}")));
        lines.extend(
            [
                "",
                "    def drop(self) -> None:",
                "        self.d0.pop(\"x\", None)",
                "",
                "    def pump(self) -> None:",
                "        g = self._rows()",
                "        next(g)",
                "        self.drop()",
                "        next(g)",
                "",
                "    def _rows(self):",
            ]
            .map(str::to_owned),
        );
        let attrs: Vec<String> = (0..containers).map(|i| format!("self.d{i}")).collect();
        lines.push(format!("        z = zip({})", attrs.join(", ")));
        lines.extend((0..containers).map(|_| "        yield from z".to_owned()));
        lines.join("\n") + "\n"
    };
    assert_eq!(
        iterated_mutations("bounds_iteration_facts_few", &zipped(10)),
        10
    );
    assert_eq!(
        iterated_mutations_linear("bounds_iteration_facts", 2_000, zipped),
        0
    );
}

/// A private generator handed on through five thousand private wrappers, each returning the one
/// before's result (`def _w1(self): return self._w0()`), and a loop over the last one's result
/// calling a method that changes the generator's container: the walk from the generator to the
/// loop keeps its own stack, one entry per wrapper, instead of a native frame per wrapper.
#[test]
fn a_long_chain_of_wrappers_handing_on_a_generator_is_walked_on_its_own_stack() {
    let src = |wrappers: usize| {
        let mut lines = vec![
            "class Box:".to_owned(),
            "    def __init__(self) -> None:".to_owned(),
            "        self.items: dict[str, int] = {}".to_owned(),
            String::new(),
            "    def _w0(self):".to_owned(),
            "        yield from self.items".to_owned(),
        ];
        for i in 1..=wrappers {
            lines.push(String::new());
            lines.push(format!("    def _w{i}(self):"));
            lines.push(format!("        return self._w{}()", i - 1));
        }
        lines.extend(
            [
                "",
                "    def _drop(self, k: str) -> None:",
                "        self.items.pop(k, None)",
                "",
                "    def drain(self) -> None:",
            ]
            .map(str::to_owned),
        );
        lines.push(format!("        for k in self._w{wrappers}():"));
        lines.push("            self._drop(k)".to_owned());
        lines.join("\n") + "\n"
    };
    assert_eq!(
        iterated_mutations_linear("bounds_wrapper_chain", 5_000, src),
        1
    );
}

/// An edit through the language server changing every method of a class of five thousand
/// methods (and adding a blocking call to an `async def`, whose `EFF101` report shows the edit
/// was checked): which class families read the changed methods' summaries is decided once per
/// class, not by reading the class's methods again for each changed method.
#[test]
fn an_edit_changing_thousands_of_methods_reads_each_class_once() {
    let module = |methods: usize, changed: bool| {
        let mut lines = vec![
            "import time".to_owned(),
            String::new(),
            String::new(),
            "class Table:".to_owned(),
            "    def __init__(self) -> None:".to_owned(),
            "        self.rows: dict[str, int] = {}".to_owned(),
        ];
        for i in 0..methods {
            lines.push(String::new());
            lines.push(format!("    def m{i}(self) -> None:"));
            lines.push(if changed {
                format!("        self.rows[\"k{i}\"] = {i}")
            } else {
                format!("        print({i})")
            });
        }
        if changed {
            lines.extend(
                ["", "", "async def pause() -> None:", "    time.sleep(1)"].map(str::to_owned),
            );
        }
        lines.join("\n") + "\n"
    };
    let methods = 5_000;
    // The walks the server runs on the edited module, counted through `heki check`.
    check_linear(methods, |methods| {
        let p = Project::new(&format!("bounds_family_edit_steps_{methods}"));
        p.write("pkg/__init__.py", "")
            .write("pkg/table.py", &module(methods, true));
        p
    });
    let p = Project::new("bounds_family_edit");
    p.write("pkg/__init__.py", "")
        .write("pkg/table.py", &module(methods, false));
    let table = uri(&p.dir.join("pkg/table.py"));
    let mut lsp = Lsp::start(&p.dir, &["server", "--stdio"]);
    lsp.request(
        "initialize",
        json!({"processId": null, "rootUri": uri(&p.dir), "capabilities": {}}),
    );
    lsp.notify("initialized", json!({}));
    lsp.ready();
    lsp.open(&table, &module(methods, false));
    lsp.diagnostics(&table, <[Value]>::is_empty);
    let changed = module(methods, true);
    lsp.change(&table, 2, &changed);
    p.write("pkg/table.py", &changed);
    lsp.notify(
        "textDocument/didSave",
        json!({"textDocument": {"uri": table}, "text": changed}),
    );
    let diags = lsp.diagnostics(&table, |d| !d.is_empty());
    assert_eq!(codes(&diags), vec!["EFF101"]);
    lsp.settle();
    lsp.stop(true);
}

/// The lines of the `MUT113` diagnostics among `found`.
fn mut113_lines(found: &[Value]) -> Vec<u64> {
    found
        .iter()
        .filter(|d| d["rule_code"] == "MUT113")
        .map(|d| d["line"].as_u64().unwrap())
        .collect()
}

/// Methods that each change a typed dict of `self` thousands of times (`self.rows[str(i)] =
/// i`), the first after binding a new dict, called in a loop over it: the stores of new objects
/// before a change, and the blocks they dominate, are gathered once per function.
#[test]
fn many_changes_of_a_container_of_self_decide_their_rebinding_once() {
    let methods = 3;
    // The module and the lines of its calls.
    let module = |writes: usize| {
        let mut lines = vec![
            "class Table:".to_owned(),
            "    def __init__(self) -> None:".to_owned(),
            "        self.rows: dict[str, int] = {}".to_owned(),
        ];
        for m in 0..methods {
            lines.push(String::new());
            lines.push(format!("    def fill{m}(self) -> None:"));
            if m == 0 {
                lines.push("        self.rows = {}".to_owned());
            }
            for i in 0..writes {
                lines.push(format!("        self.rows[str({i})] = {i}"));
            }
        }
        lines.push(String::new());
        lines.push("    def refresh(self) -> None:".to_owned());
        lines.push("        for key in self.rows:".to_owned());
        let mut calls = Vec::new();
        for m in 0..methods {
            lines.push(format!("            self.fill{m}()"));
            calls.push(lines.len() as u64);
        }
        (lines.join("\n") + "\n", calls)
    };
    let writes = 8_000;
    let found = check_linear(writes, |writes| {
        mut113_project(
            &format!("bounds_self_container_changes_{writes}"),
            &module(writes).0,
        )
    });
    assert_eq!(mut113_lines(&found), module(writes).1[1..]);
}

/// A method storing under a key of a typed dict of `self` after each of hundreds of tests that
/// the key is there (`if key in self.rows: self.rows[key] = value`), called in a loop over it:
/// the sides of the tests are found once per function, and whether one dominates a store by
/// the dominator tree.
#[test]
fn many_key_tests_of_a_container_of_self_find_their_sides_once() {
    let module = |tests: usize| {
        let mut lines = vec![
            "class Table:".to_owned(),
            "    def __init__(self) -> None:".to_owned(),
            "        self.rows: dict[str, int] = {}".to_owned(),
            String::new(),
            "    def update(self, key: str, value: int) -> None:".to_owned(),
        ];
        for _ in 0..tests {
            lines.push("        if key in self.rows:".to_owned());
            lines.push("            self.rows[key] = value".to_owned());
        }
        lines.extend(
            [
                "",
                "    def insert(self, key: str, value: int) -> None:",
                "        self.rows[key] = value",
                "",
                "    def refresh(self) -> None:",
                "        for key in self.rows:",
                "            self.update(key, 1)",
                "            self.insert(key, 1)",
            ]
            .map(str::to_owned),
        );
        lines
    };
    let tests = 600;
    let found = check_linear(tests, |tests| {
        mut113_project(
            &format!("bounds_self_container_key_tests_{tests}"),
            &(module(tests).join("\n") + "\n"),
        )
    });
    assert_eq!(mut113_lines(&found), vec![module(tests).len() as u64]);
}

/// A module binding thousands of names, each to the one before (`a1 = a0`, `a2 = a1`, ...):
/// every alias is resolved once, and the last still names `object.__setattr__`.
#[test]
fn a_long_chain_of_module_aliases_resolves_each_once() {
    let diags = check_linear(5_000, |names| {
        let mut lines = vec!["a0 = object.__setattr__".to_owned()];
        lines.extend((1..names).map(|i| format!("a{i} = a{}", i - 1)));
        lines.extend(
            [
                "",
                "",
                "class Node:",
                "    def __init__(self) -> None:",
                "        self.kind = \"\"",
                "",
                "",
                "def mark(node: Node) -> None:",
            ]
            .map(str::to_owned),
        );
        lines.push(format!("    a{}(node, \"kind\", \"x\")", names - 1));
        let p = Project::new(&format!("bounds_module_alias_chain_{names}"));
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT201\"]\n\n[[tool.heki.write-owners]]\nname = \"kinds\"\ntargets = [\"Node.kind\"]\nallowed-writers = [\"Node.*\"]\n",
        )
        .write("m.py", &(lines.join("\n") + "\n"));
        p
    });
    assert_eq!(diags.len(), 1, "{diags:#?}");
    assert_eq!(diags[0]["qualname"], "mark");
}

/// A method returning one of thousands of copies of `self.items` behind as many tests: the
/// value each copy copies is found once, not once per return.
#[test]
fn returns_of_a_long_copy_chain_find_its_root_once() {
    let diags = check_linear(3_000, |copies| {
        let mut lines = vec![
            "class Node:".to_owned(),
            "    def __init__(self) -> None:".to_owned(),
            "        self.items: list[int] = []".to_owned(),
            String::new(),
            "    def members(self, flags: list[bool]) -> list[int]:".to_owned(),
            "        c0 = self.items".to_owned(),
        ];
        for i in 1..copies {
            lines.push(format!("        c{i} = c{}", i - 1));
            lines.push(format!("        if flags[{i}]:"));
            lines.push(format!("            return c{i}"));
        }
        lines.push(format!("        return c{}", copies - 1));
        lines.extend(
            [
                "",
                "",
                "def grow(node: Node) -> None:",
                "    node.members([]).append(1)",
            ]
            .map(str::to_owned),
        );
        let p = Project::new(&format!("bounds_getter_copy_chain_{copies}"));
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT201\"]\n\n[[tool.heki.write-owners]]\nname = \"items\"\ntargets = [\"Node.items\"]\nallowed-writers = [\"Node.*\"]\n",
        )
        .write("m.py", &(lines.join("\n") + "\n"));
        p
    });
    assert_eq!(diags.len(), 1, "{diags:#?}");
    assert_eq!(diags[0]["qualname"], "grow");
}

/// `classes` classes with a private method, and `functions` functions calling the methods of
/// instances of them `calls` times each.
fn many_calls(classes: usize, functions: usize, calls: usize) -> (String, String) {
    let mut model = Vec::new();
    for c in 0..classes {
        model.extend([
            format!("class C{c}:"),
            "    def _m(self) -> int:".to_owned(),
            "        return 0".to_owned(),
            String::new(),
            String::new(),
        ]);
    }
    let names: Vec<String> = (0..classes).map(|c| format!("C{c}")).collect();
    let params: Vec<String> = (0..classes).map(|c| format!("c{c}: C{c}")).collect();
    let mut usage = vec![
        format!("from pkg.m import {}", names.join(", ")),
        String::new(),
        String::new(),
    ];
    for f in 0..functions {
        usage.push(format!("def f{f}({}) -> None:", params.join(", ")));
        usage.extend((0..calls).map(|k| format!("    c{}._m()", k % classes)));
        usage.extend([String::new(), String::new()]);
    }
    (model.join("\n"), usage.join("\n") + "\n")
}

/// The targets a call matches are looked up from the callee's names, once per call for all
/// `call-owners` contracts: thousands of targets of one module (`pkg.m.X0._*`), in one contract
/// or in as many contracts, cost no more per call than one. Trying
/// each target costs the calls times the targets, so both grow with the shape.
#[test]
fn call_targets_are_looked_up_not_tried_one_by_one() {
    // `count` targets in the module `module`, and `C0`'s methods: in one contract (`one`), or in
    // as many.
    let contracts = |count: usize, module: &str, one: bool| {
        let targets: Vec<String> = (0..count)
            .map(|i| format!("\"{module}X{i}._*\""))
            .chain(std::iter::once(format!("\"{module}C0._*\"")))
            .collect();
        if one {
            return format!(
                "[[tool.heki.call-owners]]\nname = \"many\"\ntargets = [{}]\nforbidden-callers = [\"pkg.use.f0\"]\n",
                targets.join(", ")
            );
        }
        targets
            .iter()
            .enumerate()
            .map(|(i, t)| {
                format!("[[tool.heki.call-owners]]\nname = \"c{i}\"\ntargets = [{t}]\nforbidden-callers = [\"pkg.use.f0\"]\n\n")
            })
            .collect()
    };
    let module = "pkg.m.";
    {
        for one in [true, false] {
            let name = format!("dotted_{}", if one { "one" } else { "many" });
            // 2,000 targets and 100 functions of 100 calls at the full size.
            let diags = check_linear(2_000, |targets| {
                let (model, usage) = many_calls(10, targets / 20, 100);
                let p = Project::new(&format!("bounds_call_targets_{name}_{targets}"));
                p.write(
                    "pyproject.toml",
                    &format!(
                        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT204\"]\n\n{}",
                        contracts(targets, module, one)
                    ),
                )
                .write("pkg/__init__.py", "")
                .write("pkg/m.py", &model)
                .write("pkg/use.py", &usage);
                p
            });
            // Only the forbidden caller's ten calls of `C0._m` are reported.
            assert_eq!(diags.len(), 10, "{name}: {diags:#?}");
            assert!(diags.iter().all(|d| d["qualname"] == "f0"), "{name}");
        }
    }
}

/// A `call-owners` contract whose targets name `targets` functions of `pkg.m`, the first
/// `defined` of which exist.
fn function_targets(targets: usize, defined: usize) -> Project {
    let texts: Vec<String> = (0..targets).map(|i| format!("\"pkg.m.f{i}\"")).collect();
    let model: Vec<String> = (0..defined)
        .map(|i| format!("def f{i}():\n    return {i}\n\n"))
        .collect();
    let p = Project::new(&format!("bounds_function_targets_{targets}"));
    p.write(
        "pyproject.toml",
        &format!(
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT204\"]\n\n[[tool.heki.call-owners]]\nname = \"marks\"\ntargets = [{}]\nforbidden-callers = [\"pkg.use.u0\"]\n",
            texts.join(", ")
        ),
    )
    .write("pkg/__init__.py", "")
    .write("pkg/m.py", &model.join("\n"))
    .write("pkg/use.py", "def u0():\n    return 0\n");
    p
}

/// `model.py`: a protocol `Step` whose `run` takes `x`, `a`, `b` and `rest`, and eight
/// implementations, four taking what it takes (`Fits*`) and four needing another argument, `y`
/// (`Wide*`), which write `CURRENT.required`.
fn steps_model(rest: &str) -> String {
    let mut model = vec![
        "from typing import Protocol".to_owned(),
        String::new(),
        String::new(),
        "class Field:".to_owned(),
        "    def __init__(self) -> None:".to_owned(),
        "        self.required = False".to_owned(),
        String::new(),
        String::new(),
        "CURRENT = Field()".to_owned(),
        String::new(),
        String::new(),
        "class Step(Protocol):".to_owned(),
        format!("    def run(self, x, a=0, b=0{rest}) -> None: ..."),
    ];
    for i in 0..4 {
        model.extend([
            String::new(),
            String::new(),
            format!("class Fits{i}:"),
            format!("    def run(self, x, a=0, b=0{rest}) -> None:"),
            "        pass".to_owned(),
            String::new(),
            String::new(),
            format!("class Wide{i}:"),
            format!("    def run(self, x, y, a=0, b=0{rest}) -> None:"),
            "        CURRENT.required = True".to_owned(),
        ]);
    }
    model.join("\n") + "\n"
}

/// The project `name` of [`steps_model`] (with `rest`) and `calls.py` of `lines`, under a
/// boundary forbidding the write of `Field.required` in `calls`.
fn steps_project(name: &str, rest: &str, lines: &[String]) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF201\"]\n\n[[tool.heki.effect-boundaries]]\nname = \"no-required\"\nscopes = [\"calls\"]\nforbid-writes = [\"Field.required\"]\n",
    )
    .write("model.py", &steps_model(rest))
    .write("calls.py", &(lines.join("\n") + "\n"));
    p
}

/// A call through a protocol of eight implementations binds its arguments to the parameters of
/// each to drop those it cannot take (`Extractor::callable_targets`), once besides the call's
/// own binding of each: thousands of functions, each making four such calls that unpack a
/// mapping display, take work linear in the calls. The four implementations needing another
/// argument, which write the field the boundary forbids, run nowhere.
#[test]
fn the_candidates_a_call_cannot_take_are_dropped_in_the_work_of_its_arguments() {
    let found = check_linear(2_000, |functions| {
        let mut calls = vec!["from model import Step".to_owned()];
        for f in 0..functions {
            calls.extend([
                String::new(),
                String::new(),
                format!("def call{f}(step: Step, x):"),
            ]);
            calls.extend((0..4).map(|_| "    step.run(x, **{\"a\": 1, \"b\": 2})".to_owned()));
        }
        steps_project(&format!("bounds_call_candidates_{functions}"), "", &calls)
    });
    assert!(found.is_empty(), "{found:#?}");
}

/// A long chain of mappings, each merging the one before it (`f2 = {**f1, "a": 1}`) or a phi
/// of it and a display merging it (`f3 = f2 if flag else {**f2}`), each unpacked into a call
/// through [`steps_model`]'s protocol: the ways of each mapping are decided once and kept, so
/// the walk from each stops at the one before it instead of walking the chain again. No mapping
/// holds `y`, so the implementations needing it run nowhere.
#[test]
fn a_long_chain_of_merged_mappings_is_decided_once_per_link() {
    let found = check_linear(2000, |links| {
        let mut lines = vec![
            "from model import Step".to_owned(),
            String::new(),
            String::new(),
            "def chain(step: Step, x, flag):".to_owned(),
            "    f0 = {\"a\": 1}".to_owned(),
        ];
        for i in 0..links {
            lines.push(match i % 2 {
                0 => format!("    f{} = {{**f{i}, \"a\": 2}}", i + 1),
                _ => format!("    f{} = f{i} if flag else {{**f{i}}}", i + 1),
            });
            lines.push(format!("    step.run(x, **f{})", i + 1));
        }
        steps_project(&format!("bounds_merged_mappings_{links}"), "", &lines)
    });
    assert!(found.is_empty(), "{found:#?}");
}

/// One dict display copied along a long chain of assignments, each copy unpacked with `**` into
/// a call through [`steps_model`]'s protocol: whether anything changes the display is decided
/// once for the display, not once per call (which spends the function's budget, past which the
/// calls pass what heki cannot tell and keep every implementation).
#[test]
fn calls_unpacking_copies_of_one_display_decide_it_once() {
    let found = check_linear(2000, |copies| {
        let mut lines = vec![
            "from model import Step".to_owned(),
            String::new(),
            String::new(),
            "def unpack(step: Step, x):".to_owned(),
            "    f0 = {\"a\": 1}".to_owned(),
        ];
        for i in 1..=copies {
            lines.push(format!("    f{i} = f{}", i - 1));
        }
        for i in 0..=copies {
            lines.push(format!("    step.run(x, **f{i})"));
        }
        steps_project(
            &format!("bounds_unpacked_display_copies_{copies}"),
            "",
            &lines,
        )
    });
    assert!(found.is_empty(), "{found:#?}");
}

/// A dict display of `width` entries unpacked with `**` by `calls` calls through
/// [`steps_model`]'s protocol, whose `run` takes any other keyword.
fn wide_display_unpacked(width: usize, calls: usize) -> Project {
    let entries: Vec<String> = (0..width)
        .map(|i| format!("\"k{i}\": {i}"))
        .chain(["\"a\": 1".to_owned()])
        .collect();
    let mut lines = vec![
        "from model import Step".to_owned(),
        String::new(),
        String::new(),
        "def unpack(step: Step, x):".to_owned(),
        format!("    flags = {{{}}}", entries.join(", ")),
    ];
    lines.extend((0..calls).map(|_| "    step.run(x, **flags)".to_owned()));
    steps_project(
        &format!("bounds_wide_display_{width}_{calls}"),
        ", **options",
        &lines,
    )
}

/// Each call binds every entry of the display it unpacks, which the source writes once: the
/// entries are taken from the function's budget, so a display as wide as the calls are many
/// costs work linear in the function (not width times calls), past which a call passes nothing
/// the display holds. No display holds `y`, so the implementations needing it run nowhere,
/// whether the display is narrow or wide.
#[test]
fn a_wide_display_unpacked_by_many_calls_is_bound_within_the_budget() {
    let narrow = check(&wide_display_unpacked(40, 40));
    assert!(narrow.is_empty(), "{narrow:#?}");
    let wide = check_past_budgets(8000, &["summary::walks"], |n| wide_display_unpacked(n, n));
    assert!(wide.is_empty(), "{wide:#?}");
}

/// The names offered for a contract entry that matches nothing are found among the names one
/// part away from it, under one budget for the run that grows with the project's functions and
/// classes, not with the entries: each of a thousand functions of a module is one part away from
/// every entry naming a function of that module that does not exist, and eleven thousand such
/// entries get names for as many entries as five hundred do, the first ones. Every entry is still
/// reported.
#[test]
fn names_like_entries_that_match_nothing_are_found_under_a_budget() {
    let named = |lists: usize| {
        let p = function_targets(lists, 1_000);
        let (code, stdout, stderr) = p.heki(&["check", "."]);
        assert!(matches!(code, 0 | 1), "{stdout}{stderr}");
        let offers: Vec<bool> = (stderr.lines())
            .filter(|l| l.starts_with("error: `targets` entry"))
            .map(|l| l.ends_with(" exist") || l.ends_with(" exists"))
            .collect();
        assert_eq!(offers.len(), lists - 1_000, "{stderr}");
        let named = offers.iter().take_while(|&&offered| offered).count();
        assert!(offers[named..].iter().all(|&offered| !offered), "{stderr}");
        named
    };
    let few = named(1_500);
    assert!((1..500).contains(&few), "{few}");
    assert_eq!(named(12_000), few);
}

/// Thousands of references to a `call-owners` target, each a rebinding of one name that a long
/// chain of phis carries to one use, `last` (with `references`): which values reach a use taking
/// them is found in one walk of the function, not once per reference (a function twice as long
/// passes the IR's size budget).
fn reference_phi_chain(name: &str, rebindings: usize, references: &str, last: &str) -> Project {
    let mut lines = vec![
        "def decide():".to_owned(),
        "    return 1".to_owned(),
        String::new(),
        String::new(),
        "def pick(flags):".to_owned(),
        "    chosen = None".to_owned(),
    ];
    for i in 0..rebindings {
        lines.push(format!("    if flags[{i}]:"));
        lines.push("        chosen = decide".to_owned());
    }
    lines.push(last.to_owned());
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!("[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT204\"]\n\n[[tool.heki.call-owners]]\nname = \"home\"\ntargets = [\"m.decide\"]\nallowed-callers = [\"m.decide\"]\nreferences = \"{references}\"\n"),
    )
    .write("m.py", &(lines.join("\n") + "\n"));
    p
}

#[test]
fn references_carried_by_a_long_phi_chain_are_found_in_one_walk() {
    for (references, last, verb) in [
        ("calls", "    return chosen", "hands on"),
        ("all", "    return chosen.__name__", "reads"),
    ] {
        let found = check_linear(2000, |rebindings| {
            reference_phi_chain(
                &format!("bounds_reference_phi_chain_{references}_{rebindings}"),
                rebindings,
                references,
                last,
            )
        });
        let taken = found
            .iter()
            .filter(|d| {
                d["rule_code"] == "MUT204"
                    && d["qualname"] == "pick"
                    && d["message"].as_str().is_some_and(|m| m.contains(verb))
            })
            .count();
        assert_eq!(taken, 2000, "{references}");
    }
}

/// Thousands of `raise` statements in one function, each constructing a `call-owners` target by
/// raising it or naming it as the cause (with `references = "all"`): each statement and each
/// cause finds the classes it constructs in one lookup, not by scanning every other `raise`.
#[test]
fn raised_classes_are_looked_up_once_per_statement() {
    let found = check_linear(2000, |raises| {
        let mut lines = vec![
            "class Failed(Exception):".to_owned(),
            "    pass".to_owned(),
            String::new(),
            String::new(),
            "def check(flags, items):".to_owned(),
        ];
        for i in 0..raises {
            lines.push(format!("    if flags[{i}]:"));
            lines.push(if i % 2 == 0 {
                "        raise Failed".to_owned()
            } else {
                format!("        raise ValueError(items[{i}]) from Failed")
            });
        }
        let p = Project::new(&format!("bounds_raised_classes_{raises}"));
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT204\"]\n\n\
             [[tool.heki.call-owners]]\nname = \"failures\"\ntargets = [\"m.Failed\"]\n\
             allowed-callers = [\"m.Failed\"]\nreferences = \"all\"\n",
        )
        .write("m.py", &(lines.join("\n") + "\n"));
        p
    });
    let messages: Vec<&str> = (found.iter())
        .filter(|d| d["rule_code"] == "MUT204")
        .filter_map(|d| d["message"].as_str())
        .collect();
    assert_eq!(messages.len(), 2000, "{messages:#?}");
    assert!(
        messages.iter().all(|m| m.contains("constructs")),
        "{messages:#?}"
    );
}

/// A method with many branches, each writing a new attribute of `self` and raising, then
/// calling a helper changing a list: the effects around the raises are placed with one closure
/// over the blocks each way, in steps linear in the method. A side names eight attributes of
/// `self` and is open past them. Past 64 project calls every side counts every call: the calls
/// after the one raise of `first` count before it too.
#[test]
fn effects_around_raises_take_steps_linear_in_the_function() {
    let shape = |n: usize| {
        let mut lines = vec![
            "class Bad(Exception):".to_owned(),
            "    pass".to_owned(),
            String::new(),
            String::new(),
            "def helper(xs):".to_owned(),
            "    xs.append(1)".to_owned(),
            String::new(),
            String::new(),
            "def first(flag, ys, zs):".to_owned(),
            "    if flag:".to_owned(),
            "        raise Bad".to_owned(),
        ];
        lines.extend((0..64).map(|_| "    helper(ys)".to_owned()));
        lines.extend([
            "    helper(zs)".to_owned(),
            String::new(),
            String::new(),
            "class C:".to_owned(),
            "    def run(self, flags, ys):".to_owned(),
        ]);
        for i in 0..n {
            lines.push(format!("        if flags[{i}]:"));
            lines.push(format!("            self.a{i} = 1"));
            lines.push("            raise Bad".to_owned());
            lines.push("        helper(ys)".to_owned());
        }
        let p = Project::new(&format!("bounds_raise_effects_{n}"));
        p.write("m.py", &(lines.join("\n") + "\n"));
        p
    };
    let run = past_budgets(2_000, &[], shape, |p| inspect_counted(p, "m.C.run"));
    let bad = &run["raises"]["classes"][0];
    assert_eq!(bad["class"], json!("m.Bad"), "{run:#}");
    assert_eq!(bad["before"]["params"], json!(["self", "ys"]));
    assert_eq!(bad["before"]["self_attrs"].as_array().unwrap().len(), 8);
    assert_eq!(bad["before"]["open"], json!(true));
    let (first, _) = inspect_counted(&shape(1), "m.first");
    let bad = &first["raises"]["classes"][0];
    assert_eq!(bad["before"]["params"], json!(["ys", "zs"]), "{first:#}");
    assert_eq!(bad["after"]["params"], json!(["ys", "zs"]));
}

/// Puts after each of many branches that may build a new unbounded queue: the queue of each put
/// is a phi of the previous one and a new queue, back to a bounded one.
fn queue_rebindings(steps: usize) -> String {
    let mut lines = vec![
        "import queue".to_owned(),
        String::new(),
        String::new(),
        "async def fill(flags, item):".to_owned(),
        "    q = queue.Queue(maxsize=1)".to_owned(),
    ];
    for i in 0..steps {
        lines.push(format!("    if flags[{i}]:"));
        lines.push("        q = queue.Queue()".to_owned());
        lines.push("    q.put(item)".to_owned());
    }
    lines.join("\n") + "\n"
}

/// The capacity of a function's value is walked once: each put reads what the walks of the
/// puts before it found instead of walking every rebinding again.
#[test]
fn puts_after_many_rebindings_of_a_queue_walk_each_value_once() {
    let found = check_linear(1200, |steps| {
        let p = Project::new(&format!("bounds_queue_rebindings_{steps}"));
        p.write("m.py", &queue_rebindings(steps));
        p
    });
    assert!(
        found
            .iter()
            .any(|d| common::tiered_code(d) == "EFF101 [heuristic]" && d["qualname"] == "fill"),
        "{found:#?}"
    );
}

/// A chain of helpers each handing its queue parameter to the next, named so that their order
/// is the opposite of the calls': the parameter of each takes what the one calling it binds.
fn queue_forwarding_chain(helpers: usize) -> String {
    let mut lines = vec![
        "import queue".to_owned(),
        String::new(),
        String::new(),
        "def f0(q: queue.Queue) -> None:".to_owned(),
        "    q.put(1)".to_owned(),
    ];
    for i in 1..helpers {
        lines.push(String::new());
        lines.push(String::new());
        lines.push(format!("def f{i}(q: queue.Queue) -> None:"));
        lines.push(format!("    f{}(q)", i - 1));
    }
    lines.extend([
        String::new(),
        String::new(),
        "async def entry() -> None:".to_owned(),
        format!("    f{}(queue.Queue(1))", helpers - 1),
    ]);
    lines.join("\n") + "\n"
}

/// The capacities of parameters are a worklist over what each depends on: a change of one
/// re-reads only the parameters it is passed to, whatever order they are in.
#[test]
fn queue_parameters_along_a_reversed_chain_of_helpers_resolve_in_linear_time() {
    let found = check_linear(6000, |helpers| {
        let p = Project::new(&format!("bounds_queue_forwarding_{helpers}"));
        p.write("m.py", &queue_forwarding_chain(helpers));
        p
    });
    assert!(
        found
            .iter()
            .any(|d| common::tiered_code(d) == "EFF101 [heuristic]" && d["qualname"] == "entry"),
        "{found:#?}"
    );
}

/// A chain of helpers each handing the function it is handed on to the next, the last calling it
/// on every path that returns.
fn hand_on_chain(helpers: usize) -> String {
    let mut lines = vec![
        "import time".to_owned(),
        String::new(),
        String::new(),
        "def fetch() -> None:".to_owned(),
        "    time.sleep(1)".to_owned(),
        String::new(),
        String::new(),
        "def f0(fn, enabled: bool):".to_owned(),
        "    if enabled:".to_owned(),
        "        fn()".to_owned(),
        "    return fn()".to_owned(),
    ];
    for i in 1..helpers {
        lines.push(String::new());
        lines.push(String::new());
        lines.push(format!("def f{i}(fn, enabled: bool):"));
        lines.push(format!("    return f{}(fn, enabled)", i - 1));
    }
    lines.extend([
        String::new(),
        String::new(),
        "async def entry() -> None:".to_owned(),
        format!("    f{}(fetch, True)", helpers - 1),
    ]);
    lines.join("\n") + "\n"
}

/// Each helper of a hand-on chain reads only the facts of the one it calls of the parameter it
/// binds: the facts reach the top of a long chain in linear time, and the handed function runs on
/// every path there.
#[test]
fn facts_of_calls_of_a_parameter_down_a_long_hand_on_chain_take_linear_steps() {
    let found = check_linear(6000, |helpers| {
        let p = Project::new(&format!("bounds_hand_on_chain_{helpers}"));
        p.write("m.py", &hand_on_chain(helpers));
        p
    });
    assert!(
        found
            .iter()
            .any(|d| common::tiered_code(d) == "EFF101" && d["qualname"] == "entry"),
        "{found:#?}"
    );
}

/// One function handing the function it is handed on to a helper at each of `calls` calls, the
/// helper calling it on every path that returns.
fn many_hand_ons(calls: usize) -> String {
    let mut lines: Vec<String> = [
        "import time",
        "",
        "",
        "def fetch() -> None:",
        "    time.sleep(1)",
        "",
        "",
        "def call(fn):",
        "    return fn()",
        "",
        "",
        "def hands(fn):",
    ]
    .map(str::to_owned)
    .to_vec();
    lines.extend((0..calls).map(|_| "    call(fn)".to_owned()));
    lines.extend(["", "", "async def entry() -> None:", "    hands(fetch)"].map(str::to_owned));
    lines.join("\n") + "\n"
}

/// The facts of a parameter one function hands on at many calls take linear steps: each call
/// finds its sites by its span, and the handed function runs on every path at the top.
#[test]
fn facts_of_many_calls_handing_one_parameter_on_take_linear_steps() {
    let found = check_linear(3000, |calls| {
        let p = Project::new(&format!("bounds_many_hand_ons_{calls}"));
        p.write("m.py", &many_hand_ons(calls));
        p
    });
    assert!(
        found
            .iter()
            .any(|d| common::tiered_code(d) == "EFF101" && d["qualname"] == "entry"),
        "{found:#?}"
    );
}

/// A class whose annotated queue attributes each store the one before, with a method putting on
/// each: the capacity of every attribute names the one before it.
fn queue_attribute_chain(attrs: usize) -> String {
    let mut lines = vec![
        "import queue".to_owned(),
        String::new(),
        String::new(),
        "class Holder:".to_owned(),
    ];
    lines.extend((0..attrs).map(|i| format!("    a{i}: queue.Queue")));
    lines.extend([
        String::new(),
        "    def __init__(self) -> None:".to_owned(),
        "        self.a0 = queue.Queue(1)".to_owned(),
    ]);
    lines.extend((1..attrs).map(|i| format!("        self.a{i} = self.a{}", i - 1)));
    for i in 0..attrs {
        lines.push(String::new());
        lines.push(format!("    def p{i}(self) -> None:"));
        lines.push(format!("        self.a{i}.put(1)"));
    }
    lines.extend([
        String::new(),
        String::new(),
        "async def entry(h: Holder) -> None:".to_owned(),
        format!("    h.p{}()", attrs - 1),
    ]);
    lines.join("\n") + "\n"
}

/// The declarations keep the answer of each attribute and global they resolve: the puts on a
/// long chain of attributes resolve each attribute once, not the chain once per put.
#[test]
fn puts_along_a_chain_of_attributes_resolve_each_attribute_once() {
    let found = check_linear(6000, |attrs| {
        let p = Project::new(&format!("bounds_queue_attribute_chain_{attrs}"));
        p.write("m.py", &queue_attribute_chain(attrs));
        p
    });
    assert!(
        found
            .iter()
            .any(|d| common::tiered_code(d) == "EFF101 [heuristic]" && d["qualname"] == "entry"),
        "{found:#?}"
    );
}

/// `heki inspect <args> --output-format json` of the project.
fn inspect(p: &Project, args: &[&str]) -> Value {
    let mut all = vec!["inspect"];
    all.extend_from_slice(args);
    all.extend(["--output-format", "json"]);
    heki_json(p, &all)
}

/// A lattice thirty levels deep, two functions a level, each calling both of the level below
/// (2^30 paths up from the bottom): the callers' walk lists each call once.
#[test]
fn callers_of_a_diamond_lattice_are_walked_once_each() {
    let shape = |levels: usize| {
        let mut lines = vec!["def bottom():".to_owned(), "    return 1".to_owned()];
        let below = |level: usize| {
            if level == 0 {
                vec!["bottom".to_owned()]
            } else {
                vec![format!("a{}", level - 1), format!("b{}", level - 1)]
            }
        };
        for level in 0..levels {
            for side in ["a", "b"] {
                lines.extend([
                    String::new(),
                    String::new(),
                    format!("def {side}{level}():"),
                ]);
                lines.extend(below(level).iter().map(|f| format!("    {f}()")));
            }
        }
        let p = Project::new(&format!("bounds_caller_lattice_{levels}"));
        p.write("m.py", &(lines.join("\n") + "\n"));
        p
    };
    check_linear(30, shape);
    let r = inspect(&shape(30), &["m.bottom", "--callers", "--depth", "64"]);
    // Two calls of `bottom`, then four calls into each later level.
    assert_eq!(r["callers"]["count"], 2 + 4 * 29);
    assert_eq!(r["callers"]["truncated"], false);
}

/// Five thousand methods of one class, each calling the next on `self`, the last changing a
/// `self` attribute; the call chain of the change, the walks to an unresolved call and to a
/// changed module global through as many functions, and the walk past thousands of functions
/// that each make an unresolved call, are walked once, and the last lists only the first ones.
#[test]
fn chains_down_thousands_of_calls_of_one_module_are_walked_once() {
    // The last function of each chain is named apart, so that every size has it.
    let shape = |n: usize| {
        let mut lines = vec![
            "G = 0".to_owned(),
            String::new(),
            String::new(),
            "class C:".to_owned(),
            "    def __init__(self):".to_owned(),
            "        self.items = []".to_owned(),
        ];
        let next = |i: usize, prefix: &str| {
            if i + 2 == n {
                format!("{prefix}_end")
            } else {
                format!("{prefix}{}", i + 1)
            }
        };
        for i in 0..n - 1 {
            lines.extend([
                String::new(),
                format!("    def m{i}(self):"),
                format!("        self.{}()", next(i, "m")),
            ]);
        }
        lines.extend([
            String::new(),
            "    def m_end(self):".to_owned(),
            "        self.items.append(1)".to_owned(),
        ]);
        for i in 0..n - 1 {
            lines.extend([
                String::new(),
                String::new(),
                format!("def f{i}(x):"),
                format!("    return {}(x)", next(i, "f")),
            ]);
        }
        lines.extend([
            String::new(),
            String::new(),
            "def f_end(x):".to_owned(),
            "    global G".to_owned(),
            "    G = 1".to_owned(),
            "    return x.anything()".to_owned(),
        ]);
        for i in 0..n - 1 {
            lines.extend([
                String::new(),
                String::new(),
                format!("def g{i}(x):"),
                "    x.anything()".to_owned(),
                format!("    return {}(x)", next(i, "g")),
            ]);
        }
        lines.extend([
            String::new(),
            String::new(),
            "def g_end(x):".to_owned(),
            "    return x.anything()".to_owned(),
        ]);
        let p = Project::new(&format!("bounds_inspect_chains_{n}"));
        p.write("m.py", &(lines.join("\n") + "\n"));
        p
    };
    let n = 5_000;
    check_linear(n, shape);
    let p = shape(n);
    let r = inspect(&p, &["m.C.m0"]);
    let items = &r["changes"]["self_attrs"][0];
    assert_eq!(items["chain"].as_array().unwrap().len(), n - 1);
    let f = inspect(&p, &["m.f0"]);
    assert_eq!(
        f["changes"]["globals"][0]["chain"]
            .as_array()
            .unwrap()
            .len(),
        n - 1
    );
    // Impure: the unknown call does not decide the verdict, but it is named.
    assert_eq!(f["purity"]["verdict"], "impure");
    assert_eq!(f["purity"]["unknown_at"]["fqn"], "m.f_end");
    assert_eq!(
        f["purity"]["unknown_at"]["chain"].as_array().unwrap().len(),
        n - 1
    );
    assert_eq!(f["purity"]["unknown_reach"]["truncated"], false);
    let g = inspect(&p, &["m.g0"]);
    let unknown = &g["purity"]["unknown_reach"];
    let entries = unknown["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 100);
    assert_eq!(entries[99]["fqn"], "m.g99");
    assert_eq!(entries[99]["chain"].as_array().unwrap().len(), 99);
    assert_eq!(unknown["truncated"], true);
    let last = inspect(&p, &["m.f_end", "--callers", "--depth", "100"]);
    assert_eq!(last["callers"]["count"], 100);
}

/// A function choosing one of a thousand module globals before changing it, and one making
/// three thousand calls that each hand a global to a helper changing its argument: the roots of
/// a merged value are kept up to a limit, and the calls' hand-offs are looked up by call.
#[test]
fn shared_state_of_thousands_of_globals_is_walked_once() {
    // 1,000 globals and 3,000 calls at the full size.
    let shape = |k: usize| {
        let (globals, calls) = (125 * k, 375 * k);
        let mut lines: Vec<String> = (0..globals).map(|i| format!("G{i} = []")).collect();
        lines.extend([
            String::new(),
            String::new(),
            "def append(xs):".to_owned(),
            "    xs.append(1)".to_owned(),
            String::new(),
            String::new(),
            "def choose(k):".to_owned(),
            "    x = G0".to_owned(),
        ]);
        for i in 1..globals {
            lines.extend([format!("    if k == {i}:"), format!("        x = G{i}")]);
        }
        lines.extend([
            "    x.append(1)".to_owned(),
            String::new(),
            String::new(),
            "def hand():".to_owned(),
        ]);
        lines.extend((0..calls).map(|i| format!("    append(G{})", i % globals)));
        let p = Project::new(&format!("bounds_shared_state_{k}"));
        p.write("m.py", &(lines.join("\n") + "\n"));
        p
    };
    check_linear(SCALE, shape);
    let p = shape(SCALE);
    let choose = inspect(&p, &["m.choose"]);
    assert_eq!(
        choose["purity"]["because"],
        serde_json::json!(["changes_globals"])
    );
    let hand = inspect(&p, &["m.hand"]);
    // One entry per global, at its first hand-off.
    assert_eq!(hand["changes"]["globals"].as_array().unwrap().len(), 1_000);
}

/// `heki dump-facts` of the project's `m.py`.
fn dump_facts(p: &Project) -> Value {
    heki_json(p, &["dump-facts", "m.py"])
}

/// The `None` arms of retry loops are read a bounded number of times per loop, and the `None`
/// returns of a function are decided in one walk: thousands of loops with as many `None` tests
/// as one loop reads and with one more, thousands of retry loops one after another in one
/// function, thousands of functions returning a copy or a join of `None` from their `except`,
/// and one function of a thousand handlers each returning `None`. The loops and functions stay small because a loop of hundreds of `continue` arms
/// already costs the path facts more than linear time on main.
#[test]
fn none_retries_decide_each_loop_and_return_a_few_times() {
    // 248 loops of 8 arms and 248 of 9, 1,000 retry loops, 248 functions, and one function of
    // 1,000 handlers each returning `None`, at the full size.
    let shape = |k: usize| {
        let (capped, loops, returning, handlers) = (31 * k, 125 * k, 31 * k, 125 * k);
        let mut lines: Vec<String> = [
            "def attempt(db, i):",
            "    try:",
            "        return db.open(i)",
            "    except OSError:",
            "        return None",
            "",
        ]
        .map(str::to_owned)
        .to_vec();
        for j in 0..capped {
            for (name, arms) in [("at_cap", 8), ("past_cap", 9)] {
                lines.push(format!("def {name}_{j}(db):"));
                lines.push("    while True:".to_owned());
                for i in 0..arms {
                    lines.push(format!("        if (a := attempt(db, {i})) is None:"));
                    lines.push("            continue".to_owned());
                }
                lines.push("        return db.fetch()".to_owned());
                lines.push(String::new());
            }
        }
        lines.push("def many_loops(db):".to_owned());
        for i in 0..loops {
            lines.push("    while True:".to_owned());
            lines.push(format!("        if (c := attempt(db, {i})) is None:"));
            lines.push("            continue".to_owned());
            lines.push("        db.use(c)".to_owned());
            lines.push("        break".to_owned());
        }
        lines.push(String::new());
        for j in 0..returning {
            lines.push(format!("def returns_{j}(db, flags):"));
            lines.extend(
                [
                    "    try:",
                    "        db.open()",
                    "    except OSError:",
                    "        x = None",
                    "        y = x if flags[0] else None",
                ]
                .map(str::to_owned),
            );
            for i in 0..8 {
                lines.push(format!("        if flags[{i}]:"));
                lines.push(format!(
                    "            return {}",
                    if i % 2 == 0 { "x" } else { "y" }
                ));
            }
            lines.push("        return None".to_owned());
            lines.push("    return db".to_owned());
            lines.push(String::new());
        }
        lines.push("def many_handlers(db, flags):".to_owned());
        for i in 0..handlers {
            lines.push("    try:".to_owned());
            lines.push(format!("        db.op({i})"));
            lines.push("    except OSError:".to_owned());
            lines.push(format!("        if flags[{i}]:"));
            lines.push("            return None".to_owned());
        }
        lines.push("    return db".to_owned());
        lines.push(String::new());
        let p = Project::new(&format!("bounds_none_retries_{k}"));
        p.write("m.py", &(lines.join("\n") + "\n"));
        p
    };
    check_linear(SCALE, shape);
}

/// The path facts of a function decide dominance once per region, over two nodes per block: a
/// `try` body of thousands of calls whose handler returns (thousands of exception edges into one
/// block), loops nested twenty deep with a call at each depth (each asked for every loop around
/// it), many loops one after another, and a long chain of `and` tests of module constants.
#[test]
fn path_facts_decide_each_region_once() {
    // 3,000 calls, 20 nested loops, 1,000 loops, and 500 tests at the full size.
    let shape = |k: usize| {
        let (calls, depth, loops, tests) = (375 * k, 20 * k / SCALE, 125 * k, 500 * k / SCALE);
        let mut lines = vec![
            "_IS_SYNC = False".to_owned(),
            String::new(),
            "def body(db):".to_owned(),
            "    try:".to_owned(),
        ];
        lines.extend((0..calls).map(|i| format!("        db.fetch({i})")));
        lines.extend(
            [
                "    except Exception:",
                "        return None",
                "    db.done()",
            ]
            .map(str::to_owned),
        );
        lines.push(String::new());
        lines.push("def nested(rows, db):".to_owned());
        for d in 0..depth {
            let pad = "    ".repeat(d + 1);
            lines.push(format!("{pad}db.at({d})"));
            lines.push(format!("{pad}for x{d} in rows:"));
        }
        lines.push(format!("{}db.inner()", "    ".repeat(depth + 1)));
        lines.push(String::new());
        lines.push("def sequential(rows, db):".to_owned());
        for i in 0..loops {
            lines.push("    for row in rows:".to_owned());
            lines.push(format!("        db.each({i})"));
        }
        lines.push(String::new());
        lines.push("def tests(sock):".to_owned());
        lines.push(format!(
            "    if {}:",
            vec!["not _IS_SYNC"; tests].join(" and ")
        ));
        lines.push("        sock.recv()".to_owned());
        let p = Project::new(&format!("bounds_path_facts_{k}"));
        p.write("m.py", &(lines.join("\n") + "\n"));
        p
    };
    check_linear(SCALE, shape);
    let facts = dump_facts(&shape(SCALE));
    let call = |qualname: &str, text: &str| -> Value {
        facts["functions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["qualname"] == qualname)
            .unwrap()["calls"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["text"] == text)
            .unwrap()
            .clone()
    };
    let called =
        |qualname: &str, text: &str| call(qualname, text)["on_every_return"]["called"].clone();
    assert_eq!(called("body", "db.fetch(1)"), json!({"known": "not_every"}));
    assert_eq!(called("body", "db.done()"), json!({"known": "not_every"}));
    assert_eq!(called("tests", "sock.recv()"), json!({"known": "every"}));
    let inner = call("nested", "db.inner()")["on_every_iteration"].clone();
    assert_eq!(inner.as_array().unwrap().len(), 20);
    assert_eq!(inner[19]["called"], json!({"known": "every"}));
    assert_eq!(inner[0]["called"], json!({"known": "not_every"}));
    let each = call("sequential", "db.each(999)")["on_every_iteration"][0].clone();
    assert_eq!(each["called"], json!({"known": "every"}));
}

/// A loop dispatching on hundreds of `isinstance` tests, each ending in `continue`, before a
/// length cap and a later loop: dominators stay linear, so both path facts and the length cap
/// are decided within budget.
#[test]
fn length_caps_past_the_path_facts_budget_read_the_dominator_tree() {
    let shape = |tests: usize| {
        let mut lines = vec![
            "def spent(pending, rows, db):".to_owned(),
            "    while pending:".to_owned(),
            "        cur = pending.pop()".to_owned(),
        ];
        for i in 0..tests {
            lines.push(format!("        if isinstance(cur, C{i}):"));
            lines.push("            continue".to_owned());
        }
        lines.extend(
            [
                "        db.one(cur)",
                "    if len(rows) > 8:",
                "        raise ValueError(rows)",
                "    if db.ready():",
                "        db.one(None)",
                "    for row in rows:",
                "        db.one(row)",
            ]
            .map(str::to_owned),
        );
        let p = Project::new(&format!("bounds_caps_past_budget_{tests}"));
        p.write("m.py", &(lines.join("\n") + "\n"));
        p
    };
    check_linear(600, shape);
    let facts = dump_facts(&shape(600));
    let spent = &facts["functions"][0];
    let call = spent["calls"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["text"] == "db.one(row)")
        .unwrap();
    assert_eq!(
        call["on_every_return"]["called"],
        json!({"known": "not_every"})
    );
    assert_eq!(
        spent["loops"][1]["fixed_trips"],
        json!({"known": {"capped": 8}})
    );
}

/// The walk over the operands of nested `max` and `min` calls (`FnIndex::non_negative`): a
/// slice stop `min(max(len(rows), p0, ...), 3)` with thousands of parameters, values no
/// instruction makes, takes a step per parameter. Within its budget the `len` operand makes the
/// `max` 0 or more and caps the loop at 3; past it the stop is not capped and the loop stays
/// data-sized.
#[test]
fn a_max_of_thousands_of_parameters_stays_within_the_budget() {
    let shape = |k: usize| {
        let params: Vec<String> = (0..k).map(|i| format!("p{i}")).collect();
        let params = params.join(", ");
        let p = Project::new(&format!("bounds_non_negative_{k}"));
        p.write(
            "m.py",
            &format!(
                "import sqlite3\n\n\ndef capped(conn: sqlite3.Connection, rows, {params}):\n    for r in rows[:min(max(len(rows), {params}), 3)]:\n        conn.execute(\"SELECT ?\", (r,))\n"
            ),
        );
        p
    };
    let owner = "heki_ir::facts::FnIndex::non_negative";
    let found = check_past_budgets(4_800, &[owner], shape);
    let codes: Vec<&str> = (found.iter()).map(common::tiered_code).collect();
    assert!(codes.contains(&"EFF103 [heuristic]"), "{codes:?}");
}

/// The walk through the phis a sliced name joins, for a slice stop `min()` caps whose other
/// operand a test finds positive only on some paths (`FnIndex::empty_where_negative`): a name
/// bound again under each of a thousand positive tests before `rows[:min(n, 3)]` takes it down
/// the whole chain, each edge looking for a test. Past its budget the stop is not capped and the
/// loop stays data-sized; a short chain is capped.
#[test]
fn empty_displays_through_a_long_chain_of_phis_stay_within_the_budget() {
    let shape = |k: usize| {
        let mut lines = vec![
            "import sqlite3".to_owned(),
            String::new(),
            String::new(),
            "def chained(conn: sqlite3.Connection, pending, n):".to_owned(),
            "    rows = []".to_owned(),
        ];
        for i in 0..k {
            lines.push(format!("    if n > {i}:"));
            lines.push(format!("        rows = pending[{i}]"));
        }
        lines.push("    for r in rows[:min(n, 3)]:".to_owned());
        lines.push("        conn.execute(\"SELECT ?\", (r,))".to_owned());
        let p = Project::new(&format!("bounds_empty_where_negative_{k}"));
        p.write("m.py", &(lines.join("\n") + "\n"));
        p
    };
    let queries = |found: &[Value]| -> Vec<String> {
        (found.iter())
            .map(|d| common::tiered_code(d).to_owned())
            .filter(|code| code.starts_with("EFF103"))
            .collect()
    };
    assert_eq!(queries(&check(&shape(8))), Vec::<String>::new());
    let owner = "heki_ir::facts::FnIndex::empty_where_negative";
    let found = check_past_budgets(1_600, &[owner], shape);
    assert_eq!(queries(&found), ["EFF103 [heuristic]"]);
}

/// The origin walk decides each question once: a chain of thousands of wrappers each of the one
/// before, a list filled by appends in each of a thousand loops, and a phi of sixty branches each
/// choosing a different parameter (as many as the IR budget models with their phis).
#[test]
fn item_origins_decide_each_question_once() {
    // 3,000 wrappers, 1,000 loops, and 60 parameters at the full size.
    let shape = |k: usize| {
        let (wrappers, loops, params) = (375 * k, 125 * k, 60 * k / SCALE);
        let mut lines = vec!["def chain(rows):".to_owned(), "    x0 = rows".to_owned()];
        lines.extend((1..=wrappers).map(|i| format!("    x{i} = sorted(x{})", i - 1)));
        lines.push(format!("    for y in x{wrappers}:"));
        lines.push("        pass".to_owned());
        lines.push(String::new());
        lines.push("def filled(rows):".to_owned());
        lines.push("    out = []".to_owned());
        for _ in 0..loops {
            lines.push("    for r in rows:".to_owned());
            lines.push("        out.append(r)".to_owned());
        }
        lines.push("    for y in out:".to_owned());
        lines.push("        pass".to_owned());
        lines.push(String::new());
        let params: Vec<String> = (0..params).map(|i| format!("p{i}")).collect();
        lines.push(format!("def chosen(flag, {}):", params.join(", ")));
        lines.push("    xs = p0".to_owned());
        for (i, p) in params[1..].iter().enumerate() {
            lines.push(format!("    if flag == {i}:"));
            lines.push(format!("        xs = {p}"));
        }
        lines.push("    for y in xs:".to_owned());
        lines.push("        pass".to_owned());
        let p = Project::new(&format!("bounds_item_origins_{k}"));
        p.write("m.py", &(lines.join("\n") + "\n"));
        p
    };
    check_linear(SCALE, shape);
    let facts = dump_facts(&shape(SCALE));
    let last_origin = |qualname: &str| -> Value {
        let f = facts["functions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["qualname"] == qualname)
            .unwrap();
        f["loops"].as_array().unwrap().last().unwrap()["origin"].clone()
    };
    let one = |source: &str| json!({"known": [{"source": source, "carries": "items"}]});
    assert_eq!(last_origin("chain"), one("param 0"));
    assert_eq!(last_origin("filled"), one("param 0"));
    assert_eq!(
        last_origin("chosen")["known"].as_array().map(Vec::len),
        Some(60)
    );
}

/// `MUT107` reads what a `__hash__` reads on the instances of each writer's class, following its
/// `self` calls along that class's MRO: a hash calling a long chain of `self` helpers, and
/// hundreds of subclasses each changing the attribute the chain's end reads. The walk runs once per
/// writer class and visits each method once, as the family of each class lists the methods it
/// inherits.
#[test]
fn hash_reads_per_writer_class_visit_each_method_once() {
    // The walk runs once per writer class, so only the helpers grow with the shape.
    let classes = 600;
    let found = check_linear(600, |helpers| {
        let mut lines = vec![
            "class Node:".to_owned(),
            "    def __init__(self):".to_owned(),
            "        self.key = 0".to_owned(),
            String::new(),
            "    def __hash__(self):".to_owned(),
            "        return hash(self.h0())".to_owned(),
        ];
        for i in 0..helpers {
            let next = if i + 1 < helpers {
                format!("self.h{}()", i + 1)
            } else {
                "self.key".to_owned()
            };
            lines.extend([
                String::new(),
                format!("    def h{i}(self):"),
                format!("        return {next}"),
            ]);
        }
        for i in 0..classes {
            lines.extend([
                String::new(),
                String::new(),
                format!("class Sub{i}(Node):"),
                "    def touch(self):".to_owned(),
                "        self.key = 1".to_owned(),
            ]);
        }
        let p = Project::new(&format!("bounds_hash_reads_per_class_{helpers}"));
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nextend-select = [\"MUT107\"]\n",
        )
        .write("m.py", &(lines.join("\n") + "\n"));
        p
    });
    let reported = found.iter().filter(|d| d["rule_code"] == "MUT107").count();
    assert_eq!(reported, classes);
}

/// The implementations of a call are checked over at most 64 classes (the receiver's class and
/// its project subclasses): a receiver class with more subclasses has no complete set of targets,
/// so a call that blocks through every one of them is not established (a heuristic `EFF101`).
#[test]
fn implementations_past_the_class_bound_are_not_complete() {
    let shape = |subclasses: usize| {
        let mut lines = vec![
            "import time".to_owned(),
            String::new(),
            String::new(),
            "class Base:".to_owned(),
            "    def run(self):".to_owned(),
            "        time.sleep(1)".to_owned(),
        ];
        for i in 0..subclasses {
            lines.extend([
                String::new(),
                String::new(),
                format!("class Sub{i}(Base):"),
                "    pass".to_owned(),
            ]);
        }
        lines.extend([
            String::new(),
            String::new(),
            "async def handler(b: Base):".to_owned(),
            "    b.run()".to_owned(),
        ]);
        let p = Project::new(&format!("bounds_dispatch_classes_{subclasses}"));
        p.write("m.py", &(lines.join("\n") + "\n"));
        p
    };
    let codes = |found: Vec<Value>| -> Vec<String> {
        found
            .iter()
            .map(|d| common::tiered_code(d).to_owned())
            .collect()
    };
    assert_eq!(codes(check(&shape(3))), ["EFF101"]);
    assert_eq!(codes(check_linear(300, shape)), ["EFF101 [heuristic]"]);
}

/// A module of `members` classes whose `run` sleeps in the first, a `TypeAlias` of the union of
/// all of them, and `calls` coroutines each calling `run` on a parameter the alias annotates.
fn declared_union_calls(members: usize, calls: usize) -> Project {
    let mut lines = vec![
        "import time".to_owned(),
        "from typing import TypeAlias".to_owned(),
    ];
    for i in 0..members {
        let body = if i == 0 { "time.sleep(1)" } else { "pass" };
        lines.extend([
            String::new(),
            String::new(),
            format!("class C{i}:"),
            "    def run(self):".to_owned(),
            format!("        {body}"),
        ]);
    }
    let classes: Vec<String> = (0..members).map(|i| format!("C{i}")).collect();
    lines.extend([
        String::new(),
        String::new(),
        format!("Kinds: TypeAlias = {}", classes.join(" | ")),
    ]);
    for k in 0..calls {
        lines.extend([
            String::new(),
            String::new(),
            format!("async def handler{k}(c: Kinds):"),
            "    c.run()".to_owned(),
        ]);
    }
    let p = Project::new(&format!("bounds_declared_unions_{members}_{calls}"));
    p.write("m.py", &(lines.join("\n") + "\n"));
    p
}

/// A call on a union an annotation declares runs the method of each of its classes, as many as
/// a call through a class hierarchy follows (`resolver::CHA_CANDIDATE_LIMIT`, eight): the walks
/// grow with the calls, never with calls times classes, and a union of nine classes has no
/// tracked type, so a call on it reaches nothing heki can name. The many coroutines reaching
/// the one blocking call share one report.
#[test]
fn calls_on_a_declared_union_run_at_most_the_candidate_limit() {
    let blocking = |found: Vec<Value>| found.iter().filter(|d| d["rule_code"] == "EFF101").count();
    assert_eq!(blocking(check(&declared_union_calls(9, 3))), 0);
    assert_eq!(blocking(check(&declared_union_calls(8, 3))), 3);
    assert_eq!(
        blocking(check_linear(1_000, |calls| declared_union_calls(8, calls))),
        1
    );
}

/// A project selecting `EFF109` with the class `C` (a helper `helper` taking `self._lock`, and
/// `count` locks of its own), then the method `body` of `C`.
fn locked_class(name: &str, count: usize, body: Vec<String>) -> Project {
    let mut lines = vec![
        "import threading".to_owned(),
        String::new(),
        String::new(),
        "class C:".to_owned(),
        "    def __init__(self):".to_owned(),
        "        self._lock = threading.Lock()".to_owned(),
    ];
    lines.extend((0..count).map(|i| format!("        self._l{i} = threading.Lock()")));
    lines.extend(
        [
            "",
            "    def helper(self):",
            "        with self._lock:",
            "            pass",
            "",
        ]
        .map(str::to_owned),
    );
    lines.extend(body);
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nextend-select = [\"EFF109\"]\n",
    )
    .write("m.py", &(lines.join("\n") + "\n"));
    p
}

/// Thousands of tests of `self`'s state before thousands of acquisitions of one lock and as many
/// calls: the tests on every path to each block come from one pass over the dominator tree, not
/// from a walk per acquisition or per call site.
#[test]
fn state_tests_before_many_acquisitions_and_calls_take_one_pass() {
    let n = 2_000;
    let found = check_linear(n, |n| {
        let mut body = vec!["    def run(self):".to_owned()];
        for i in 0..n {
            body.push(format!("        if self.f{i}:"));
            body.push("            return".to_owned());
        }
        for _ in 0..n {
            body.push("        with self._lock:".to_owned());
            body.push("            self.helper()".to_owned());
        }
        locked_class(&format!("bounds_lock_tests_{n}"), 0, body)
    });
    assert_eq!(
        found.iter().filter(|d| d["rule_code"] == "EFF109").count(),
        n
    );
}

/// Thousands of locks held at once over thousands of blocks: a block's state is a bit per
/// acquisition of the function.
#[test]
fn many_locks_held_at_once_keep_a_bit_each() {
    let n = 2_000;
    let found = check_linear(n, |n| {
        let mut body = vec!["    def run(self, xs):".to_owned()];
        body.extend((0..n).map(|i| format!("        self._l{i}.acquire()")));
        body.push("        self._lock.acquire()".to_owned());
        for i in 0..n {
            body.push(format!("        if xs[{i}]:"));
            body.push("            self.helper()".to_owned());
        }
        locked_class(&format!("bounds_many_locks_{n}"), n, body)
    });
    assert_eq!(
        found.iter().filter(|d| d["rule_code"] == "EFF109").count(),
        n
    );
}

/// Thousands of locks a thread holds at once over thousands of writes of shared state, and a
/// method writing it all with no lock: each write keeps the outermost
/// `heki_effect::guarded::NAMED_LOCKS` of the named locks held there, so the facts grow with the
/// writes, not with the writes times the locks, and each report names the outermost lock.
#[test]
fn writes_under_many_locks_keep_a_few_each() {
    let n = 2_000;
    let found = check_linear(n, |n| {
        let mut lines = vec![
            "import threading".to_owned(),
            String::new(),
            String::new(),
            "class C:".to_owned(),
            "    def __init__(self):".to_owned(),
        ];
        lines.extend((0..n).map(|i| format!("        self._l{i} = threading.Lock()")));
        lines.extend(
            [
                "",
                "    def start(self):",
                "        threading.Thread(target=self._tick).start()",
                "",
                "    def _tick(self):",
            ]
            .map(str::to_owned),
        );
        lines.extend((0..n).map(|i| format!("        self._l{i}.acquire()")));
        lines.extend((0..n).map(|i| format!("        self.a{i} += 1")));
        lines.extend(["", "    def reset(self):"].map(str::to_owned));
        lines.extend((0..n).map(|i| format!("        self.a{i} = 0")));
        let p = Project::new(&format!("bounds_write_locks_{n}"));
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nextend-select = [\"EFF117\"]\n",
        )
        .write("m.py", &(lines.join("\n") + "\n"));
        p
    });
    let reports: Vec<&Value> = (found.iter())
        .filter(|d| d["rule_code"] == "EFF117")
        .collect();
    assert_eq!(reports.len(), n);
    assert!(
        (reports.iter()).all(|d| d["target"].as_str().unwrap().ends_with("->self._l0")),
        "{reports:#?}"
    );
}

/// Thousands of locks a method holds at once over thousands of reads of the targets of a
/// `read-owners` contract naming the first lock, and a method reading them all with no lock:
/// each read keeps the outermost `heki_effect::guarded::NAMED_LOCKS` of the named locks held
/// there, so the facts grow with the reads, not with the reads times the locks. Only the reads
/// holding no lock are reported.
#[test]
fn reads_under_many_locks_keep_a_few_each() {
    let n = 2_000;
    let found = check_linear(n, |n| {
        let mut lines = vec![
            "import threading".to_owned(),
            String::new(),
            String::new(),
            "class C:".to_owned(),
            "    def __init__(self):".to_owned(),
        ];
        lines.extend((0..n).map(|i| format!("        self._l{i} = threading.Lock()")));
        lines.extend((0..n).map(|i| format!("        self.a{i} = 0")));
        lines.extend(["", "    def held(self):"].map(str::to_owned));
        lines.extend((0..n).map(|i| format!("        self._l{i}.acquire()")));
        lines.extend((0..n).map(|i| format!("        print(self.a{i})")));
        lines.extend(["", "    def unheld(self):"].map(str::to_owned));
        lines.extend((0..n).map(|i| format!("        print(self.a{i})")));
        let p = Project::new(&format!("bounds_read_locks_{n}"));
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[[tool.heki.read-owners]]\nname = \"c\"\ntargets = [\"m.C.a*\"]\nguarded-by = \"m.C._l0\"\n",
        )
        .write("m.py", &(lines.join("\n") + "\n"));
        p
    });
    let reports: Vec<&Value> = (found.iter())
        .filter(|d| d["rule_code"] == "MUT203")
        .collect();
    assert_eq!(reports.len(), n);
    assert!(
        (reports.iter()).all(|d| d["qualname"] == "C.unheld"),
        "{reports:#?}"
    );
}

/// Thousands of locks a method holds at once around thousands of calls of private helpers, each
/// writing the state a thread writes holding the first lock, and a method writing it with no
/// lock: each call keeps the outermost `heki_effect::guarded::NAMED_LOCKS` of the named locks
/// held there, and the walk up the callers of the helpers takes a step per call and depth, so
/// neither grows with the calls times the locks. Every call of the helpers holds a lock: only
/// the method holding none is reported.
#[test]
fn calls_under_many_locks_keep_a_few_each() {
    let n = 2_000;
    let found = check_linear(n, |n| {
        let mut lines = vec![
            "import threading".to_owned(),
            String::new(),
            String::new(),
            "class C:".to_owned(),
            "    def __init__(self):".to_owned(),
            "        self.a = 0".to_owned(),
        ];
        lines.extend((0..n).map(|i| format!("        self._l{i} = threading.Lock()")));
        lines.extend(
            [
                "",
                "    def start(self):",
                "        threading.Thread(target=self._tick).start()",
                "",
                "    def _tick(self):",
                "        with self._l0:",
                "            self.a += 1",
                "",
                "    def flush(self):",
            ]
            .map(str::to_owned),
        );
        lines.extend((0..n).map(|i| format!("        self._l{i}.acquire()")));
        lines.extend((0..n).map(|i| format!("        self._h{i}()")));
        for i in 0..n {
            lines.extend([
                String::new(),
                format!("    def _h{i}(self):"),
                format!("        self.a = {i}"),
            ]);
        }
        lines.extend(["", "    def reset(self):", "        self.a = 0"].map(str::to_owned));
        let p = Project::new(&format!("bounds_call_locks_{n}"));
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nextend-select = [\"EFF117\"]\n",
        )
        .write("m.py", &(lines.join("\n") + "\n"));
        p
    });
    let reported: Vec<&str> = (found.iter())
        .filter(|d| d["rule_code"] == "EFF117")
        .map(|d| d["qualname"].as_str().unwrap())
        .collect();
    assert_eq!(reported, ["C.reset"]);
}

/// Thousands of lazy initializations in one method, each of an attribute the constructor binds
/// to a dict that a thread changes holding the lock: the lazy branches are found in one pass over
/// the method and the blocks a run reaches are walked once without them, so the work grows with
/// the branches. None of their writes is reported, and an unconditional store is.
#[test]
fn many_lazy_initializations_of_held_attributes_walk_the_blocks_once() {
    let n = 2_000;
    let found = check_linear(n, |n| {
        let mut lines = vec![
            "import threading".to_owned(),
            String::new(),
            String::new(),
            "class C:".to_owned(),
            "    def __init__(self):".to_owned(),
            "        self._lock = threading.Lock()".to_owned(),
        ];
        lines.extend((0..n).map(|i| format!("        self.a{i} = {{}}")));
        lines.extend(
            [
                "",
                "    def start(self):",
                "        threading.Thread(target=self._tick).start()",
                "",
                "    def _tick(self):",
                "        with self._lock:",
            ]
            .map(str::to_owned),
        );
        lines.extend((0..n).map(|i| format!("            self.a{i}[\"k\"] = 1")));
        lines.extend(["", "    def ensure(self):"].map(str::to_owned));
        for i in 0..n {
            lines.push(format!("        if getattr(self, \"a{i}\", None) is None:"));
            lines.push(format!("            self.a{i} = {{}}"));
        }
        lines.extend(["", "    def reset(self):", "        self.a0 = {}"].map(str::to_owned));
        let p = Project::new(&format!("bounds_lazy_held_{n}"));
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nextend-select = [\"EFF117\"]\n",
        )
        .write("m.py", &(lines.join("\n") + "\n"));
        p
    });
    let reported: Vec<&str> = (found.iter())
        .filter(|d| d["rule_code"] == "EFF117")
        .map(|d| d["qualname"].as_str().unwrap())
        .collect();
    assert_eq!(reported, ["C.reset"]);
}

/// A module binding thousands of `threading.Condition`s, each made on a lock the module binds
/// once: the lock of each condition is looked up in an index of the module's stores built once,
/// not found by a scan of them per condition. No walk counts the scan: the least time of three
/// runs is compared with that of the same module binding locks only, which a scan per condition
/// would leave quadratically behind.
#[test]
fn many_module_conditions_index_the_stores_once() {
    let n = 6_000;
    let timed = |name: &str, made: &dyn Fn(usize) -> String| {
        let mut source = String::from("import threading\n");
        for i in 0..n {
            source.push_str(&format!("_L{i} = threading.Lock()\n_C{i} = {}\n", made(i)));
        }
        let p = Project::new(name);
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nextend-select = [\"EFF117\"]\n",
        )
        .write("m.py", &source);
        let ((code, stdout, stderr), took) =
            common::timed(|| p.check(&["--no-cache", "--select", "EFF117", "."]));
        assert_eq!(code, 0, "{stdout}{stderr}");
        ((), took)
    };
    let ((), locks) =
        common::least_time(|| timed("bounds_module_locks", &|_| "threading.Lock()".to_owned()));
    let limit = locks * 3 / 2 + std::time::Duration::from_secs(1);
    let ((), conditions) = common::least_time_below(limit, || {
        timed("bounds_module_conditions", &|i| {
            format!("threading.Condition(_L{i})")
        })
    });
    assert!(conditions < limit, "{locks:?} {conditions:?}");
}

/// `n` attributes a thread writes holding a lock; a method taking the lock through a helper,
/// writing them all with a call each in between and as many private helpers writing them too,
/// then releasing it at the end; and a method writing them all with no lock.
fn guarded_writes(n: usize) -> Project {
    let mut lines = vec![
        "import threading".to_owned(),
        String::new(),
        String::new(),
        "class C:".to_owned(),
        "    def __init__(self):".to_owned(),
        "        self._lock = threading.Lock()".to_owned(),
        String::new(),
        "    def start(self):".to_owned(),
        "        threading.Thread(target=self._tick).start()".to_owned(),
        String::new(),
        "    def _acquire(self):".to_owned(),
        "        self._lock.acquire()".to_owned(),
        String::new(),
        "    def _tick(self):".to_owned(),
        "        with self._lock:".to_owned(),
    ];
    lines.extend((0..n).map(|i| format!("            self.a{i} += 1")));
    lines.extend(
        [
            "",
            "    def flush(self, xs):",
            "        self._acquire()",
            "        try:",
        ]
        .map(str::to_owned),
    );
    for i in 0..n {
        lines.push(format!("            if xs[{i}]:"));
        lines.push(format!("                self.a{i} = 0"));
        lines.push(format!("            self._w{i}()"));
    }
    lines.extend(["        finally:", "            self._lock.release()"].map(str::to_owned));
    for i in 0..n {
        lines.extend([
            String::new(),
            format!("    def _w{i}(self):"),
            format!("        self.a{i} = 1"),
        ]);
    }
    lines.extend([String::new(), "    def reset(self):".to_owned()]);
    lines.extend((0..n).map(|i| format!("        self.a{i} = 0")));
    let p = Project::new(&format!("bounds_guarded_writes_{n}"));
    p.write("m.py", &(lines.join("\n") + "\n"));
    p
}

/// Thousands of guarded attributes written in one region held through a helper and released at
/// the end, with as many calls and branches inside: the locks given back later are one backward
/// dataflow with a bit per lock released, the locks held at each instruction one pass, the
/// callers of each private helper one walk, and each write finds its guards by its name.
#[test]
fn guarded_writes_in_one_released_region_take_linear_steps() {
    let n = 2_000;
    let found = check_linear(n, guarded_writes);
    let reported: Vec<&str> = found
        .iter()
        .filter(|d| d["rule_code"] == "EFF117")
        .map(|d| d["qualname"].as_str().unwrap())
        .collect();
    assert_eq!(reported, vec!["C.reset"; n]);
}

/// A base class whose method binds an attribute, `n` subclasses each calling it holding a lock
/// of its own and binding the attribute holding that lock on a thread, and one more subclass
/// calling it with no lock.
fn sibling_subclasses_calling_a_base_method(n: usize) -> Project {
    let mut lines: Vec<String> = [
        "import threading",
        "",
        "",
        "class Base:",
        "    def _clear(self):",
        "        self._timer = None",
        "",
        "",
        "class Loop(Base):",
        "    def update(self):",
        "        self._clear()",
    ]
    .map(str::to_owned)
    .to_vec();
    for i in 0..n {
        lines.extend([String::new(), String::new(), format!("class T{i}(Base):")]);
        lines.extend(
            [
                "    def __init__(self):",
                "        self._lock = threading.Lock()",
                "",
                "    def update(self):",
                "        with self._lock:",
                "            self._clear()",
                "        threading.Thread(target=self._fired).start()",
                "",
                "    def _fired(self):",
                "        with self._lock:",
                "            self._timer = None",
            ]
            .map(str::to_owned),
        );
    }
    let p = Project::new(&format!("bounds_sibling_subclasses_{n}"));
    p.write("m.py", &(lines.join("\n") + "\n"));
    p
}

/// A thousand subclasses calling a base method holding their locks, and one more calling it
/// with no lock: the calls of the method are read once and the classes each caller's class may
/// run on are found once, so each subclass's answer reads only the calls that may run on its
/// instances, not every call of the method again.
#[test]
fn a_base_method_called_by_many_sibling_subclasses_reads_its_calls_once() {
    let found = check_linear(1_000, sibling_subclasses_calling_a_base_method);
    let reported: Vec<&Value> = found
        .iter()
        .filter(|d| d["rule_code"] == "EFF117")
        .collect();
    assert!(reported.is_empty(), "{reported:#?}");
}

/// A `finally` body of `n` awaits: each helper sleeps, one in two inside a shielded scope of its
/// own, one in two followed by the re-delivery checkpoint, and the body ends with one.
fn shielded_cleanups(n: usize) -> Project {
    let mut lines = vec!["import anyio".to_owned(), String::new()];
    for i in 0..n {
        lines.extend([
            String::new(),
            format!("async def stop{i}() -> None:"),
            "    await anyio.sleep(0)".to_owned(),
        ]);
    }
    lines.extend(
        [
            "",
            "",
            "async def close() -> None:",
            "    try:",
            "        pass",
            "    finally:",
        ]
        .map(str::to_owned),
    );
    for i in 0..n {
        if i % 2 == 0 {
            lines.push("        with anyio.CancelScope(shield=True):".to_owned());
            lines.push(format!("            await stop{i}()"));
        } else {
            lines.push(format!("        await stop{i}()"));
            lines.push("        await anyio.lowlevel.checkpoint()".to_owned());
        }
    }
    lines.push("        await anyio.lowlevel.checkpoint()".to_owned());
    let p = Project::new(&format!("bounds_shielded_cleanups_{n}"));
    p.write("m.py", &(lines.join("\n") + "\n"));
    p
}

/// Thousands of awaits in one `finally` body, half of them in shielded scopes and half followed
/// by a re-delivered cancellation: the shields are one dataflow with a bit per scope, and each
/// re-delivery's walk to the end of the function stops at the first call after it.
#[test]
fn shielded_cleanups_take_linear_steps() {
    let n = 2_000;
    let found = check_linear(n, shielded_cleanups);
    let reported = found.iter().filter(|d| d["rule_code"] == "EFF118").count();
    // Each unshielded helper and each re-delivery something runs after, once per position (the
    // body is built once per way out); not the last re-delivery.
    assert_eq!(reported, n);
}

/// A shielded cancel scope bound once and copied through a chain of `n` names, entered once per
/// name in a `finally` body.
fn aliased_cancel_scope_entries(n: usize) -> Project {
    let mut lines = vec![
        "import anyio".to_owned(),
        String::new(),
        String::new(),
        "async def close() -> None:".to_owned(),
        "    scope0 = anyio.CancelScope(shield=True)".to_owned(),
    ];
    lines.extend((1..n).map(|i| format!("    scope{i} = scope{}", i - 1)));
    lines.extend(["    try:", "        pass", "    finally:"].map(str::to_owned));
    for i in 0..n {
        lines.push(format!("        with scope{i}:"));
        lines.push("            await anyio.sleep(0)".to_owned());
    }
    let p = Project::new(&format!("bounds_aliased_cancel_scope_entries_{n}"));
    p.write("m.py", &(lines.join("\n") + "\n"));
    p
}

/// A function that binds a global `n` times from its own value (`ROWS = ROWS or []`), each time
/// followed by a change of it.
fn global_rebound_before_changes(n: usize) -> Project {
    let mut lines = vec![
        "ROWS = []".to_owned(),
        String::new(),
        String::new(),
        "def add(row):".to_owned(),
        "    global ROWS".to_owned(),
    ];
    for _ in 0..n {
        lines.push("    ROWS = ROWS or []".to_owned());
        lines.push("    ROWS.append(row)".to_owned());
    }
    let p = Project::new(&format!("bounds_global_rebound_before_changes_{n}"));
    p.write("m.py", &(lines.join("\n") + "\n"));
    p
}

/// Thousands of changes of a global, each after a store of the global from its own value: each
/// store's value is walked once, and whether a store runs before a change is read from the
/// dominator tree, not searched per change.
#[test]
fn a_global_rebound_from_itself_before_each_change_takes_linear_steps() {
    check_linear(2_000, global_rebound_before_changes);
}

/// A function handing an imported table to a call `n` times, each through a new load of the
/// name.
fn imported_table_handed_on(n: usize) -> Project {
    let mut lines = vec![
        "from lib import ROWS, register".to_owned(),
        String::new(),
        String::new(),
        "def setup():".to_owned(),
    ];
    lines.extend((0..n).map(|_| "    register(ROWS)".to_owned()));
    let p = Project::new(&format!("bounds_imported_table_handed_on_{n}"));
    p.write(
        "lib.py",
        "ROWS = []\n\n\ndef register(rows):\n    rows.append(1)\n",
    )
    .write("m.py", &(lines.join("\n") + "\n"));
    p
}

/// Thousands of loads of an imported table, each handed to a call: what the function hands on
/// is walked once for the function, not once per load.
#[test]
fn an_imported_table_handed_on_thousands_of_times_takes_linear_steps() {
    check_linear(2_000, imported_table_handed_on);
}

/// `n` tables held by attributes of one class, each passed on by its own method, given back to its
/// attribute by one method and called by one function.
fn attribute_tables_handed_on(n: usize) -> Project {
    let mut lines = vec!["def run():".to_owned(), "    pass".to_owned()];
    lines.push("class Hub:".to_owned());
    lines.push("    def __init__(self):".to_owned());
    lines.extend((0..n).map(|i| format!("        self.t{i} = {{\"run\": run}}")));
    lines.extend((0..n).flat_map(|i| {
        [
            format!("    def put{i}(self, put):"),
            format!("        put(self.t{i})"),
        ]
    }));
    lines.push("    def keep(self):".to_owned());
    lines.extend((0..n).map(|i| format!("        self.t{i} = self.t{i} or {{}}")));
    lines.push("hub = Hub()".to_owned());
    lines.push("def call():".to_owned());
    lines.extend((0..n).map(|i| format!("    hub.t{i}[\"run\"]()")));
    let p = Project::new(&format!("bounds_attribute_tables_handed_on_{n}"));
    p.write("m.py", &(lines.join("\n") + "\n"));
    p
}

/// A table an attribute holds is filed once where a method hands it on, and read once per call.
#[test]
fn attribute_tables_handed_on_take_linear_steps() {
    check_linear(1_000, attribute_tables_handed_on);
}

/// `n` tables of a function, changed through one name that holds each of them or what it held
/// before.
fn tables_changed_through_joins(n: usize) -> Project {
    let mut lines = vec!["def run():".to_owned(), "    pass".to_owned()];
    lines.push("def call():".to_owned());
    lines.push("    h = {}".to_owned());
    for i in 0..n {
        lines.push(format!("    t{i} = {{\"run\": run}}"));
        lines.push(format!("    h = h or t{i}"));
        lines.push("    h[\"run\"] = run".to_owned());
    }
    lines.extend((0..n).map(|i| format!("    t{i}[\"run\"]()")));
    let p = Project::new(&format!("bounds_tables_changed_through_joins_{n}"));
    p.write("m.py", &(lines.join("\n") + "\n"));
    p
}

/// One walk back from all the changes of a function finds the tables they may reach, not one
/// walk per change.
#[test]
fn tables_changed_through_joins_take_linear_steps() {
    check_linear(1_000, tables_changed_through_joins);
}

/// `n` tables of a module, each with two names, read by one function and handed on by another.
fn own_tables_handed_on(n: usize) -> Project {
    let mut lines = vec!["def run():".to_owned(), "    pass".to_owned()];
    lines.extend((0..n).map(|i| format!("T{i} = U{i} = {{\"run\": run}}")));
    lines.push("def call():".to_owned());
    lines.extend((0..n).map(|i| format!("    T{i}[\"run\"]()")));
    lines.push("def hand(put):".to_owned());
    lines.extend((0..n).map(|i| format!("    put(U{i})")));
    let p = Project::new(&format!("bounds_own_tables_handed_on_{n}"));
    p.write("m.py", &(lines.join("\n") + "\n"));
    p
}

/// Thousands of tables of one module, handed on by one function: each function is walked once
/// for every table it loads, not once per table.
#[test]
fn thousands_of_tables_a_module_hands_on_take_linear_steps() {
    check_linear(2_000, own_tables_handed_on);
}

/// Thousands of entries of one cancel scope, each through the next of a chain of as many names:
/// the copy root of each name is read from the function's shared table, not walked per entry.
#[test]
fn aliased_cancel_scope_entries_take_linear_steps() {
    let found = check_linear(2_000, aliased_cancel_scope_entries);
    assert!(found.iter().all(|d| d["rule_code"] != "EFF118"));
}

/// `n` attributes a thread writes holding a lock, each through the next of a chain of `n` names
/// bound to `self`, and a method writing them the same way holding none.
fn guarded_alias_writes(n: usize) -> Project {
    let mut lines = vec![
        "import threading".to_owned(),
        String::new(),
        String::new(),
        "class C:".to_owned(),
        "    def __init__(self):".to_owned(),
        "        self._lock = threading.Lock()".to_owned(),
        String::new(),
        "    def start(self):".to_owned(),
        "        threading.Thread(target=self._tick).start()".to_owned(),
    ];
    // The method `def`, binding the chain `name`, then writing through it below `block`.
    let method = |lines: &mut Vec<String>, def: &str, name: &str, block: &str, value: &str| {
        lines.extend([String::new(), format!("    def {def}(self):")]);
        lines.push(format!("        {name}0 = self"));
        lines.extend((1..n).map(|i| format!("        {name}{i} = {name}{}", i - 1)));
        let indent = if block.is_empty() {
            "        "
        } else {
            lines.push(format!("        {block}"));
            "            "
        };
        lines.extend((0..n).map(|i| format!("{indent}{name}{i}.a{i} = {value}")));
    };
    method(&mut lines, "_tick", "s", "with self._lock:", "1");
    method(&mut lines, "reset", "r", "", "0");
    let p = Project::new(&format!("bounds_guarded_alias_writes_{n}"));
    p.write("m.py", &(lines.join("\n") + "\n"));
    p
}

/// Thousands of guarded attributes written through a chain of as many names bound to `self`,
/// holding the lock and holding none: the instance each write's receiver copies is read from
/// the function's copy-root table, not walked back along the chain per write.
#[test]
fn guarded_writes_through_a_long_alias_chain_read_each_copy_root_once() {
    let n = 8_000;
    let found = check_linear(n, guarded_alias_writes);
    let reported: Vec<&str> = found
        .iter()
        .filter(|d| d["rule_code"] == "EFF117")
        .map(|d| d["qualname"].as_str().unwrap())
        .collect();
    assert_eq!(reported, vec!["C.reset"; n]);
}

/// `n` classes with nothing in common, each building `self.items`, writing it on a thread holding
/// its own lock, and writing it again with no lock.
fn unrelated_classes_guarding_one_attribute(n: usize) -> Project {
    let mut lines = vec!["import threading".to_owned()];
    for i in 0..n {
        lines.extend(
            [
                "",
                "",
                &format!("class C{i}:"),
                "    def __init__(self):",
                "        self._lock = threading.Lock()",
                "        self.items = []",
                "",
                "    def start(self):",
                "        threading.Thread(target=self._tick).start()",
                "",
                "    def _tick(self):",
                "        with self._lock:",
                "            self.items = self.items + [1]",
                "",
                "    def reset(self):",
                "        self.items = []",
            ]
            .map(str::to_owned),
        );
    }
    let p = Project::new(&format!("bounds_unrelated_guarded_classes_{n}"));
    p.write("m.py", &(lines.join("\n") + "\n"));
    p
}

/// Thousands of classes guarding an attribute of the same name, none related to another: the
/// classes a guarded state is related to are found from its MRO and from the classes holding it
/// in theirs, never by reading the MRO of each class that guards the name. The walks count no
/// steps for it, so the shape holds the reports and the walks around them.
#[test]
fn unrelated_classes_guarding_one_attribute_name_are_not_read_per_state() {
    let n = 2_000;
    let found = check_linear(n, unrelated_classes_guarding_one_attribute);
    let reported: Vec<&str> = found
        .iter()
        .filter(|d| d["rule_code"] == "EFF117")
        .map(|d| d["qualname"].as_str().unwrap())
        .collect();
    let expected: Vec<String> = (0..n).map(|i| format!("C{i}.reset")).collect();
    assert_eq!(reported, expected);
}

/// A project selecting `EFF110` with the module `m` of `lines` after a coroutine `load` using a
/// session one operation at a time.
fn fanout_module(name: &str, lines: Vec<String>) -> Project {
    let mut all = vec![
        "import asyncio".to_owned(),
        String::new(),
        "from sqlalchemy.ext.asyncio import AsyncSession".to_owned(),
        String::new(),
        String::new(),
        "async def load(session: AsyncSession, reader: asyncio.StreamReader):".to_owned(),
        "    await reader.readline()".to_owned(),
        "    return await session.execute(\"select 1\")".to_owned(),
        String::new(),
        String::new(),
    ];
    all.extend(lines);
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\nrequires-python = \">=3.12\"\n\n[tool.heki.lint]\nextend-select = [\"EFF110\"]\n",
    )
    .write("m.py", &(all.join("\n") + "\n"));
    p
}

/// Thousands of fan-outs of one function on one session: whether the session is used before each
/// comes from one dataflow per object, not one per fan-out.
#[test]
fn many_fanouts_of_one_session_decide_it_once() {
    let found = check_linear(2_000, |n| {
        let mut lines = vec![
            "async def run(session: AsyncSession, xs, reader: asyncio.StreamReader):".to_owned(),
        ];
        for _ in 0..n {
            lines.push(
                "    await asyncio.gather(load(session, None), load(session, None))".to_owned(),
            );
        }
        fanout_module(&format!("bounds_many_fanouts_{n}"), lines)
    });
    // The first fan-out can be the session's first operation; after it, every path has used it.
    assert_eq!(
        found.iter().filter(|d| d["rule_code"] == "EFF110").count(),
        1
    );
}

/// Hundreds of fan-outs of one function, each of a comprehension the function builds itself
/// (Python 3.12): what each list holds comes from one scan of the function, not one per fan-out.
/// Each comprehension is a loop the summaries model too, so the count stays where a debug build
/// runs the whole check in a few seconds.
#[test]
fn many_comprehension_fanouts_scan_the_function_once() {
    let found = check_linear(500, |n| {
        let mut lines = vec![
            "async def run(session: AsyncSession, xs, reader: asyncio.StreamReader):".to_owned(),
        ];
        for _ in 0..n {
            lines.push("    await asyncio.gather(*[load(session, x) for x in xs])".to_owned());
        }
        fanout_module(&format!("bounds_many_comprehension_fanouts_{n}"), lines)
    });
    assert_eq!(
        found.iter().filter(|d| d["rule_code"] == "EFF110").count(),
        1
    );
}

/// Thousands of tasks a task group starts in one loop: whether a value is the loop's own comes
/// from one scan of the loop.
#[test]
fn many_tasks_of_one_loop_scan_it_once() {
    let found = check_linear(2_000, |n| {
        let mut lines = vec![
            "async def run(session: AsyncSession, xs, reader: asyncio.StreamReader):".to_owned(),
            "    async with asyncio.TaskGroup() as tg:".to_owned(),
            "        for x in xs:".to_owned(),
        ];
        for i in 0..n {
            lines.push(format!("            r{i} = x.r{i}"));
            lines.push(format!("            tg.create_task(load(r{i}, r{i}))"));
        }
        fanout_module(&format!("bounds_many_tasks_{n}"), lines)
    });
    assert!(found.iter().all(|d| d["rule_code"] != "EFF110"));
}

/// `links` functions in one module, each making `calls` other calls and handing its argument to
/// the next, the last changing it in place, below a function with a read-only parameter.
fn argument_handed_down(links: usize, calls: usize) -> String {
    let other = vec!["g()"; calls].join("; ");
    let mut lines = vec![
        "from collections.abc import Sequence".to_owned(),
        String::new(),
        String::new(),
        "def g():".to_owned(),
        "    pass".to_owned(),
        String::new(),
        String::new(),
        "def entry(xs: Sequence[int]):".to_owned(),
        "    f0(xs)".to_owned(),
    ];
    for i in 0..links - 1 {
        lines.extend([
            String::new(),
            String::new(),
            format!("def f{i}(x):"),
            format!("    {other}; f{}(x)", i + 1),
        ]);
    }
    lines.extend([
        String::new(),
        String::new(),
        format!("def f{}(x):", links - 1),
        "    x.append(1)".to_owned(),
    ]);
    lines.join("\n") + "\n"
}

/// The chain of a parameter's change through twelve thousand functions of one module, each
/// with ten other calls: the walk to the function whose body makes the change indexes the
/// module's calls by caller once, not once per function it passes.
#[test]
fn a_change_handed_down_through_one_module_indexes_its_calls_once() {
    let found = check_linear(12_000, |links| {
        let p = Project::new(&format!("bounds_change_chain_{links}"));
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT110\"]\n",
        )
        .write("m.py", &argument_handed_down(links, 10));
        p
    });
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0]["rule_code"], "MUT110");
    assert_eq!(found[0]["related"].as_array().unwrap().len(), 12_000);
}

/// Eight thousand functions of one module, each handing its read-only parameter to a helper
/// that changes it itself, and to one that hands it to that helper: the reports' chains share
/// one index of the module's calls, and a chain that ends at its first function indexes none.
#[test]
fn many_reports_into_one_module_share_its_index_of_calls() {
    let found = check_linear(8_000, |entries| {
        let mut lines = vec![
            "from collections.abc import Sequence".to_owned(),
            String::new(),
            String::new(),
            "def change(x):".to_owned(),
            "    x.append(1)".to_owned(),
            String::new(),
            String::new(),
            "def relay(x):".to_owned(),
            "    change(x)".to_owned(),
        ];
        for i in 0..entries {
            lines.extend([
                String::new(),
                String::new(),
                format!("def entry{i}(xs: Sequence[int]):"),
                "    change(xs)".to_owned(),
                "    relay(xs)".to_owned(),
            ]);
        }
        let p = Project::new(&format!("bounds_change_chains_into_one_module_{entries}"));
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT110\"]\n",
        )
        .write("m.py", &(lines.join("\n") + "\n"));
        p
    });
    assert_eq!(found.len(), 16_000);
    let hops: Vec<usize> = found
        .iter()
        .map(|d| d["related"].as_array().unwrap().len())
        .collect();
    assert_eq!(hops.iter().filter(|&&n| n == 2).count(), 8_000);
}

/// A package function holding its `__path__` through a chain of merges, each merging the one
/// before with a new read of it and counting an item of it, ending with `end`.
fn path_alias_chain(aliases: usize, end: &str) -> String {
    let mut lines = vec![
        "def scan(flag, x):".to_owned(),
        "    p0 = __path__".to_owned(),
    ];
    for i in 1..=aliases {
        lines.push(format!("    p{i} = p{} if flag else __path__", i - 1));
        lines.push(format!("    c{i} = p{i}.count(x)"));
    }
    lines.push(format!("    {end}"));
    lines.join("\n") + "\n"
}

/// What the uses of a package's `__path__` do to it is decided once per value holding it: a
/// function holding it through as many merges as the IR budget models only reads it, or inserts
/// a directory before its own at the end, which takes `f"pkg.{name}"` outside the project.
#[test]
fn the_values_holding_a_package_path_are_each_decided_once() {
    for reported in [false, true] {
        let found = check_linear(1_500, |aliases| {
            let end = if reported {
                format!("p{aliases}.insert(0, x)")
            } else {
                "return c1".to_owned()
            };
            let p = Project::new(&format!("bounds_package_path_{reported}_{aliases}"));
            p.write(
                "pyproject.toml",
                "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF201\"]\n\n[[tool.heki.effect-boundaries]]\nname = \"env\"\nscopes = [\"probe.*\"]\nforbid = [\"reads-environment\"]\n",
            )
            .write("pkg/__init__.py", &path_alias_chain(aliases, &end))
            .write(
                "probe.py",
                "from importlib import import_module\n\n\ndef load(name):\n    return import_module(f\"pkg.{name}\")\n",
            );
            p
        });
        assert_eq!(
            found.iter().any(|d| d["rule_code"] == "EFF201"),
            reported,
            "{found:?}"
        );
    }
}

/// Functions of one module each merging the `__path__` of two thousand packages through a chain
/// of conditional aliases (`v1 = v0 if flag else requests.p1.__path__`), the first chain starting
/// at a package of the project and inserting a directory before its own at the end.
fn merged_package_paths(functions: usize, packages: usize) -> String {
    let mut lines = vec!["import requests".to_owned(), "import pkg.plug".to_owned()];
    for f in 0..functions {
        let first = if f == 0 {
            "pkg.plug".to_owned()
        } else {
            format!("requests.f{f}_0")
        };
        lines.extend([
            String::new(),
            String::new(),
            format!("def merge{f}(flag):"),
            format!("    v0 = {first}.__path__"),
        ]);
        for i in 1..=packages {
            lines.push(format!(
                "    v{i} = v{} if flag else requests.f{f}_{i}.__path__",
                i - 1
            ));
        }
        lines.push(if f == 0 {
            format!("    v{packages}.insert(0, flag)")
        } else {
            format!("    return len(v{packages})")
        });
    }
    lines.join("\n") + "\n"
}

/// The values holding the paths of many packages are decided once for all of them: each
/// package's values reach every merge after its own, which walked once per package took time
/// quadratic in the packages of a function. The project's package at the head of the first chain
/// is still found changed.
#[test]
fn the_paths_of_many_packages_merged_in_one_function_are_decided_once() {
    let found = check_linear(2_000, |packages| {
        let p = Project::new(&format!("bounds_merged_package_paths_{packages}"));
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF201\"]\n\n[[tool.heki.effect-boundaries]]\nname = \"env\"\nscopes = [\"probe.*\"]\nforbid = [\"reads-environment\"]\n",
        )
        .write("pkg/__init__.py", "")
        .write("pkg/plug/__init__.py", "")
        .write("pkg/boot.py", &merged_package_paths(8, packages))
        .write("clean/__init__.py", "")
        .write(
            "probe.py",
            "from importlib import import_module\n\n\ndef plugin(name):\n    return import_module(f\"pkg.plug.{name}\")\n\n\ndef unrelated(name):\n    return import_module(f\"clean.{name}\")\n",
        );
        p
    });
    assert_eq!(
        found
            .iter()
            .filter(|d| d["rule_code"] == "EFF201")
            .map(|d| d["qualname"].as_str().unwrap())
            .collect::<Vec<_>>(),
        vec!["plugin"]
    );
}

/// `functions` functions of one module, each making one project call.
fn functions_each_calling(functions: usize) -> String {
    let mut lines = vec!["def g(x):".to_owned(), "    return x".to_owned()];
    for i in 0..functions {
        lines.extend([
            String::new(),
            String::new(),
            format!("def call{i}(x):"),
            "    return g(x)".to_owned(),
        ]);
    }
    lines.join("\n") + "\n"
}

/// A function handing the read-only value a `readonly-returns` producer returns to `calls`
/// calls of a function that only reads it, then once to one that changes it.
fn read_only_value_handed_to_calls(calls: usize) -> String {
    let mut lines = vec![
        "def load():".to_owned(),
        "    return [1, 2, 3]".to_owned(),
        String::new(),
        String::new(),
        "def use(xs):".to_owned(),
        "    return len(xs)".to_owned(),
        String::new(),
        String::new(),
        "def grow(xs):".to_owned(),
        "    xs.append(1)".to_owned(),
        String::new(),
        String::new(),
        "def shape():".to_owned(),
        "    values = load()".to_owned(),
    ];
    lines.extend((0..calls).map(|_| "    use(values)".to_owned()));
    lines.push("    grow(values)".to_owned());
    lines.join("\n") + "\n"
}

/// `MUT202` finds the call site of each call instruction in an index of the module's call sites
/// by function and position, built once per module (forty thousand functions each making a
/// call), and the facts a call runs, at the call and where the object it returns is used, once
/// per call target of a function (twenty thousand calls handed one read-only value): neither is
/// scanned again per function or per call. The one call handing the value to a function that
/// changes it is still found.
#[test]
fn call_sites_and_the_facts_they_run_are_looked_up_not_scanned() {
    let found = check_linear(40_000, |functions| {
        let p = Project::new(&format!("bounds_functions_each_calling_{functions}"));
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT202\"]\n",
        )
        .write("m.py", &functions_each_calling(functions));
        p
    });
    assert!(found.is_empty(), "{found:?}");

    let calls = 20_000;
    let found = check_linear(calls, |calls| {
        let p = Project::new(&format!("bounds_read_only_value_handed_to_calls_{calls}"));
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT202\"]\n\n\
             [[tool.heki.readonly-returns]]\nname = \"r\"\nproducers = [\"m.load\"]\n",
        )
        .write("m.py", &read_only_value_handed_to_calls(calls));
        p
    });
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0]["rule_code"], "MUT202");
    assert_eq!(found[0]["line"], calls + 15);
}

/// A function calling `scopes` generator expressions, each reading `Model._given` and calling
/// `Model.peek` of its parameter.
fn guarded_accesses_in_generator_expressions(scopes: usize) -> String {
    let mut lines = vec![
        "class Model:".to_owned(),
        "    def __init__(self):".to_owned(),
        "        self._given = 1".to_owned(),
        String::new(),
        "    def peek(self):".to_owned(),
        "        return 1".to_owned(),
        String::new(),
        String::new(),
        "def shape(xs, out, m: Model):".to_owned(),
    ];
    lines.extend(
        (0..scopes)
            .map(|_| "    out.append(sum(1 for _ in xs if m._given and m.peek()))".to_owned()),
    );
    lines.join("\n") + "\n"
}

/// The generator expressions of a function share one qualname, so each of their call sites runs
/// the reads and calls of all of them. `MUT203` and `MUT204` walk the callers once for the
/// accesses of one function that are reported at the same places, and a report counts the sites
/// of all of them without adding them to each report one by one: three thousand generator
/// expressions take time linear in them. Each call site is still reported, standing for every
/// access.
#[test]
fn guarded_accesses_in_many_generator_expressions_walk_their_callers_once() {
    let found = check_linear(3_000, |scopes| {
        let p = Project::new(&format!(
            "bounds_guarded_accesses_in_generator_expressions_{scopes}"
        ));
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT203\", \"MUT204\"]\n\n\
             [[tool.heki.read-owners]]\nname = \"given\"\ntargets = [\"m.Model._given\"]\n\
             forbidden-readers = [\"m.shape\"]\n\n\
             [[tool.heki.call-owners]]\nname = \"peek\"\ntargets = [\"m.Model.peek\"]\n\
             forbidden-callers = [\"m.shape\"]\n",
        )
        .write("m.py", &guarded_accesses_in_generator_expressions(scopes));
        p
    });
    for code in ["MUT203", "MUT204"] {
        let reports: Vec<&Value> = found.iter().filter(|d| d["rule_code"] == code).collect();
        assert_eq!(reports.len(), 3_000, "{code}");
        assert!(reports.iter().all(|d| d["sites"] == 3_000), "{code}");
    }
}

/// A function binding a long chain of aliases of a class and a long chain of attribute loads
/// from a parameter, then deriving classes from the last of each (`class C0(a8000)`, `class
/// D0(b8000)`): each base is followed along its copies through one table per function and through
/// a bounded number of attribute loads, so the classes of the alias derive from the class and
/// those of the attribute from an unknown base.
#[test]
fn class_statements_deriving_from_long_chains_name_each_base_in_bounded_steps() {
    // 8,000 links and 200 classes at the full size: a walk down the chain per class costs their
    // product.
    let shape = |k: usize| {
        let (links, classes) = (1_000 * k, 25 * k);
        let mut lines = vec![
            "class K:".to_owned(),
            "    pass".to_owned(),
            String::new(),
            String::new(),
            "def build(node):".to_owned(),
            "    a0 = K".to_owned(),
            "    b0 = node".to_owned(),
        ];
        lines.extend((1..=links).map(|i| format!("    a{i} = a{}", i - 1)));
        lines.extend((1..=links).map(|i| format!("    b{i} = b{}.child", i - 1)));
        for i in 0..classes {
            lines.push(format!("    class C{i}(a{links}):"));
            lines.push("        pass".to_owned());
            lines.push(format!("    class D{i}(b{links}):"));
            lines.push("        pass".to_owned());
        }
        lines.push("    return C0(), D0()".to_owned());
        let p = Project::new(&format!("bounds_class_base_chains_{k}"));
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT204\"]\n\n[[tool.heki.call-owners]]\nname = \"home\"\ntargets = [\"m.K\"]\nallowed-callers = [\"m.K.*\"]\n",
        )
        .write("m.py", &(lines.join("\n") + "\n"));
        p
    };
    let found: Vec<String> = check_linear(SCALE, shape)
        .iter()
        .map(|d| d["message"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(
        found,
        vec!["`build` constructs `m.K` outside the call owners of `home`"]
    );
}

/// The project `name` of the module `m.py` of `source`, configured by `config`.
fn module_project(name: &str, config: &str, source: &str) -> Project {
    let p = Project::new(name);
    p.write("pyproject.toml", config).write("m.py", source);
    p
}

/// Hundreds of classes holding a client of one of two classes in an attribute of one name, each
/// storing the second under a test of its own token: the module's stores are indexed once by
/// name and class, not read again for each class asking about its attribute.
#[test]
fn hundreds_of_classes_storing_one_attribute_name_read_the_stores_once() {
    const N: usize = 1_000;
    let source = |n: usize| {
        let mut lines = vec!["import requests".to_owned()];
        for i in 0..n {
            lines.push(format!(
                "\n\nclass Worker{i}:\n    def __init__(self, token: str | None):\n        self.token = token\n        self.client = requests.Session()\n\n    def configure(self):\n        if self.token is not None:\n            self.client = Client()\n\n    async def run(self, url):\n        return self.client.get(url)"
            ));
        }
        lines.push(
            "\n\nclass Client:\n    def get(self, url):\n        return requests.get(url)\n"
                .to_owned(),
        );
        lines.join("\n")
    };
    // The index is no walk with a budget: it is timed.
    let (small_found, found) = timed_linear(N / 10, N, |n| {
        let name = format!("bounds_bound_attribute_stores_{n}");
        let p = module_project(&name, "[project]\nname = \"t\"\n", &source(n));
        let ((_, stdout, _), took) = common::timed(|| p.check(&["--output-format", "json"]));
        let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
        let found = diags.iter().filter(|d| d["rule_code"] == "EFF101").count();
        (found, took)
    });
    // The reports of the classes share their blocking call: the output folds them into one.
    assert_eq!((small_found, found), (1, 1));
}

/// `EFF112` selected on top of the default rules.
const EFF112_CONFIG: &str =
    "[project]\nname = \"t\"\n\n[tool.heki.lint]\nextend-select = [\"EFF112\"]\n";

/// `EFF114` selected on top of the default rules.
const EFF114_CONFIG: &str =
    "[project]\nname = \"t\"\n\n[tool.heki.lint]\nextend-select = [\"EFF114\"]\n";

/// The project `name` of `source` with [`EFF114_CONFIG`], the size in the name.
fn eff114_project(name: &str, n: usize, source: &str) -> Project {
    module_project(&format!("{name}_{n}"), EFF114_CONFIG, source)
}

/// The `EFF112` reports of `heki check` with [`EFF112_CONFIG`] on the module `m.py` of
/// `source(n)`, after checking that its cost grows about linearly from `source(n / SCALE)`
/// ([`check_linear`]).
fn set_order_outputs(name: &str, n: usize, source: impl Fn(usize) -> String) -> usize {
    let found = check_linear(n, |n| {
        module_project(&format!("{name}_{n}"), EFF112_CONFIG, &source(n))
    });
    found.iter().filter(|d| d["rule_code"] == "EFF112").count()
}

const SET_ORDER_HEAD: &str = "import json\nfrom pathlib import Path\n\n\ndef names(table: dict[str, int]) -> set[str]:\n    return set(table)\n\n\n";

/// Many callers use a named key with two definitions. Both bodies and the number of
/// callers grow, so scanning the module or reading the bodies per sort is quadratic.
#[test]
fn a_named_sort_key_is_decided_once_across_its_callers() {
    let source = |n: usize| {
        // Each branch adds a value to the key walk. Repeating it in each caller would
        // multiply the measured step count by the number of callers.
        let mut source = String::from("import json\nimport sys\n");
        for branch in ["if sys.platform == 'win32':", "else:"] {
            let arms: Vec<_> = (0..n)
                .map(|i| format!("(name, {i}) if len(name) == {i} else"))
                .collect();
            source.push_str(&format!(
                "{branch}\n    def rank(name):\n        return {} (name, -1)\n",
                arms.join(" ")
            ));
        }
        for i in 0..n {
            source.push_str(&format!(
                "\ndef emit_{i}(names: set[str]) -> str:\n    return json.dumps(sorted(names, key=rank))\n"
            ));
        }
        source
    };
    assert_eq!(set_order_outputs("shared_named_key", 512, source), 0);
}

/// Every decorator names an import in the outermost factory. All the keys in the
/// innermost function share its order flow budget as they follow the enclosing scopes.
#[test]
fn many_sort_key_decorators_share_the_enclosing_scope_walk_budget() {
    let source = |n: usize| {
        let mut source =
            String::from("import json\ndef factory():\n    from functools import wraps\n");
        let mut indent = String::from("    ");
        for i in 0..16 {
            source.push_str(&format!("{indent}def nested_{i}():\n"));
            indent.push_str("    ");
        }
        source.push_str(&format!("{indent}def emit(names: set[str]):\n"));
        indent.push_str("    ");
        for i in 0..n {
            source.push_str(&format!(
                "{indent}@wraps(str)\n{indent}def rank_{i}(name):\n{indent}    return name\n{indent}print(json.dumps(sorted(names, key=rank_{i})))\n"
            ));
        }
        source
    };
    assert_eq!(set_order_outputs("nested_key_decorators", 256, source), 0);
}

/// One lambda of ten thousand calls ending with its parameter, the key of five thousand sorts
/// written (fewer than the IR budget of their function models): whether it tells every pair
/// apart is decided once for the closure, on one budget of `EFF112 total key` with a tenth of
/// the sorts as with all of them, where deciding it per sort reads the ten thousand calls per
/// sort.
#[test]
fn one_large_key_reused_by_thousands_of_sorts_is_decided_once() {
    const SORTS: usize = 5_000;
    let source = |sorts: usize| {
        let mut lines = vec![SET_ORDER_HEAD.to_owned()];
        lines.push("def keyed(table: dict[str, int], path: Path) -> None:".to_owned());
        let calls = vec!["len(n)"; 10_000].join(", ");
        lines.push(format!("    key = lambda n: ({calls}, n)"));
        let sort = "    path.write_text(json.dumps(sorted(names(table), key=key)))";
        lines.extend((0..sorts).map(|_| sort.to_owned()));
        lines.join("\n") + "\n"
    };
    let decided = |sorts: usize| {
        let name = format!("bounds_order_reused_key_{sorts}");
        let p = module_project(&name, EFF112_CONFIG, &source(sorts));
        let (diags, steps) = check_counted_with(&p, &["--heuristic"]);
        let found = diags.iter().filter(|d| d["rule_code"] == "EFF112").count();
        let key = steps.get(&("EFF112 total key".to_owned(), None));
        (found, key.map_or(0, |s| s.budgets))
    };
    assert_eq!((decided(SORTS / 10), decided(SORTS)), ((0, 1), (0, 1)));
}

/// One sort key of a thousand conditional branches, each a tuple holding the element, the key of
/// a sort written: the walk through the branch values visits each once, and the key tells every
/// pair apart. The same key with a last branch that does not hold the element may tie, and the
/// sort is reported.
#[test]
fn a_key_of_a_thousand_conditional_branches_is_walked_once_each() {
    let source = |last: &'static str| {
        move |n: usize| {
            let mut lines = vec![SET_ORDER_HEAD.to_owned()];
            lines.push("def keyed(table: dict[str, int], path: Path) -> None:".to_owned());
            let branches: Vec<String> = (0..n)
                .map(|i| format!("(n, {i}) if len(n) == {i} else"))
                .collect();
            lines.push(format!("    key = lambda n: {} {last}", branches.join(" ")));
            lines.push("    path.write_text(json.dumps(sorted(names(table), key=key)))".to_owned());
            lines.join("\n") + "\n"
        }
    };
    let total = set_order_outputs("bounds_order_conditional_key", 1_000, source("(n, -1)"));
    let ties = set_order_outputs("bounds_order_conditional_key_tie", 1_000, source("len(n)"));
    assert_eq!((total, ties), (0, 1));
}

/// A chain of four thousand functions each returning what the one below returns, the last a
/// list in a set's order, written at the top: each function's origin comes from its callee's
/// summary once.
#[test]
fn an_order_returned_up_thousands_of_functions_is_decided_once_each() {
    let found = set_order_outputs("bounds_order_returned_up", 4_000, |n| {
        let mut lines = vec![SET_ORDER_HEAD.to_owned()];
        lines.push("def f0(table: dict[str, int]) -> list[str]:".to_owned());
        lines.push("    return [k for k in names(table)]".to_owned());
        for i in 1..n {
            lines.extend([
                String::new(),
                String::new(),
                format!("def f{i}(table: dict[str, int]) -> list[str]:"),
                format!("    return f{}(table)", i - 1),
            ]);
        }
        lines.extend([
            String::new(),
            String::new(),
            "def top(table: dict[str, int], path: Path) -> None:".to_owned(),
            format!("    path.write_text(json.dumps(f{}(table)))", n - 1),
        ]);
        lines.join("\n") + "\n"
    });
    assert_eq!(found, 1);
}

/// A loop over a directory listing printing each entry ten thousand times: the calls working
/// on the entry are found once for the function, not once per print.
#[test]
fn thousands_of_prints_of_one_entry_find_the_work_calls_once() {
    const N: usize = 10_000;
    let name = "bounds_order_progress_lines";
    let source = |n: usize| {
        let mut lines = vec![SET_ORDER_HEAD.to_owned()];
        lines.push("def listing(directory: Path) -> None:".to_owned());
        lines.push("    for p in directory.iterdir():".to_owned());
        lines.extend((0..n).map(|_| "        print(p.name)".to_owned()));
        lines.join("\n") + "\n"
    };
    // The walk budgets do not count this loop: it is timed.
    let (small_found, found) = timed_linear(N / 10, N, |n| {
        let p = module_project(&format!("{name}_{n}"), EFF112_CONFIG, &source(n));
        let ((_, stdout, _), took) = common::timed(|| p.check(&["--output-format", "json"]));
        let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
        let found = diags.iter().filter(|d| d["rule_code"] == "EFF112").count();
        (found, took)
    });
    assert_eq!((small_found, found), (1, 1));
}

/// A value in a set's order handed down four thousand helpers to the one that writes it: each
/// helper's written parameter comes from its callee's summary once.
#[test]
fn an_order_handed_down_thousands_of_helpers_is_decided_once_each() {
    let found = set_order_outputs("bounds_order_handed_down", 4_000, |n| {
        let mut lines = vec![SET_ORDER_HEAD.to_owned()];
        lines.push("def h0(path: Path, data: object) -> None:".to_owned());
        lines.push("    path.write_text(json.dumps(data))".to_owned());
        for i in 1..n {
            lines.extend([
                String::new(),
                String::new(),
                format!("def h{i}(path: Path, data: object) -> None:"),
                format!("    h{}(path, data)", i - 1),
            ]);
        }
        lines.extend([
            String::new(),
            String::new(),
            "def top(table: dict[str, int], path: Path) -> None:".to_owned(),
            format!("    h{}(path, [k for k in names(table)])", n - 1),
        ]);
        lines.join("\n") + "\n"
    });
    assert_eq!(found, 1);
}

/// Twenty thousand unrelated classes in two hundred modules, each keeping a set's order in an
/// attribute of one name, each read and printed by a method of its class: a read looks up its
/// own class and the classes it derives from, never every attribute kept.
#[test]
fn reads_of_thousands_of_attributes_of_one_name_look_up_their_classes() {
    const N: usize = 20_000;
    let name = "bounds_order_kept_attrs";
    // One module of a hundred classes.
    let source = |n: usize| {
        let mut lines = vec![SET_ORDER_HEAD.to_owned()];
        for i in 0..n.min(100) {
            lines.extend([
                format!("class C{i}:"),
                "    def __init__(self, table: dict[str, int]) -> None:".to_owned(),
                "        self.items = [k for k in names(table)]".to_owned(),
                String::new(),
                "    def show(self) -> None:".to_owned(),
                "        print(self.items)".to_owned(),
                String::new(),
                String::new(),
            ]);
        }
        lines.join("\n") + "\n"
    };
    // The walk budgets do not count this loop: it is timed.
    let (small_found, found) = timed_linear(N / 10, N, |n| {
        let p = Project::new(&format!("{name}_{n}"));
        p.write("pyproject.toml", EFF112_CONFIG);
        for m in 0..n / 100 {
            p.write(&format!("m{m}.py"), &source(100));
        }
        let ((_, stdout, _), took) =
            common::timed(|| p.check(&["--select", "EFF112", "--output-format", "json"]));
        let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
        let found = diags.iter().filter(|d| d["rule_code"] == "EFF112").count();
        (found, took)
    });
    assert_eq!((small_found, found), (N / 10, N));
}

/// Five hundred comprehensions over one set (each a loop the summaries model too), each handed
/// to one writer through one list: the flows of one function share their nodes.
#[test]
fn many_comprehensions_over_one_set_share_their_flows() {
    let n = 500;
    let found = set_order_outputs("bounds_many_comprehensions", n, |n| {
        let mut lines = vec![SET_ORDER_HEAD.to_owned()];
        lines.extend([
            "def write(path: Path, parts: list[object]) -> None:".to_owned(),
            "    path.write_text(json.dumps(parts))".to_owned(),
            String::new(),
            String::new(),
            "def top(table: dict[str, int], path: Path) -> None:".to_owned(),
            "    found = names(table)".to_owned(),
            "    parts = []".to_owned(),
        ]);
        for _ in 0..n {
            lines.push("    parts.append([k for k in found])".to_owned());
        }
        lines.push("    write(path, parts)".to_owned());
        lines.join("\n") + "\n"
    });
    assert_eq!(found, n);
}

/// Two thousand calls of a function returning a tuple, the set's order at its second place, each
/// unpacked and both items printed: the reads at a place are found in one pass over the function,
/// each item is a flow of its own, and each call gives one report.
#[test]
fn many_unpacked_tuples_are_read_at_their_places_once_each() {
    let found = set_order_outputs("bounds_many_unpacked_tuples", 2_000, |n| {
        let mut lines = vec![SET_ORDER_HEAD.to_owned()];
        lines.extend([
            "def pair(table: dict[str, int]):".to_owned(),
            "    return len(table), [k for k in names(table)]".to_owned(),
            String::new(),
            String::new(),
            "def top(table: dict[str, int]) -> None:".to_owned(),
        ]);
        for i in 0..n {
            lines.push(format!("    a{i}, b{i} = pair(table)"));
            lines.push(format!("    print(a{i}, b{i})"));
        }
        lines.join("\n") + "\n"
    });
    assert_eq!(found, 2_000);
}

/// Two thousand sorts in a row, each by another key that may tie two elements, between a set's
/// order and the writer: each value of the flow is visited once for the first key on the way,
/// and each key is named once.
#[test]
fn many_tying_sorts_in_a_row_are_followed_once_each() {
    let found = set_order_outputs("bounds_many_tying_sorts", 2_000, |n| {
        let mut lines = vec![SET_ORDER_HEAD.to_owned()];
        lines.extend([
            "def top(table: dict[str, int], path: Path) -> None:".to_owned(),
            "    s0 = [k for k in names(table)]".to_owned(),
        ]);
        for i in 1..=n {
            lines.push(format!(
                "    s{i} = sorted(s{}, key=operator.attrgetter(\"a{i}\"))",
                i - 1
            ));
        }
        lines.push(format!("    path.write_text(json.dumps(s{n}))"));
        format!("import operator\n{}\n", lines.join("\n"))
    });
    assert_eq!(found, 1);
}

/// The `EFF114` reports of `heki check` with [`EFF114_CONFIG`] on the module `m.py` of
/// `source(n)`, after checking that its cost grows about linearly from `source(n / SCALE)`
/// ([`check_linear`]).
fn recursion_handlers(name: &str, n: usize, source: impl Fn(usize) -> String) -> usize {
    let found = check_linear(n, |n| eff114_project(name, n, &source(n)));
    found.iter().filter(|d| d["rule_code"] == "EFF114").count()
}

/// Two thousand `try` statements in one function, each calling into one recursion: each body's
/// blocks are found from one pass over the function, and each clause is walked once.
#[test]
fn many_try_statements_into_one_cycle_are_decided_once_each() {
    let n = 2_000;
    let found = recursion_handlers("bounds_many_try_statements", n, |n| {
        let mut lines = vec![
            "def rec(x):".to_owned(),
            "    return rec(x)".to_owned(),
            String::new(),
            String::new(),
            "def shape(x):".to_owned(),
        ];
        for _ in 0..n {
            lines.extend(
                [
                    "    try:",
                    "        rec(x)",
                    "    except Exception:",
                    "        pass",
                ]
                .map(str::to_owned),
            );
        }
        lines.join("\n") + "\n"
    });
    assert_eq!(found, n);
}

/// Two thousand `try` statements in one function, each calling into one recursion and handing
/// the exception on through a chain of copies and formatting: the values carrying it and the
/// paths through each clause are walked once per clause, within the function's budget.
#[test]
fn many_clauses_handing_the_exception_on_are_decided_once_each() {
    let n = 2_000;
    let found = recursion_handlers("bounds_many_clauses_handing_on", n, |n| {
        let mut lines = vec![
            "def rec(x):".to_owned(),
            "    return rec(x)".to_owned(),
            String::new(),
            String::new(),
            "def shape(x, failures):".to_owned(),
        ];
        for _ in 0..n {
            lines.extend(
                [
                    "    try:",
                    "        rec(x)",
                    "    except Exception as exc:",
                    "        err = exc",
                    "        if x:",
                    "            failures.append(f\"{type(err).__name__}: {err}\")",
                    "        else:",
                    "            failures.append(repr(err))",
                ]
                .map(str::to_owned),
            );
        }
        lines.join("\n") + "\n"
    });
    assert_eq!(found, 0);
}

/// A ring of two thousand base classes, each with a subclass whose override of the method the
/// base method calls on `self` goes on to the next base method, and a handler calling each base
/// method on its subclass: every member is on the cycle only through the overrides, and the
/// ways each member comes back to itself are looked for within visits proportional to the calls
/// of the cycle, past which a member is on it whatever its parameters are.
#[test]
fn members_of_a_ring_the_overrides_close_are_decided_within_a_budget() {
    let n = 2_000;
    let found = check_past_budgets(n, &["call_cycle_members"], |n| {
        let mut lines = Vec::new();
        for k in 0..n {
            lines.extend([
                format!("class B{k}:"),
                "    def run(self, key):".to_owned(),
                "        return self.step(key)".to_owned(),
                String::new(),
                "    def step(self, key):".to_owned(),
                "        return key".to_owned(),
                String::new(),
                String::new(),
                format!("class S{k}(B{k}):"),
                "    def step(self, key):".to_owned(),
                format!("        return nxt{k}(self.peer, key)"),
                String::new(),
                String::new(),
                format!("def nxt{k}(x: B{}, key):", (k + 1) % n),
                "    return x.run(key)".to_owned(),
                String::new(),
                String::new(),
                format!("def call{k}(s: S{k}, key):"),
                "    try:".to_owned(),
                "        return s.run(key)".to_owned(),
                "    except Exception:".to_owned(),
                "        return None".to_owned(),
                String::new(),
                String::new(),
            ]);
        }
        eff114_project(
            "bounds_ring_closed_by_overrides",
            n,
            &(lines.join("\n") + "\n"),
        )
    });
    let reported = found.iter().filter(|d| d["rule_code"] == "EFF114").count();
    assert_eq!(reported, n);
}

/// A call cycle through four thousand functions, each calling the next inside a `try`: the cycle
/// is found once, by the components of the propagation.
#[test]
fn a_cycle_through_thousands_of_functions_is_found_once() {
    let n = 4_000;
    let found = recursion_handlers("bounds_cycle_of_functions", n, |n| {
        let mut lines = Vec::new();
        for i in 0..n {
            lines.extend([
                format!("def f{i}(x):"),
                "    try:".to_owned(),
                format!("        return f{}(x)", (i + 1) % n),
                "    except Exception:".to_owned(),
                "        return None".to_owned(),
                String::new(),
                String::new(),
            ]);
        }
        lines.join("\n") + "\n"
    });
    assert_eq!(found, n);
}

/// A value chosen among a set and hundreds of sorted lists by a chain of branches, then
/// iterated and handed to a writer: whether it is such a set is decided once per value.
#[test]
fn a_phi_of_hundreds_of_branches_is_decided_once() {
    let found = set_order_outputs("bounds_order_phi", 400, |n| {
        let mut lines = vec![SET_ORDER_HEAD.to_owned()];
        lines.extend([
            "def write(path: Path, data: object) -> None:".to_owned(),
            "    path.write_text(json.dumps(data))".to_owned(),
            String::new(),
            String::new(),
            "def top(table: dict[str, int], path: Path, k: int) -> None:".to_owned(),
            "    found = names(table)".to_owned(),
        ]);
        for i in 0..n {
            lines.push(format!("    if k == {i}:"));
            lines.push("        found = sorted(table)".to_owned());
        }
        lines.push("    write(path, [x for x in found])".to_owned());
        lines.join("\n") + "\n"
    });
    assert_eq!(found, 1);
}

/// A loop over a set storing each element as a key of a mapping a thousand times, each store
/// after reads of a thousand other mappings by the same key and of the stored mapping itself by
/// another: whether the key was read from the stored mapping before is looked up by mapping and
/// key, once per store.
#[test]
fn stores_after_reads_by_the_same_key_are_decided_once_each() {
    let found = set_order_outputs("bounds_order_stores", 1_000, |n| {
        let mut lines = vec![SET_ORDER_HEAD.to_owned()];
        lines.extend([
            "def filled(table: dict[str, int], other: dict[str, int], k: str) -> dict:".to_owned(),
            "    fields = {}".to_owned(),
            "    for name in names(table):".to_owned(),
        ]);
        for i in 0..n {
            lines.push(format!("        a{i} = {{}}"));
            lines.push(format!("        x{i} = a{i}[name] if other else fields[k]"));
            lines.push("        fields[name] = other".to_owned());
        }
        lines.extend([
            "    return fields".to_owned(),
            String::new(),
            String::new(),
            "def top(table: dict[str, int], other: dict[str, int], path: Path) -> None:".to_owned(),
            "    path.write_text(json.dumps(filled(table, other, \"k\")))".to_owned(),
        ]);
        lines.join("\n") + "\n"
    });
    assert_eq!(found, 1);
}

/// A lattice thirty levels deep, two functions a level, each calling both of the level below
/// inside a `try`, above a function calling itself (2^30 paths down to it): whether a call
/// reaches the cycle is a join over its callees.
#[test]
fn a_lattice_above_a_cycle_joins_each_call_once() {
    let levels = 30;
    let found = recursion_handlers("bounds_lattice_above_a_cycle", levels, |levels| {
        let mut lines = vec![
            "def bottom(x):".to_owned(),
            "    return bottom(x)".to_owned(),
        ];
        for level in 0..levels {
            let below = if level == 0 {
                vec!["bottom".to_owned()]
            } else {
                vec![format!("a{}", level - 1), format!("b{}", level - 1)]
            };
            for side in ["a", "b"] {
                lines.extend([
                    String::new(),
                    String::new(),
                    format!("def {side}{level}(x):"),
                    "    try:".to_owned(),
                ]);
                lines.extend(below.iter().map(|f| format!("        {f}(x)")));
                lines.extend(["    except Exception:", "        return None"].map(str::to_owned));
            }
        }
        lines.join("\n") + "\n"
    });
    assert_eq!(found, 2 * levels);
}

/// A ladder of `helpers` helpers above a function calling itself, each calling the one below,
/// and as many handlers, each calling one helper inside a `try`, the top one's first or last.
fn ladder_of_helpers(helpers: usize, top_first: bool) -> String {
    let mut lines = vec![
        "def rec(x):".to_owned(),
        "    return rec(x)".to_owned(),
        String::new(),
        String::new(),
        "def h0(x):".to_owned(),
        "    return rec(x)".to_owned(),
    ];
    for i in 1..helpers {
        lines.extend([
            String::new(),
            String::new(),
            format!("def h{i}(x):"),
            format!("    return h{}(x)", i - 1),
        ]);
    }
    let handlers: Vec<usize> = match top_first {
        true => (0..helpers).rev().collect(),
        false => (0..helpers).collect(),
    };
    for i in handlers {
        lines.extend([
            String::new(),
            String::new(),
            format!("def g{i}(x):"),
            "    try:".to_owned(),
            format!("        return h{i}(x)"),
            "    except Exception:".to_owned(),
            "        return None".to_owned(),
        ]);
    }
    lines.join("\n") + "\n"
}

/// A ladder of four thousand helpers above a function calling itself, and as many handlers, in
/// either order ([`ladder_of_helpers`]): each helper's first call down to the cycle is decided
/// once for all the chains through it, and a report lists the first eight calls of its chain
/// (four thousand calls for the top one).
#[test]
fn chains_down_a_ladder_of_helpers_are_walked_once_and_listed_in_part() {
    let n = 4_000;
    for top_first in [false, true] {
        let diags = check_linear(n, |helpers| {
            eff114_project(
                &format!("bounds_ladder_of_helpers_{top_first}"),
                helpers,
                &ladder_of_helpers(helpers, top_first),
            )
        });
        let reports: Vec<&Value> = diags
            .iter()
            .filter(|d| d["rule_code"] == "EFF114")
            .collect();
        assert_eq!(reports.len(), n);
        let related = |d: &Value| d["related"].as_array().unwrap().len();
        assert!(reports.iter().all(|d| related(d) <= 9));
        let top = reports
            .iter()
            .find(|d| d["qualname"] == format!("g{}", n - 1))
            .unwrap();
        assert_eq!(related(top), 9);
        assert!(
            top["message"]
                .as_str()
                .unwrap()
                .contains(&format!("the recursion of `rec` below `h{}`", n - 1))
        );
    }
}

/// A ladder of helpers above a function calling itself, longer than the steps of a small
/// function's budget, and two handlers calling a helper inside a `try`: the walk down from the top
/// helper spends the first handler's budget, which reports nothing and decides no helper, not
/// even its second clause around a direct call of `rec`; the walk from four thousand helpers
/// above the cycle fits the second handler's.
#[test]
fn chains_down_more_helpers_than_the_budget_steps_are_not_reported() {
    let shape = |n: usize| {
        let mut lines = vec![
            "def rec(x):".to_owned(),
            "    return rec(x)".to_owned(),
            String::new(),
            String::new(),
            "def h0(x):".to_owned(),
            "    return rec(x)".to_owned(),
        ];
        for i in 1..n {
            lines.extend([
                String::new(),
                String::new(),
                format!("def h{i}(x):"),
                format!("    return h{}(x)", i - 1),
            ]);
        }
        // The top handler's second clause would be reported: the first spent the budget.
        lines.extend([
            String::new(),
            String::new(),
            "def top(x):".to_owned(),
            "    try:".to_owned(),
            format!("        h{}(x)", n - 1),
            "    except Exception:".to_owned(),
            "        pass".to_owned(),
            "    try:".to_owned(),
            "        return rec(x)".to_owned(),
            "    except Exception:".to_owned(),
            "        return None".to_owned(),
        ]);
        lines.extend([
            String::new(),
            String::new(),
            "def within(x):".to_owned(),
            "    try:".to_owned(),
            format!("        return h{}(x)", 3_999.min(n - 1)),
            "    except Exception:".to_owned(),
            "        return None".to_owned(),
        ]);
        eff114_project(
            "bounds_ladder_past_the_budget",
            n,
            &(lines.join("\n") + "\n"),
        )
    };
    let reported: Vec<Value> = check_past_budgets(4_500, &["EFF114"], shape)
        .into_iter()
        .filter(|d| d["rule_code"] == "EFF114")
        .map(|d| d["qualname"].clone())
        .collect();
    assert_eq!(reported, ["within"]);
}

/// A function calling itself inside a `try` whose clause hands the exception on through a chain
/// of `links` merges: `v = exc`, then `links` times `if c == i:` handing `v` on and setting it to
/// `None`, then `failures.append(v)`. Each merge carries the exception, since the branch bringing
/// `None` to it hands the exception on first. `reads` reads of the exception before the chain
/// are values carrying it, and `tests` tests after the chain are blocks of the clause body.
fn merges_carrying_the_exception(links: usize, reads: usize, tests: usize) -> String {
    let mut lines = vec![
        "def shape(x, failures, c):".to_owned(),
        "    try:".to_owned(),
        "        shape(x, failures, c)".to_owned(),
        "    except Exception as exc:".to_owned(),
        "        v = exc".to_owned(),
    ];
    lines.extend((0..reads).map(|_| "        w = exc.args".to_owned()));
    for i in 0..links {
        lines.extend([
            format!("        if c == {i}:"),
            "            failures.append(v)".to_owned(),
            "            v = None".to_owned(),
        ]);
    }
    for _ in 0..tests {
        lines.extend(["        if c:", "            print()"].map(str::to_owned));
    }
    lines.push("        failures.append(v)".to_owned());
    lines.join("\n") + "\n"
}

/// A clause handing the exception on through a chain of merges, after sixty reads of the
/// exception and before ten tests for each merge ([`merges_carrying_the_exception`]): one
/// fixpoint over the values and the blocks decides every merge, in steps growing with the
/// function, and the clause, handing the exception on, is not reported.
#[test]
fn a_chain_of_merges_carrying_the_exception_is_decided_in_one_fixpoint() {
    let found = check_past_budgets(250, &[], |n| {
        eff114_project(
            "bounds_chain_of_merges",
            n,
            &merges_carrying_the_exception(n, 60 * n, 10 * n),
        )
    });
    let reported = found.iter().filter(|d| d["rule_code"] == "EFF114").count();
    assert_eq!(reported, 0);
}

/// A clause of a tuple of three thousand classes, the last one taking `RecursionError`: each
/// class is looked up in the function's table of definitions, not found by a scan of the block
/// testing the clause.
#[test]
fn a_clause_of_thousands_of_classes_looks_each_up_once() {
    let found = recursion_handlers("bounds_wide_except_tuple", 3_000, |n| {
        let classes = vec!["KeyError"; n].join(", ");
        format!(
            "def rec(x):\n    return rec(x)\n\n\ndef shape(x):\n    try:\n        rec(x)\n    except ({classes}, Exception):\n        pass\n"
        )
    });
    assert_eq!(found, 1);
}

/// `MUT101` selected: the facts of its exact claim are computed (`OptInFacts::kept_values`).
const MUT101_CONFIG: &str = "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT101\"]\n";

/// The functions `MUT101` reports with [`MUT101_CONFIG`] in the module `m.py` of `source(n)`,
/// after checking its cost against that of `source(n / SCALE)`, with the budgets of `owners`
/// spent on the full shape ([`check_past_budgets`]).
fn kept_value_changes(
    name: &str,
    n: usize,
    owners: &[&str],
    source: impl Fn(usize) -> String,
) -> Vec<String> {
    check_past_budgets(n, owners, |n| {
        module_project(&format!("{name}_{n}"), MUT101_CONFIG, &source(n))
    })
    .iter()
    .filter(|d| d["rule_code"] == "MUT101")
    .map(|d| d["qualname"].as_str().unwrap().to_owned())
    .collect()
}

/// A getter repeats a lookup as often as there are subclasses overriding it.
/// Resolving each call separately would copy every overriding class name each time.
#[test]
fn repeated_dict_lookups_check_the_overrides_once() {
    let found = check_linear(1_024, |n| {
        let mut source = String::from("from functools import cached_property\n\n");
        for i in 0..n {
            source.push_str(&format!(
                "class Sub{i}(dict):\n    def get(self, key, default=None):\n        return 42\n\n"
            ));
        }
        source.push_str(
            r#"class Holder:
    def __init__(self, raw: dict[str, int]):
        self.raw = raw

    @cached_property
    def value(self):
"#,
        );
        source.push_str(&"        self.raw.get(\"id\")\n".repeat(n - 1));
        source.push_str(
            r#"        return self.raw.get("id")

    def advance(self):
        self.raw.setdefault("other", 1)
"#,
        );
        module_project(&format!("bounds_dict_lookups_{n}"), MUT101_CONFIG, &source)
    });
    let changes: Vec<_> = found
        .iter()
        .filter(|d| d["rule_code"] == "MUT101")
        .map(|d| d["certainty"].as_str().unwrap())
        .collect();
    assert_eq!(changes, ["heuristic"]);
}

/// The getter calls the inherited get as often as there are classes between its
/// receiver and dict. Each call would scan the entire MRO to find dict again.
#[test]
fn repeated_dict_lookups_through_a_deep_hierarchy_check_the_base_once() {
    let changes = kept_value_changes("bounds_deep_dict_lookups", 512, &[], |n| {
        let mut source =
            String::from("from functools import cached_property\n\nclass C0(dict): pass\n");
        for i in 1..n {
            source.push_str(&format!("class C{i}(C{}): pass\n", i - 1));
        }
        source.push_str(&format!(
            r#"
class Holder:
    def __init__(self, raw: C{}):
        self.raw = raw

    @cached_property
    def value(self):
"#,
            n - 1
        ));
        source.push_str(&"        self.raw.get(\"id\")\n".repeat(n - 1));
        source.push_str(
            r#"        return self.raw.get("id")

    def change_id(self):
        self.raw["id"] = 1

    def change_other(self):
        self.raw["other"] = 1
"#,
        );
        source
    });
    assert_eq!(changes, ["Holder.change_id"]);
}

/// `MUT111` selected with `MUT101`, whose stale writes the readers read after.
const MUT111_CONFIG: &str =
    "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT101\", \"MUT111\"]\n";

/// A class whose `@cached_property` reads an attribute through a chain of 50 `self` helpers, and
/// `subclasses` subclasses of it, each with a method reading the property.
fn subclasses_reading_one_cached_property(subclasses: usize) -> Project {
    let mut lines = vec![
        "from functools import cached_property".to_owned(),
        String::new(),
        String::new(),
        "class Base:".to_owned(),
        "    def __init__(self):".to_owned(),
        "        self.data = []".to_owned(),
        String::new(),
        "    @cached_property".to_owned(),
        "    def prop(self):".to_owned(),
        "        return self._h0()".to_owned(),
        String::new(),
        "    def write(self, data):".to_owned(),
        "        self.data = data".to_owned(),
    ];
    for i in 0..50 {
        lines.push(String::new());
        lines.push(format!("    def _h{i}(self):"));
        lines.push(format!("        return self._h{}()", i + 1));
    }
    lines.extend([
        String::new(),
        "    def _h50(self):".to_owned(),
        "        return len(self.data)".to_owned(),
    ]);
    for j in 0..subclasses {
        lines.extend([
            String::new(),
            String::new(),
            format!("class Sub{j}(Base):"),
            format!("    def read{j}(self):"),
            "        return self.prop".to_owned(),
        ]);
    }
    module_project(
        &format!("bounds_mut111_readers_{subclasses}"),
        MUT111_CONFIG,
        &(lines.join("\n") + "\n"),
    )
}

/// The subclasses reading a cached property bind no name a `self` call in its getter names, so
/// the getter's reads on each of them are one walk ([`subclasses_reading_one_cached_property`]):
/// the walks over cached property reads take as many steps for a thousand subclasses as for ten.
/// A chain and subclasses growing together would measure the overrides of each helper instead,
/// which every call site asks about once.
#[test]
fn a_cached_property_read_in_many_subclasses_is_walked_once() {
    let reads = ("MUT107 hash reads".to_owned(), None);
    let (_, few) = check_counted(&subclasses_reading_one_cached_property(10));
    let (diags, many) = check_counted(&subclasses_reading_one_cached_property(1_000));
    assert_eq!(
        few[&reads].taken, many[&reads].taken,
        "the steps of the walks over cached property reads, at 10 and 1,000 subclasses"
    );
    let rules: Vec<&str> = (diags.iter())
        .map(|d| d["rule_code"].as_str().unwrap())
        .filter(|code| code.starts_with("MUT1"))
        .collect();
    assert_eq!(rules, ["MUT101", "MUT111"], "{diags:#?}");
}

/// The same chain of item lookups is reached both with and without a handler.
#[test]
fn hash_read_paths_with_and_without_a_handler_grow_with_the_helpers() {
    let config = "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT107\"]\n";
    let diags = check_linear(400, |n| {
        let mut code = String::from(
            "class Key:\n    def __init__(self, fallback):\n        self.fallback = fallback\n        self.fields = {}\n\n    def __hash__(self):\n        if self.fallback:\n            try:\n                return self.first()\n            except KeyError:\n                return 0\n        return self.h0()\n\n    def first(self):\n        return self.h0()\n",
        );
        for i in 0..n {
            code.push_str(&format!(
                "\n    def h{i}(self):\n        return self.h{}()\n",
                i + 1
            ));
        }
        code.push_str(&format!(
            "\n    def h{n}(self):\n        return self.fields['id']\n"
        ));
        code.push_str("\n    def fill(self, k):\n        self.fields.setdefault(k, 1)\n");
        module_project(&format!("bounds_hash_handlers_{n}"), config, &code)
    });
    assert_eq!(diags.len(), 1);
    assert_eq!(diags[0]["qualname"], "Key.fill");
}

/// A `@cached_property` reading an attribute through a chain of thousands of `self` helpers,
/// each reading it on every path and calling the next: each helper's reads on every path come
/// from its own callee's summary once, not again along the chain.
#[test]
fn reads_on_every_path_through_a_long_chain_of_self_helpers_are_joined_once() {
    let found = kept_value_changes("bounds_must_read_chain", 3_000, &[], |helpers| {
        let mut lines = vec![
            "from functools import cached_property".to_owned(),
            String::new(),
            String::new(),
            "class C:".to_owned(),
            "    def __init__(self):".to_owned(),
            "        self.a = 0".to_owned(),
            String::new(),
            "    @cached_property".to_owned(),
            "    def p(self):".to_owned(),
            "        return self._h0()".to_owned(),
        ];
        for i in 0..helpers {
            lines.push(String::new());
            lines.push(format!("    def _h{i}(self):"));
            lines.push(format!("        return self.a + self._h{}()", i + 1));
        }
        lines.extend([
            String::new(),
            format!("    def _h{helpers}(self):"),
            "        return self.a".to_owned(),
            String::new(),
            "    def bump(self):".to_owned(),
            "        self.a += 1".to_owned(),
        ]);
        lines.join("\n") + "\n"
    });
    assert_eq!(found, vec!["C.bump"]);
}

/// A method removing a thousand cached entries, each on both sides of a branch, called after a
/// write: the walk for each name goes as far as its branch, so the names walk the function's
/// blocks again and again until its budget is spent. A name the walk leaves undecided is open,
/// which `MUT101` takes as a removal, as it takes one removed on both sides: the call covers the
/// write before it.
#[test]
fn removals_on_every_path_of_many_names_stay_within_the_function_budget() {
    let keeping = "heki_effect::callgraph::returns_keeping";
    let found = kept_value_changes("bounds_removed_names", 1_000, &[keeping], |names| {
        let mut lines = vec![
            "from functools import cached_property".to_owned(),
            String::new(),
            String::new(),
            "class C:".to_owned(),
            "    def __init__(self):".to_owned(),
            "        self.a = 0".to_owned(),
            "        self.flag = False".to_owned(),
            String::new(),
            "    @cached_property".to_owned(),
            "    def p0(self):".to_owned(),
            "        return self.a".to_owned(),
            String::new(),
            "    def reset(self):".to_owned(),
        ];
        for i in 0..names {
            lines.push("        if self.flag:".to_owned());
            lines.push(format!("            self.__dict__.pop(\"p{i}\", None)"));
            lines.push("        else:".to_owned());
            lines.push(format!("            del self.p{i}"));
        }
        lines.extend([
            String::new(),
            "    def bump(self):".to_owned(),
            "        self.a += 1".to_owned(),
            "        self.reset()".to_owned(),
        ]);
        lines.join("\n") + "\n"
    });
    assert!(found.is_empty(), "{found:?}");
}

/// A chain of three thousand `self` helpers, each storing its own name in the instance
/// namespace and calling the next: a helper records a bounded number of stored names, and past
/// that a value stored under any name, so the names do not pile up along the chain. The write
/// after the chain's first call may find a stored value, and is heuristic.
#[test]
fn names_stored_along_a_chain_of_self_helpers_stay_linear() {
    let found = check_linear(3_000, |helpers| {
        let mut lines = vec![
            "from functools import cached_property".to_owned(),
            String::new(),
            String::new(),
            "class C:".to_owned(),
            "    def __init__(self):".to_owned(),
            "        self.a = 0".to_owned(),
            String::new(),
            "    @cached_property".to_owned(),
            "    def p(self):".to_owned(),
            "        return self.a".to_owned(),
        ];
        for i in 0..helpers {
            lines.push(String::new());
            lines.push(format!("    def _s{i}(self):"));
            lines.push(format!("        self.__dict__[\"f{i}\"] = 0"));
            lines.push(format!("        self._s{}()", i + 1));
        }
        lines.extend([
            String::new(),
            format!("    def _s{helpers}(self):"),
            "        pass".to_owned(),
            String::new(),
            "    def bump(self):".to_owned(),
            "        self._s0()".to_owned(),
            "        self.a += 1".to_owned(),
        ]);
        module_project(
            &format!("bounds_stored_chain_{helpers}"),
            MUT101_CONFIG,
            &(lines.join("\n") + "\n"),
        )
    });
    let reports: Vec<(&str, &str)> = (found.iter())
        .filter(|d| d["rule_code"] == "MUT101")
        .map(|d| {
            (
                d["qualname"].as_str().unwrap(),
                d["certainty"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(reports, [("C.bump", "heuristic")]);
}

/// A getter reading a thousand constant keys of one attribute, on alternating sides of
/// branches: each key's reads are asked together once, and past the function's budget nothing
/// is established.
#[test]
fn reads_on_every_path_of_many_keys_stay_within_the_function_budget() {
    let path_facts = "heki_effect::summary::Extractor::path_facts";
    let found = kept_value_changes("bounds_must_read_keys", 1_000, &[path_facts], |keys| {
        let mut lines = vec![
            "from functools import cached_property".to_owned(),
            String::new(),
            String::new(),
            "class C:".to_owned(),
            "    def __init__(self):".to_owned(),
            "        self.d = {}".to_owned(),
            "        self.flag = False".to_owned(),
            String::new(),
            "    @cached_property".to_owned(),
            "    def p(self):".to_owned(),
            "        total = 0".to_owned(),
        ];
        for i in 0..keys {
            lines.push("        if self.flag:".to_owned());
            lines.push(format!("            total += self.d[\"k{i}\"]"));
            lines.push("        else:".to_owned());
            lines.push(format!("            total -= self.d[\"k{i}\"]"));
        }
        lines.extend([
            "        return total".to_owned(),
            String::new(),
            "    def put(self, value):".to_owned(),
            "        self.d[\"k0\"] = value".to_owned(),
        ]);
        lines.join("\n") + "\n"
    });
    assert_eq!(found, vec!["C.put"]);
}

/// A writer counting through thousands of branches after its write, each merging two
/// arithmetic results of the one before: whether an operator's operand is a builtin value the
/// function built is decided once per variable for the whole function, not by a walk back
/// through the merges per operator.
#[test]
fn built_values_after_a_write_are_decided_once_per_variable() {
    let found = kept_value_changes("bounds_built_values", 1_000, &[], |branches| {
        let mut lines = vec![
            "from functools import cached_property".to_owned(),
            String::new(),
            String::new(),
            "class C:".to_owned(),
            "    def __init__(self):".to_owned(),
            "        self.a = 0".to_owned(),
            "        self.flag = False".to_owned(),
            String::new(),
            "    @cached_property".to_owned(),
            "    def p(self):".to_owned(),
            "        return self.a".to_owned(),
            String::new(),
            "    def bump(self):".to_owned(),
            "        self.a = 1".to_owned(),
            "        total = 0".to_owned(),
        ];
        for _ in 0..branches {
            lines.push("        if self.flag:".to_owned());
            lines.push("            total = total + 1".to_owned());
            lines.push("        else:".to_owned());
            lines.push("            total = -total".to_owned());
        }
        lines.push("        return None".to_owned());
        lines.join("\n") + "\n"
    });
    assert_eq!(found, vec!["C.bump"]);
}

/// A writer building a dict display of tens of thousands of keys after its write, each hashed:
/// what the keys' special methods may run, and whether the other operands an implementation
/// would be handed are inert, are decided once per key, not again per pair of keys.
#[test]
fn special_methods_of_a_large_display_after_a_write_are_decided_once_per_key() {
    let diagnostics = check_past_budgets(20_000, &[], |keys| {
        let entries: Vec<String> = (0..keys).map(|i| format!("\"k{i}\": {i}")).collect();
        let source = format!(
            "from functools import cached_property\n\n\nclass C:\n    def __init__(self):\n        \
             self.a = 0\n\n    @cached_property\n    def p(self):\n        return self.a\n\n    \
             def bump(self):\n        self.a = 1\n        table = {{{}}}\n        return table\n",
            entries.join(", ")
        );
        module_project(
            &format!("bounds_large_display_{keys}"),
            MUT101_CONFIG,
            &source,
        )
    });
    let found: Vec<(String, String)> = diagnostics
        .iter()
        .filter(|d| d["rule_code"] == "MUT101")
        .map(|d| {
            (
                d["qualname"].as_str().unwrap().to_owned(),
                d["certainty"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    assert_eq!(found, vec![("C.bump".to_owned(), "exact".to_owned())]);
}

/// A writer making thousands of project calls and library calls after its write: whether a
/// callable a library call is handed has a site of its own is looked up once per argument, not
/// by a scan of every site of the function (which took time quadratic in its calls).
#[test]
fn library_calls_after_a_write_look_up_handed_callables_once() {
    let found = kept_value_changes("bounds_handed_callables", 4_000, &[], |calls| {
        let mut lines = vec![
            "from functools import cached_property".to_owned(),
            String::new(),
            String::new(),
            "def helper(x):".to_owned(),
            "    return x".to_owned(),
            String::new(),
            String::new(),
            "class C:".to_owned(),
            "    def __init__(self):".to_owned(),
            "        self.d = {}".to_owned(),
            String::new(),
            "    @cached_property".to_owned(),
            "    def p(self):".to_owned(),
            "        return self.d[\"k\"]".to_owned(),
            String::new(),
            "    def put(self, value):".to_owned(),
            "        self.d[\"k\"] = value".to_owned(),
        ];
        for _ in 0..calls {
            lines.push("        helper(value)".to_owned());
            lines.push("        len(value)".to_owned());
        }
        lines.join("\n") + "\n"
    });
    assert_eq!(found, ["C.put"]);
}

/// The parameters `p0, p1, ...` of a function of `params` parameters.
fn parameters(params: usize) -> String {
    (0..params)
        .map(|i| format!("p{i}"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// A function constructing an object and writing its attribute, then handing thousands of its
/// parameters to a project helper: the construction walk takes a step per value it is asked
/// about, each parameter too, and past its budget no object is known to be new, so the write is
/// reported. With a few parameters the write constructs its object and is allowed. The contract
/// judges the functions code hands on as values (`unresolved = "unique"`, its default), so the
/// references of the call's thousands of arguments pass their budget too.
#[test]
fn objects_past_the_construction_budget_are_not_new() {
    let shape = |params: usize| {
        let ps = parameters(params);
        let p = Project::new(&format!("bounds_construction_{params}"));
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT201\"]\n\n\
             [[tool.heki.write-owners]]\nname = \"attrs\"\ntargets = [\"m.Model.attr\"]\n\
             allowed-writers = [\"m.Model.*\"]\n",
        )
        .write(
            "m.py",
            &format!(
                "class Model:\n    def __init__(self):\n        self.attr = 0\n\n\n\
                 def keep(*items):\n    return items\n\n\n\
                 def build({ps}):\n    m = Model()\n    m.attr = 1\n    keep({ps})\n    return m\n"
            ),
        );
        p
    };
    let writes = |found: &[Value]| found.iter().filter(|d| d["rule_code"] == "MUT201").count();
    assert_eq!(writes(&check(&shape(8))), 0);
    let owners = ["construction::Recorder", "summary::reference_sites"];
    let found = check_past_budgets(4_096, &owners, shape);
    assert_eq!(writes(&found), 1);
}

/// A function constructing an object, handing it to hundreds of project helpers, each call
/// under its own `if`, then writing its attribute: the data flow of what may keep the object
/// holds, at each block, the objects handed to every helper before it, so it grows with the
/// blocks times the helpers and passes the budget, and the write is reported. With a few
/// helpers it constructs its object and is allowed.
#[test]
fn objects_handed_to_many_helpers_pass_the_construction_budget() {
    let shape = |helpers: usize| {
        let mut lines = vec![
            "class Model:".to_owned(),
            "    def __init__(self):".to_owned(),
            "        self.attr = 0".to_owned(),
        ];
        for i in 0..helpers {
            lines.push(format!("def keep{i}(m):"));
            lines.push("    return 1".to_owned());
        }
        lines.push("def build(flags):".to_owned());
        lines.push("    m = Model()".to_owned());
        for i in 0..helpers {
            lines.push(format!("    if flags[{i}]:"));
            lines.push(format!("        keep{i}(m)"));
        }
        lines.push("    m.attr = 1".to_owned());
        lines.push("    return m".to_owned());
        let p = Project::new(&format!("bounds_construction_helpers_{helpers}"));
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT201\"]\n\n\
             [[tool.heki.write-owners]]\nname = \"attrs\"\ntargets = [\"m.Model.attr\"]\n\
             allowed-writers = [\"m.Model.*\"]\n",
        )
        .write("m.py", &(lines.join("\n") + "\n"));
        p
    };
    let writes = |found: &[Value]| found.iter().filter(|d| d["rule_code"] == "MUT201").count();
    assert_eq!(writes(&check(&shape(64))), 0);
    let found = check_past_budgets(512, &["construction::Recorder"], shape);
    assert_eq!(writes(&found), 1);
}

/// A function linking two new objects into each other, writing one, then keeping thousands of
/// values read out of them, each a phi of the one before and an attribute of it: the values a
/// kept value may have been read out of are walked once per value, so the walk grows with the
/// function; the write before the keeps constructs its object and is allowed, the one after them
/// is reported.
#[test]
fn values_read_out_of_linked_objects_are_walked_once() {
    let shape = |reads: usize| {
        let mut lines = vec![
            "class Model:".to_owned(),
            "    def __init__(self):".to_owned(),
            "        self.attr = 0".to_owned(),
            "        self.peer = None".to_owned(),
            "KEPT = []".to_owned(),
            "def build(flags):".to_owned(),
            "    m, other = Model(), Model()".to_owned(),
            "    m.peer = other".to_owned(),
            "    other.peer = m".to_owned(),
            "    m.attr = 1".to_owned(),
            "    x = m".to_owned(),
        ];
        for i in 0..reads {
            lines.push(format!("    if flags[{i}]:"));
            lines.push("        x = x.peer".to_owned());
            lines.push("    KEPT.append(x)".to_owned());
        }
        lines.push("    m.attr = 2".to_owned());
        lines.push("    return m".to_owned());
        let p = Project::new(&format!("bounds_construction_links_{reads}"));
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT201\"]\n\n\
             [[tool.heki.write-owners]]\nname = \"attrs\"\ntargets = [\"m.Model.attr\"]\n\
             allowed-writers = [\"m.Model.*\"]\n",
        )
        .write("m.py", &(lines.join("\n") + "\n"));
        p
    };
    let writes = |found: &[Value]| found.iter().filter(|d| d["rule_code"] == "MUT201").count();
    assert_eq!(writes(&check(&shape(8))), 1);
    assert_eq!(writes(&check_linear(2_048, shape)), 1);
}

/// A constructor making thousands of lists behind as many branches, and a function storing a
/// new object into the list of another thousands of times, each under a branch beside a write of
/// another attribute: the constructor's lists are decided once per attribute, and each store and
/// write once, so the work grows with the functions; the write before the list is kept constructs
/// its object and is allowed, the one after it is reported.
#[test]
fn stores_into_containers_a_constructor_made_are_decided_once() {
    let shape = |stores: usize| {
        let mut lines = vec![
            "class Model:".to_owned(),
            "    def __init__(self, flags):".to_owned(),
            "        self.attr = 0".to_owned(),
            "        self.kids = []".to_owned(),
        ];
        for i in 0..stores {
            lines.push(format!("        if flags[{i}]:"));
            lines.push(format!("            self.x{i} = 0"));
            lines.push(format!("        self.c{i} = []"));
        }
        lines.extend([
            "KEPT = []".to_owned(),
            "def build(flags):".to_owned(),
            "    m, p = Model(flags), Model(flags)".to_owned(),
        ]);
        for i in 0..stores {
            lines.push(format!("    if flags[{i}]:"));
            lines.push("        m.kids.append(p)".to_owned());
            lines.push(format!("        m.y{i} = {i}"));
        }
        lines.extend([
            "    p.attr = 1".to_owned(),
            "    KEPT.append(m.kids)".to_owned(),
            "    p.attr = 2".to_owned(),
            "    return m".to_owned(),
        ]);
        let p = Project::new(&format!("bounds_construction_containers_{stores}"));
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT201\"]\n\n\
             [[tool.heki.write-owners]]\nname = \"attrs\"\ntargets = [\"m.Model.attr\"]\n\
             allowed-writers = [\"m.Model.*\"]\n",
        )
        .write("m.py", &(lines.join("\n") + "\n"));
        p
    };
    let writes = |found: &[Value]| found.iter().filter(|d| d["rule_code"] == "MUT201").count();
    assert_eq!(writes(&check(&shape(8))), 1);
    assert_eq!(writes(&check_linear(2_048, shape)), 1);
}

/// Constructions of a class whose `__init__`, through a base's that `super().__init__()`
/// reaches, hands the instance to a helper, under each of thousands of branches: what a
/// construction of the class keeps of its instance is decided once for the function, and each
/// construction hands its object to the one `__init__`, so the work grows with the function; the
/// write before the object is kept constructs it and is allowed, the one after it is reported.
#[test]
fn constructions_handing_their_instance_on_are_decided_once() {
    let shape = |branches: usize| {
        let mut lines: Vec<String> = [
            "class Base:",
            "    def __init__(self):",
            "        self.attr = 0",
            "        self.setup()",
            "    def setup(self):",
            "        self.ready = True",
            "class Model(Base):",
            "    def __init__(self):",
            "        super().__init__()",
            "KEPT = []",
            "def build(flags):",
            "    m = Model()",
        ]
        .map(str::to_owned)
        .into();
        for i in 0..branches {
            lines.push(format!("    if flags[{i}]:"));
            lines.push(format!("        m.y{i} = Model()"));
        }
        lines.extend([
            "    m.attr = 1".to_owned(),
            "    KEPT.append(m)".to_owned(),
            "    m.attr = 2".to_owned(),
            "    return m".to_owned(),
        ]);
        let p = Project::new(&format!("bounds_construction_hands_on_{branches}"));
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT201\"]\n\n\
             [[tool.heki.write-owners]]\nname = \"attrs\"\ntargets = [\"m.Base.attr\"]\n\
             allowed-writers = [\"m.Base.*\"]\n",
        )
        .write("m.py", &(lines.join("\n") + "\n"));
        p
    };
    let writes = |found: &[Value]| found.iter().filter(|d| d["rule_code"] == "MUT201").count();
    assert_eq!(writes(&check(&shape(8))), 1);
    assert_eq!(writes(&check_linear(2_048, shape)), 1);
}

/// A constructor binding a list to an attribute through a chain of thousands of names, each
/// bound to the one before: the walk from the store back to the list visits each copy once, on
/// the constructor's budget, so the list is still the instance's own and the write before it is
/// kept is allowed, the one after it reported.
#[test]
fn containers_bound_through_long_alias_chains_are_walked_once() {
    let shape = |aliases: usize| {
        let mut lines = vec![
            "class Model:".to_owned(),
            "    def __init__(self):".to_owned(),
            "        self.attr = 0".to_owned(),
            "        k0 = []".to_owned(),
        ];
        lines.extend((1..=aliases).map(|i| format!("        k{i} = k{}", i - 1)));
        lines.extend([
            format!("        self.kids = k{aliases}"),
            "KEPT = []".to_owned(),
            "def build():".to_owned(),
            "    m, p = Model(), Model()".to_owned(),
            "    m.kids.append(p)".to_owned(),
            "    p.attr = 1".to_owned(),
            "    KEPT.append(m.kids)".to_owned(),
            "    p.attr = 2".to_owned(),
            "    return m".to_owned(),
        ]);
        let p = Project::new(&format!("bounds_construction_alias_chain_{aliases}"));
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT201\"]\n\n\
             [[tool.heki.write-owners]]\nname = \"attrs\"\ntargets = [\"m.Model.attr\"]\n\
             allowed-writers = [\"m.Model.*\"]\n",
        )
        .write("m.py", &(lines.join("\n") + "\n"));
        p
    };
    let writes = |found: &[Value]| found.iter().filter(|d| d["rule_code"] == "MUT201").count();
    assert_eq!(writes(&check(&shape(8))), 1);
    assert_eq!(writes(&check_linear(4_096, shape)), 1);
}

/// A function of thousands of parameters a nested function captures: the walk to the values
/// that may be grown starts from each captured variable, and past its budget anything may be
/// grown, so the module list the function reads is no constant, and another function's query
/// per item of it is reported. With a few parameters the list keeps its size.
#[test]
fn values_past_the_budget_of_the_grown_variables_may_be_grown() {
    let shape = |params: usize| {
        let ps = parameters(params);
        let p = Project::new(&format!("bounds_grown_variables_{params}"));
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF103\"]\n",
        )
        .write(
            "m.py",
            &format!(
                "import sqlite3\n\nSTATUS = [\"a\", \"b\"]\n\n\n\
                 def query(conn: sqlite3.Connection):\n    for s in STATUS:\n        \
                 conn.execute(\"SELECT ?\", (s,))\n\n\n\
                 def build({ps}):\n    def inner():\n        return ({ps})\n    \
                 return inner, STATUS[0]\n"
            ),
        );
        p
    };
    let queries = |found: &[Value]| -> Vec<(String, u64)> {
        (found.iter())
            .map(|d| {
                (
                    common::tiered_code(d).to_owned(),
                    d["line"].as_u64().unwrap(),
                )
            })
            .collect()
    };
    assert_eq!(queries(&check(&shape(8))), []);
    let grown_vars = "heki_ir::facts::FnIndex::grown_vars";
    let found = check_past_budgets(6_000, &[grown_vars], shape);
    assert_eq!(queries(&found), [("EFF103 [heuristic]".to_owned(), 8)]);
}

/// Open premises along shared chains are decided once per call: thousands of `async def`s each
/// reach a sleep through the same chain of hundreds of helpers, none of which makes the next
/// call on every return. Each report walks only its own chain, and each call on it is looked up
/// and explained once for all of them.
#[test]
fn open_premises_along_shared_chains_are_explained_once_per_call() {
    // A chain of 200 helpers and 4,000 handlers at the full size: a walk of the chain per report
    // costs their product.
    let shape = |k: usize| {
        let (depth, handlers) = (25 * k, 500 * k);
        let mut lines = vec![
            "import time".to_owned(),
            String::new(),
            "def helper0(flag):".to_owned(),
            "    if flag:".to_owned(),
            "        return None".to_owned(),
            "    time.sleep(1)".to_owned(),
        ];
        for i in 1..depth {
            lines.push(format!("def helper{i}(flag):"));
            lines.push(format!("    helper{}(flag)", i - 1));
        }
        for j in 0..handlers {
            lines.push(format!("async def handler{j}(flag):"));
            lines.push(format!("    helper{}(flag)", depth - 1));
        }
        let p = Project::new(&format!("bounds_open_premises_chains_{k}"));
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF101\"]\n",
        )
        .write("m.py", &(lines.join("\n") + "\n"));
        p
    };
    check_linear(SCALE, shape);
    let out = heki_json(
        &shape(SCALE),
        &["dump-open-premises", "--extend-select", "EFF101", "."],
    );
    let reports = out["reports"].as_array().unwrap();
    assert_eq!(reports.len(), 4000);
    assert_eq!(
        reports[0]["open_premises"][0]["cause"],
        json!("not-made-on-every-return")
    );
}

/// The open premises of many heuristic reports in one function are explained within budgets
/// proportional to it: hundreds of joins of one outer loop (`OPT113`) share one explanation
/// budget, as do a hundred accumulators reset on a path (`DATA101`), and hundreds of changes
/// of values that are a cached function's result on some paths only (`MUT114`) look the cached
/// function up in one table of the function's callees.
#[test]
fn open_premises_of_many_reports_in_one_function_are_explained_within_its_budgets() {
    // 400 joins, 100 accumulators, and 400 changes at the full size.
    let sizes = |k: usize| (50 * k, 100 * k / SCALE, 50 * k);
    let shape = |k: usize| {
        let (joins, accumulators, changes) = sizes(k);
        let mut lines = vec![
            "import functools".to_owned(),
            "import numpy as np".to_owned(),
        ];
        lines.push("def join(lefts, rights):".to_owned());
        lines.push("    out = []".to_owned());
        lines.push("    for a in lefts:".to_owned());
        for i in 0..joins {
            lines.push(format!("        for b{i} in rights:"));
            lines.push(format!("            if a.key == b{i}.key:"));
            lines.push("                out.append(a)".to_owned());
        }
        lines.push("    return out".to_owned());
        lines.push("def build(items: list[str]):".to_owned());
        for i in 0..accumulators {
            lines.push(format!("    acc{i} = np.array([])"));
        }
        lines.push("    for c in items:".to_owned());
        for i in 0..accumulators {
            lines.push(format!("        acc{i} = np.append(acc{i}, c)"));
            lines.push(format!("        if c == \"{i}\":"));
            lines.push(format!("            acc{i} = np.array([])"));
        }
        lines.push("    return acc0".to_owned());
        lines.push("@functools.lru_cache(maxsize=None)".to_owned());
        lines.push("def table(name) -> list[str]:".to_owned());
        lines.push("    return [name, \"id\"]".to_owned());
        lines.push("def use(name, flag):".to_owned());
        for i in 0..changes {
            lines.push(format!("    r{i} = table(name) if flag else []"));
            lines.push(format!("    r{i}.append(\"x\")"));
        }
        lines.push("    return None".to_owned());
        let p = Project::new(&format!("bounds_open_premises_one_function_{k}"));
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"OPT113\", \"DATA101\", \"MUT114\"]\n",
        )
        .write("m.py", &(lines.join("\n") + "\n"));
        p
    };
    check_linear(SCALE, shape);
    let out = heki_json(
        &shape(SCALE),
        &[
            "dump-open-premises",
            "--extend-select",
            "OPT113,DATA101,MUT114",
            ".",
        ],
    );
    let (joins, accumulators, changes) = sizes(SCALE);
    let reports = out["reports"].as_array().unwrap();
    let count = |rule: &str, cause: &str| {
        reports
            .iter()
            .filter(|r| {
                r["rule"] == rule
                    && r["open_premises"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|o| o["cause"] == cause)
            })
            .count()
    };
    assert_eq!(count("OPT113", "item-type-unknown"), joins);
    assert_eq!(count("DATA101", "reset-on-a-path"), accumulators);
    assert_eq!(count("MUT114", "not-the-result-on-every-path"), changes);
}

/// A function binding names each to an item of the one before (`e = e["k"]`) five thousand deep,
/// each changed in place, under a `mutates-params` boundary: which parameter's items each changed
/// object may be is decided once per value, not by a walk back up the chain at every change.
#[test]
fn changes_down_a_long_item_chain_decide_each_element_once() {
    let shape = |links: usize| {
        let mut lines = vec!["def walk(p):".to_owned(), "    e = p".to_owned()];
        for i in 0..links {
            lines.push("    e = e[\"k\"]".to_owned());
            lines.push(format!("    e.append({i})"));
        }
        let p = Project::new(&format!("bounds_element_chain_{links}"));
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[[tool.heki.effect-boundaries]]\nname = \"pure\"\nscopes = [\"m.*\"]\nforbid = [\"mutates-params\"]\n",
        )
        .write("m.py", &(lines.join("\n") + "\n"));
        p
    };
    let found: Vec<u64> = check_linear(5_000, shape)
        .iter()
        .filter(|d| d["rule_code"] == "EFF201")
        .map(|d| d["line"].as_u64().unwrap())
        .collect();
    assert_eq!(found, vec![1]);
}

/// A scope under a `mutates-params` boundary calling two thousand helpers in turn before handing
/// its parameter to the last of them, each helper handing its own to the one before, the first
/// changing it: the calls are found in the scope's order, against the order the parameter flows
/// in. Which scope parameter each helper's parameters hold is joined from the calls into it, a
/// helper visited again only when what it is handed grows, not in passes over every call until
/// nothing changes.
#[test]
fn parameter_changes_down_a_chain_found_in_reverse_are_joined_once() {
    let shape = |helpers: usize| {
        let mut lines = vec!["def h0(x):".to_owned(), "    x.append(1)".to_owned()];
        for i in 1..=helpers {
            lines.push(format!("def h{i}(x=None):"));
            lines.push(format!("    h{}(x)", i - 1));
        }
        lines.push("def entry(p):".to_owned());
        lines.extend((0..helpers).map(|i| format!("    h{i}()")));
        lines.push(format!("    h{helpers}(p)"));
        let p = Project::new(&format!("bounds_reversed_param_chain_{helpers}"));
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF201\"]\n\n[[tool.heki.effect-boundaries]]\nname = \"pure\"\nscopes = [\"m.entry\"]\nforbid = [\"mutates-params\"]\n",
        )
        .write("m.py", &(lines.join("\n") + "\n"));
        p
    };
    let found: Vec<String> = check_linear(2_000, shape)
        .iter()
        .filter(|d| d["rule_code"] == "EFF201")
        .map(|d| d["qualname"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(found, vec!["entry"]);
}

/// A scope under a `mutates-params` boundary changing its parameter and calling a helper, then a
/// thousand parameterless functions each calling that helper: a caller handing on no parameter
/// holds no fact, so the helper is not visited again for each of them, and the scope's own change
/// is reported.
#[test]
fn many_callers_handing_on_no_parameter_leave_a_scopes_change_reported() {
    let shape = |callers: usize| {
        let mut lines = vec![
            "def sink():".to_owned(),
            "    pass".to_owned(),
            "def entry(p):".to_owned(),
            "    p.append(1)".to_owned(),
            "    sink()".to_owned(),
        ];
        lines.extend((0..callers).map(|i| format!("    c{i}()")));
        for i in 0..callers {
            lines.push(format!("def c{i}():"));
            lines.push("    sink()".to_owned());
        }
        let p = Project::new(&format!("bounds_callers_handing_no_parameter_{callers}"));
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF201\"]\n\n[[tool.heki.effect-boundaries]]\nname = \"pure\"\nscopes = [\"m.entry\"]\nforbid = [\"mutates-params\"]\n",
        )
        .write("m.py", &(lines.join("\n") + "\n"));
        p
    };
    let found: Vec<String> = check_linear(1_000, shape)
        .iter()
        .filter(|d| d["rule_code"] == "EFF201")
        .map(|d| d["qualname"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(found, vec!["entry"]);
}

/// A function writing an invalidation target four thousand times, each write followed by a call
/// of a helper that announces nothing (`MUT208`): what the calls after a write announce is
/// answered once per call site along the chain of next calls, not walked to the end again for
/// each write.
#[test]
fn writes_before_many_calls_follow_the_calls_after_them_once() {
    let shape = |writes: usize| {
        let mut lines = vec![
            "class Model:".to_owned(),
            "    def __init__(self):".to_owned(),
            "        self.value = 0".to_owned(),
            "def helper():".to_owned(),
            "    pass".to_owned(),
            "def notify():".to_owned(),
            "    pass".to_owned(),
            "def touch(model: Model):".to_owned(),
        ];
        for i in 0..writes {
            lines.push(format!("    model.value = {i}"));
            lines.push("    helper()".to_owned());
        }
        let p = Project::new(&format!("bounds_writes_before_calls_{writes}"));
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT208\"]\n\n[[tool.heki.invalidation]]\nname = \"m\"\ntargets = [\"Model.value\"]\ninvalidators = [\"m.notify\"]\n",
        )
        .write("m.py", &(lines.join("\n") + "\n"));
        p
    };
    let found = check_linear(4_000, shape);
    assert_eq!(
        found.iter().filter(|d| d["rule_code"] == "MUT208").count(),
        4_000
    );
}

/// A loop over two thousand `if` statements, each writing an invalidation target and calling a
/// helper, every other one announcing the write (`MUT208`): what every path from a point
/// announces is a data flow over the blocks, and the next call on every path comes from the
/// post-dominators, each block visited a bounded number of times. The writes announced on no
/// path past them are reported.
#[test]
fn writes_under_many_branches_of_a_loop_decide_each_block_a_few_times() {
    // The source, and the lines of the writes no `notify()` follows.
    let source = |writes: usize| {
        let mut lines = vec![
            "class Model:".to_owned(),
            "    def __init__(self):".to_owned(),
            "        self.value = 0".to_owned(),
            "def helper():".to_owned(),
            "    pass".to_owned(),
            "def notify():".to_owned(),
            "    pass".to_owned(),
            "def touch(model: Model, items):".to_owned(),
            "    for i in items:".to_owned(),
        ];
        let mut unannounced = Vec::new();
        for i in 0..writes {
            lines.push(format!("        if i == {i}:"));
            lines.push(format!("            model.value = {i}"));
            if i % 2 == 0 {
                lines.push("            helper()".to_owned());
                lines.push("            notify()".to_owned());
            } else {
                unannounced.push(lines.len() as u64);
                lines.push("            helper()".to_owned());
            }
        }
        (lines.join("\n") + "\n", unannounced)
    };
    let shape = |writes: usize| {
        let p = Project::new(&format!("bounds_writes_under_branches_{writes}"));
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT208\"]\n\n[[tool.heki.invalidation]]\nname = \"m\"\ntargets = [\"Model.value\"]\ninvalidators = [\"m.notify\"]\n",
        )
        .write("m.py", &source(writes).0);
        p
    };
    let found: Vec<u64> = check_linear(2_000, shape)
        .iter()
        .filter(|d| d["rule_code"] == "MUT208")
        .map(|d| d["line"].as_u64().unwrap())
        .collect();
    assert_eq!(found, source(2_000).1);
}

/// Five thousand shallow copies of one parameter, each changing one of its items, and a loop
/// rebinding an item of a copy on one branch per test before changing it: which copy each
/// changed object is below, and whether a store before it rebinds its level, are decided once
/// per value, not by a walk over every store at every load.
#[test]
fn changes_below_many_copies_decide_each_copy_once() {
    // 5,000 copies and 2,000 tests at the full size.
    let shape = |k: usize| {
        let (copies, tests) = (625 * k, 250 * k);
        let mut lines = vec!["def copies(p: dict[str, list[int]]):".to_owned()];
        for i in 0..copies {
            lines.push(format!("    c{i} = dict(p)"));
            lines.push(format!("    c{i}[\"k\"].append({i})"));
        }
        lines.extend(
            [
                "",
                "",
                "def rebound(p: dict[str, list[int]], xs):",
                "    c = dict(p)",
                "    for x in xs:",
            ]
            .map(str::to_owned),
        );
        for i in 0..tests {
            lines.push(format!("        if x == {i}:"));
            lines.push("            c[\"k\"] = []".to_owned());
        }
        lines.push("        c[\"k\"].append(x)".to_owned());
        let p = Project::new(&format!("bounds_copies_{k}"));
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nextend-select = [\"MUT115\"]\n",
        )
        .write("m.py", &(lines.join("\n") + "\n"));
        p
    };
    let found = check_linear(SCALE, shape)
        .iter()
        .filter(|d| d["rule_code"] == "MUT115")
        .count();
    assert_eq!(found, 5_000 + 1);
}

/// A copied class with a chain of two thousand subclasses, copied and changed below the copy in
/// a thousand functions: the classes a value of it may be are walked once per question, not
/// once per subclass along each subclass's bases.
#[test]
fn copies_of_a_class_with_a_deep_subclass_chain_walk_each_class_once() {
    // A chain of 2,000 classes and 1,000 functions at the full size: a walk along each class's
    // bases per function costs their product.
    let shape = |k: usize| {
        let (depth, functions) = (250 * k, 125 * k);
        let mut lines = vec![
            "import copy".to_owned(),
            String::new(),
            String::new(),
            "class C0:".to_owned(),
            "    def __init__(self) -> None:".to_owned(),
            "        self.children: list[int] = []".to_owned(),
        ];
        for i in 1..depth {
            lines.push(String::new());
            lines.push(String::new());
            lines.push(format!("class C{i}(C{}):", i - 1));
            lines.push("    pass".to_owned());
        }
        for i in 0..functions {
            lines.push(String::new());
            lines.push(String::new());
            lines.push(format!("def adopt{i}(node: C0) -> None:"));
            lines.push("    clone = copy.copy(node)".to_owned());
            lines.push("    clone.children.append(1)".to_owned());
        }
        let p = Project::new(&format!("bounds_copied_hierarchy_{k}"));
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nextend-select = [\"MUT115\"]\n",
        )
        .write("m.py", &(lines.join("\n") + "\n"));
        p
    };
    let found = check_linear(SCALE, shape)
        .iter()
        .filter(|d| d["rule_code"] == "MUT115")
        .count();
    assert_eq!(found, 1_000);
}

/// A copy `__init__` stores on `self`, read and changed below a thousand times in one method
/// that stores a thousand other attributes: the attributes the method stores are gathered once,
/// not once per load.
#[test]
fn loads_of_a_copy_init_stores_gather_the_methods_stores_once() {
    let shape = |k: usize| {
        let loads = 125 * k;
        let mut lines = vec![
            "class Store:".to_owned(),
            "    def __init__(self, rows: list[list[int]]) -> None:".to_owned(),
            "        self.rows = list(rows)".to_owned(),
            String::new(),
            "    def add(self) -> None:".to_owned(),
        ];
        for i in 0..loads {
            lines.push(format!("        self.rows[0].append({i})"));
            lines.push(format!("        self.other{i} = {i}"));
        }
        let p = Project::new(&format!("bounds_init_copies_{k}"));
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nextend-select = [\"MUT115\"]\n",
        )
        .write("m.py", &(lines.join("\n") + "\n"));
        p
    };
    let found = check_linear(SCALE, shape)
        .iter()
        .filter(|d| d["rule_code"] == "MUT115")
        .count();
    assert_eq!(found, 1_000);
}

/// `heki dump-recommend-facts` of the project. The facts only `heki recommend` reads are walked
/// by no owner `heki check --walk-steps` counts.
fn recommend_facts(p: &Project) -> Value {
    heki_json(p, &["dump-recommend-facts", "."])
}

/// A chain of `links` helpers, each calling the next and, in a loop, a library name of its own
/// that the catalog lacks and a method of its unannotated parameter, below as many `async def`s
/// that each call the head of the chain.
fn blind_calls_below_async_defs(links: usize) -> String {
    let mut lines = vec!["import stripe".to_owned()];
    for i in 0..links {
        lines.extend([
            String::new(),
            String::new(),
            format!("def h{i}(client, items):"),
            "    for item in items:".to_owned(),
            format!("        stripe.f{i}(item)"),
            format!("        client.m{i}(item)"),
        ]);
        if i + 1 < links {
            lines.push(format!("    h{}(client, items)", i + 1));
        }
        lines.extend([
            String::new(),
            String::new(),
            format!("async def entry{i}(client, items):"),
            "    h0(client, items)".to_owned(),
        ]);
    }
    lines.join("\n") + "\n"
}

/// Which functions run on an event loop and which below a loop is one walk each over the calls,
/// whatever the number of blind calls and of `async def`s above them: one walk per blind call
/// took time quadratic in the chain.
#[test]
fn the_reach_of_blind_calls_is_one_walk_over_the_calls() {
    let links = 2_000;
    let p = Project::new("bounds_blind_calls_below_async_defs");
    p.write("app.py", &blind_calls_below_async_defs(links));
    let facts = recommend_facts(&p);
    let totals = &facts["blind_spots"]["totals"];
    let all = json!({"calls": links, "awaited": 0, "on_event_loop": links, "in_loops": links});
    assert_eq!(totals["uncatalogued"], all, "{totals:#}");
    assert_eq!(totals["unresolved"], all, "{totals:#}");
    assert_eq!(totals["uncatalogued_symbols"], links);
    // Every function reaches a blind call: one closure over the calls.
    let module = &facts["census"]["modules"][0];
    assert_eq!(module["unseen"].as_array().unwrap().len(), 2 * links);
}

/// `classes` classes, each initializing three attributes, a module of as many functions each
/// changing the attributes of one class, and one of as many functions each reading them.
fn classes_written_in_one_module(classes: usize) -> [(String, String); 3] {
    let mut models = Vec::new();
    let mut store = vec!["import app.models as m".to_owned()];
    let mut views = vec!["import app.models as m".to_owned()];
    for i in 0..classes {
        models.extend([
            format!("class C{i}:"),
            "    def __init__(self):".to_owned(),
            "        self.items = []".to_owned(),
            "        self.state = 0".to_owned(),
            "        self.name = ''".to_owned(),
            String::new(),
        ]);
        store.extend([
            String::new(),
            format!("def put{i}(c: m.C{i}, x):"),
            "    c.items.append(x)".to_owned(),
            "    c.state = x".to_owned(),
        ]);
        views.extend([
            String::new(),
            format!("def show{i}(c: m.C{i}):"),
            "    return c.items, c.state, c.name".to_owned(),
        ]);
    }
    [
        ("app/models.py".to_owned(), models.join("\n") + "\n"),
        ("app/store.py".to_owned(), store.join("\n") + "\n"),
        ("app/views.py".to_owned(), views.join("\n") + "\n"),
    ]
}

/// The census of the attributes of thousands of classes is one pass over the functions' own
/// sites, grouped by class and attribute.
#[test]
fn the_census_of_many_classes_is_one_pass_over_their_sites() {
    let classes = 3_000;
    let p = Project::new("bounds_census_classes");
    for (path, text) in classes_written_in_one_module(classes) {
        p.write(&path, &text);
    }
    let facts = recommend_facts(&p);
    let totals = &facts["census"]["totals"];
    assert_eq!(
        totals,
        &json!({
            "classes": classes, "attributes": 3 * classes, "write_sites": 2 * classes,
            "initializer_sites": 3 * classes, "read_sites": 4 * classes, "modules": 3,
            "functions": 3 * classes,
        }),
        "{totals:#}"
    );
}

/// A chain of `gates` private gates, each calling a private leaf and the next gate, every leaf
/// also called by a public function of its own and reading the attribute a read contract
/// allows only the gates to read.
fn private_gate_chain(gates: usize) -> Project {
    let mut lines = [
        "class Box:",
        "    def __init__(self):",
        "        self.value = 0",
        "",
        "",
        "def entry(b: Box):",
        "    _gate_0(b)",
    ]
    .map(str::to_owned)
    .to_vec();
    for g in 0..gates {
        lines.extend([
            String::new(),
            String::new(),
            format!("def pub_{g}(b: Box):"),
            format!("    return _leaf_{g}(b)"),
            String::new(),
            String::new(),
            format!("def _leaf_{g}(b: Box):"),
            "    return b.value".to_owned(),
            String::new(),
            String::new(),
            format!("def _gate_{g}(b: Box):"),
            format!("    _leaf_{g}(b)"),
        ]);
        if g + 1 < gates {
            lines.push(format!("    _gate_{}(b)", g + 1));
        }
    }
    let p = Project::new("bounds_read_owners_private_gate_chain");
    p.write("app.py", &(lines.join("\n") + "\n")).write(
        "heki.toml",
        "[[read-owners]]\nname = \"box\"\ntargets = [\"app.Box.value\"]\nallowed-readers = [\"app._gate_*\"]\n",
    );
    p
}

/// Each leaf's read is reported at its public caller. Whether a private function hands its
/// reads up is asked once per run: the walks from the leaves up the chain of gates stop at the
/// gates an earlier walk answered, where a walk per read would take steps quadratic in the chain.
#[test]
fn the_read_owners_walk_up_a_chain_of_private_gates_once() {
    let gates = 4_000;
    let p = private_gate_chain(gates);
    let reports = check(&p);
    let readers: BTreeSet<&str> = (reports.iter())
        .filter(|d| d["rule_code"] == "MUT203")
        .map(|d| d["message"].as_str().unwrap())
        .collect();
    assert_eq!(readers.len(), gates);
    assert!(
        readers.iter().all(|m| m.starts_with("`pub_")),
        "{readers:?}"
    );
}

/// A public function and a private one no call runs, each calling the head of a chain of
/// `helpers` private helpers that call the next with the object they are handed. The last helper
/// rebinds an attribute of it and calls itself.
fn private_helper_chain(helpers: usize) -> String {
    let mut lines = [
        "class Node:",
        "    def __init__(self):",
        "        self.items = []",
        "",
        "",
        "def entry(n: Node):",
        "    _h0(n)",
        "",
        "",
        "def _unused(n: Node):",
        "    _h0(n)",
    ]
    .map(str::to_owned)
    .to_vec();
    for h in 0..helpers {
        lines.extend([String::new(), String::new(), format!("def _h{h}(n: Node):")]);
        if h + 1 < helpers {
            lines.push(format!("    _h{}(n)", h + 1));
        } else {
            lines.extend([
                "    n.items = []".to_owned(),
                "    if n.items:".to_owned(),
                format!("        _h{h}(n)"),
            ]);
        }
    }
    lines.join("\n") + "\n"
}

/// The census asks each helper of a long chain of private helpers whether it keeps the write the
/// chain hands up: the walks up the callers stop at the helpers an earlier walk answered, so
/// together they pass each helper once, where a walk per helper would take steps quadratic in the
/// chain. The write is counted once in each function the helpers hand it to: the public one, and
/// the private one no call runs, which keeps it.
#[test]
fn the_census_walks_up_a_chain_of_private_helpers_once() {
    let helpers = 4_000;
    let p = Project::new("bounds_census_private_helper_chain");
    p.write("app.py", &private_helper_chain(helpers));
    let facts = recommend_facts(&p);
    let census = &facts["census"];
    assert_eq!(census["totals"]["write_sites"], 2, "{:#}", census["totals"]);
    assert_eq!(census["totals"]["functions"], helpers + 3);
    let writers: Vec<(&Value, &Value)> = (census["attributes"][0]["writers"].as_array().unwrap())
        .iter()
        .map(|w| (&w["function"], &w["sites"]))
        .collect();
    assert_eq!(
        writers,
        [
            (&json!("app._unused"), &json!(1)),
            (&json!("app.entry"), &json!(1))
        ]
    );
}

/// `heki recommend --output-format json` of the project, which counts no walk steps: its shapes
/// bound how many trials it runs.
fn recommend(p: &Project) -> Value {
    heki_json(p, &["recommend", "--output-format", "json", "."])
}

/// Thousands of `async def`s, each calling a library name of its own that the catalog lacks:
/// the hypothetical-catalog run gives entries to the first 64 by reach only, and the lists keep
/// their first 50.
#[test]
fn the_trial_of_library_names_without_an_entry_tries_a_bounded_number() {
    let names = 3_000;
    let mut lines = vec!["import stripe".to_owned()];
    for i in 0..names {
        lines.extend([
            String::new(),
            String::new(),
            format!("async def e{i}(x):"),
            format!("    stripe.f{i}(x)"),
        ]);
    }
    let p = Project::new("bounds_recommend_uncatalogued");
    p.write("app.py", &(lines.join("\n") + "\n"));
    let report = recommend(&p);
    let blind = &report["blind_spots"];
    let totals = &blind["totals"];
    assert_eq!(
        (
            &totals["uncatalogued_symbols"],
            &totals["tried"],
            &totals["not_tried"]
        ),
        (&json!(names), &json!(64), &json!(names - 64)),
        "{totals:#}"
    );
    let symbols = blind["uncatalogued"][0]["symbols"].as_array().unwrap();
    assert_eq!(symbols.len(), 50);
    assert!(
        symbols
            .iter()
            .all(|s| s["if_waits"] == json!({"exact": 1, "heuristic": 0})),
        "{symbols:#?}"
    );
    assert_eq!(blind["truncated"], json!(true));
}

/// One function handing `n` callbacks to a call, each a conditional expression of two lambdas
/// that call a method of their parameter: every lambda is an argument through the join of its
/// branches, whatever the number of lambdas of the function. The decision is one walk over the
/// copies and joins of one function, bounded by its budget (`lambdas::reaching`).
#[test]
fn lambdas_passed_through_many_joins_are_decided_per_function() {
    let n = 500;
    let mut source =
        String::from("def register(callback):\n    return callback\n\n\ndef f(flag):\n");
    for i in 0..n {
        source += &format!(
            "    c{i} = (lambda x: x.run()) if flag else (lambda x: x.go())\n    register(c{i})\n"
        );
    }
    let p = Project::new("bounds_recommend_joined_lambdas");
    p.write("m.py", &source);
    let report = recommend(&p);
    assert_eq!(
        report["blind_spots"]["totals"]["unresolved_by_reason"],
        json!({"lambda-parameter": 2 * n}),
        "{:#}",
        report["blind_spots"]["totals"]
    );
}

/// The same function with a callable parameter annotated `Callable[[Job], int]`: each lambda of
/// the joins takes the class `Job` from it, so none is left unresolved, whatever the number of
/// lambdas (`lambdas::reaching` again, from the uses of the function's lambdas).
#[test]
fn lambdas_joined_many_times_are_typed_by_the_callable_parameter() {
    let n = 500;
    let mut source = String::from(
        "from collections.abc import Callable\n\n\nclass Job:\n    def run(self):\n        return 1\n\n    def go(self):\n        return 2\n\n\n\
         def register(callback: Callable[[Job], int]):\n    return callback\n\n\ndef f(flag):\n",
    );
    for i in 0..n {
        source += &format!(
            "    c{i} = (lambda x: x.run()) if flag else (lambda x: x.go())\n    register(c{i})\n"
        );
    }
    let p = Project::new("bounds_recommend_joined_typed_lambdas");
    p.write("m.py", &source);
    let report = recommend(&p);
    assert_eq!(
        report["blind_spots"]["totals"]["unresolved_by_reason"],
        json!({}),
        "{:#}",
        report["blind_spots"]["totals"]
    );
}

/// One function chaining `n` lambdas through joins (`g = (lambda ...) if flag else g`) and
/// returning the last: a walk from each lambda crosses every join after it, so the function's
/// budget runs out before the walks of the first ones end. A lambda whose walk ran out of steps
/// may be passed anywhere (`lambdas::reaching`), so it is not reported as passed to nothing:
/// only the lambdas whose walks ended are.
#[test]
fn lambdas_chained_through_more_joins_than_the_budget_covers_count_as_passed() {
    let n = 1000;
    let mut source = String::from("def f(flag):\n    g = lambda x: x.go()\n");
    for _ in 0..n {
        source += "    g = (lambda x: x.go()) if flag else g\n";
    }
    source += "    return g\n";
    let p = Project::new("bounds_recommend_chained_lambdas");
    p.write("m.py", &source);
    let report = recommend(&p);
    let by_reason = &report["blind_spots"]["totals"]["unresolved_by_reason"];
    let count = |reason: &str| by_reason[reason].as_u64().unwrap_or(0);
    let (passed, unpassed) = (
        count("lambda-parameter"),
        count("unpassed-lambda-parameter"),
    );
    assert!(passed > 0 && unpassed > 0, "{by_reason:#}");
    assert_eq!(passed + unpassed, n + 1, "{by_reason:#}");
}

/// A file of 5,000 lines with 200 groups, every twentieth changing a fact: the annotation trial
/// analyzes the file with every group's edits, then without the ten it withholds, and checks its
/// reports once, not once per group.
#[test]
fn the_annotation_trial_of_two_hundred_groups_in_a_file_analyzes_it_a_few_times() {
    let groups = 200;
    let mut lines = vec![
        "def helper(rows) -> int:".to_owned(),
        "    return 1".to_owned(),
    ];
    for i in 0..groups {
        lines.extend([String::new(), String::new()]);
        // A slice of a `Sequence` is a value heki cannot tell, handed to a call.
        let (head, last) = if i % 20 == 0 {
            ("rows: list[int]) -> int", "helper(rows[1:])".to_owned())
        } else {
            ("rows: list[int]) -> bool", format!("{i} in rows"))
        };
        lines.push(format!("def g{i}({head}:"));
        lines.extend((0..21).map(|j| format!("    v{j} = {j}")));
        lines.push(format!("    return {last}"));
    }
    let p = Project::new("bounds_recommend_annotation_trial");
    p.write("app.py", &(lines.join("\n") + "\n"));
    let report = recommend(&p);
    let section = &report["suggestions"];
    assert_eq!(
        section["counts"][0]["exact"],
        json!(groups - 10),
        "{section:#}"
    );
    let withheld: Vec<(&Value, &Value)> = (section["withheld"].as_array().unwrap().iter())
        .map(|w| (&w["reason"], &w["groups"]))
        .collect();
    assert_eq!(withheld, [(&json!("fact-would-change"), &json!(10))]);
}

/// Sixty-four files of one size, each with a group, one of them changing a fact: the annotation
/// trial parses the edited files in batches of a thirty-second of the source, about two files,
/// and checks every file once with its edits.
#[test]
fn the_annotation_trial_parses_sixty_four_edited_files_in_batches() {
    let files = 64;
    let p = Project::new("bounds_recommend_annotation_batches");
    for i in 0..files {
        // A slice of a `Sequence` is a value heki cannot tell, handed to a call.
        let (head, last) = if i == 40 {
            ("rows: list[int]) -> int", "helper(rows[1:])")
        } else {
            ("rows: list[int]) -> bool", "1 in rows")
        };
        let body: Vec<String> = (0..21).map(|j| format!("    v{j} = {j}")).collect();
        p.write(
            &format!("m{i:02}.py"),
            &format!(
                "def helper(rows) -> int:\n    return 1\n\n\ndef g({head}:\n{}\n    return {last}\n",
                body.join("\n")
            ),
        );
    }
    let report = recommend(&p);
    let section = &report["suggestions"];
    assert_eq!(
        section["counts"][0]["exact"],
        json!(files - 1),
        "{section:#}"
    );
    let withheld: Vec<(&Value, &Value)> = (section["withheld"].as_array().unwrap().iter())
        .map(|w| (&w["reason"], &w["groups"]))
        .collect();
    assert_eq!(withheld, [(&json!("fact-would-change"), &json!(1))]);
}

/// Thousands of directories, each holding a module that a top-level file imports by a name
/// below it: each directory is a source-root candidate, and the trial tries the first eight.
#[test]
fn the_source_root_trial_tries_a_bounded_number_of_directories() {
    let dirs = 2_000;
    let p = Project::new("bounds_recommend_source_roots");
    let mut main = String::new();
    for i in 0..dirs {
        p.write(&format!("d{i}/m{i}.py"), "def f():\n    pass\n");
        main.push_str(&format!("import m{i}\n"));
    }
    p.write("main.py", &main);
    let report = recommend(&p);
    let blind = &report["blind_spots"];
    assert_eq!(blind["totals"]["source_root_candidates"], json!(dirs));
    let roots = blind["source_roots"].as_array().unwrap();
    assert_eq!(roots.len(), 50);
    let tried: Vec<&Value> = roots.iter().filter(|r| r["in_block"] == true).collect();
    assert_eq!(tried.len(), 8);
    assert_eq!(
        roots[8]["reason"],
        json!("not tried: only the first 8 directories by imports are")
    );
    assert_eq!(report["config"]["src"].as_array().unwrap().len(), 8);
}

/// Thousands of dataclasses, each with attributes of names no other class has, written in one
/// module and read in two others: a class pattern names no other class's names, so the pattern
/// trial can try one for each class.
fn dataclasses_written_in_one_module(classes: usize) -> [(String, String); 3] {
    let mut models = vec!["from dataclasses import dataclass, field".to_owned()];
    let mut store = vec!["import app.models as m".to_owned()];
    let mut views = vec!["import app.models as m".to_owned()];
    for i in 0..classes {
        models.extend([
            String::new(),
            "@dataclass".to_owned(),
            format!("class C{i}:"),
            format!("    items{i}: list = field(default_factory=list)"),
            format!("    state{i}: int = 0"),
            format!("    name{i}: str = ''"),
        ]);
        store.extend([
            String::new(),
            format!("def put{i}(c: m.C{i}, x):"),
            format!("    c.items{i}.append(x)"),
            format!("    c.state{i} = x"),
        ]);
        views.extend([
            String::new(),
            format!("def show{i}(c: m.C{i}):"),
            format!("    return c.items{i}, c.state{i}, c.name{i}"),
        ]);
    }
    [
        ("app/models.py".to_owned(), models.join("\n") + "\n"),
        ("app/store.py".to_owned(), store.join("\n") + "\n"),
        ("app/views.py".to_owned(), views.join("\n") + "\n"),
    ]
}

/// The `write-owners` candidates of thousands of classes, each attribute written in one module
/// and read in two others, are ranked and capped before the contract trial: the trial declares
/// the first 32, which are one block, and the pattern trial one pattern per class of it.
#[test]
fn contract_candidates_of_thousands_of_classes_are_capped_before_the_trial() {
    let classes = 3_000;
    let p = Project::new("bounds_recommend_classes");
    let [models, store, views] = dataclasses_written_in_one_module(classes);
    let api = views.1.replace("def show", "def dump");
    for (path, text) in [models, store, views, ("app/api.py".to_owned(), api)] {
        p.write(&path, &text);
    }
    let report = recommend(&p);
    // The two attributes of each class the store writes.
    assert_eq!(
        report["contracts_not_tried"],
        json!([{"kind": "write-owners", "tried": 32, "candidates": 2 * classes - 32}])
    );
    let blocks: Vec<&Value> = report["contracts"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["kind"] == "write-owners")
        .collect();
    assert_eq!(blocks.len(), 1);
    assert_eq!(blocks[0]["candidates"], json!(32));
    let patterns = blocks[0]["patterns"].as_array().unwrap();
    assert!(
        patterns.len() == 32 && patterns.iter().all(|p| p["kept"] == true),
        "{:#}",
        blocks[0]
    );
    assert_eq!(
        report["runs"],
        json!([{"label": "discovery"}, {"label": "contract-trial"},
               {"label": "pattern-trial"}, {"label": "verification"}])
    );
}

/// A class with thousands of project subclasses, each read in one module: the `write-owners`
/// candidate of the base class is judged by the accesses of its whole family, found by class
/// and attribute once per subclass.
#[test]
fn an_ownership_candidate_of_a_class_with_thousands_of_subclasses_reads_each_once() {
    let subclasses = 3_000;
    let p = Project::new("bounds_recommend_family");
    let mut models = vec![
        "class Base:".to_owned(),
        "    def __init__(self):".to_owned(),
        "        self.items = []".to_owned(),
    ];
    let mut views = vec!["import app.models as m".to_owned()];
    for i in 0..subclasses {
        models.extend([
            String::new(),
            String::new(),
            format!("class S{i}(Base):"),
            "    pass".to_owned(),
        ]);
        views.extend([
            String::new(),
            String::new(),
            format!("def show{i}(s: m.S{i}):"),
            "    return s.items".to_owned(),
        ]);
    }
    p.write("app/models.py", &(models.join("\n") + "\n"))
        .write("app/views.py", &(views.join("\n") + "\n"))
        .write(
            "app/store.py",
            "import app.models as m\n\n\ndef put(b: m.Base, x):\n    b.items.append(x)\n",
        )
        .write(
            "app/api.py",
            "import app.models as m\n\n\ndef dump(b: m.Base):\n    return b.items\n",
        );
    let report = recommend(&p);
    // The reads on the subclasses' objects are the base's audience too.
    let base = report["contracts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["entry"]["allowed-writers"] == json!(["app.store"]))
        .unwrap_or_else(|| panic!("{report:#}"));
    assert_eq!(
        (&base["candidates"], &base["evidence"]["audience"]["items"]),
        (&json!(1), &json!(["app.api", "app.views"]))
    );
}

/// Thousands of modules in packages of fifty, whose functions reach no blocking call, next to
/// one that does: each package is one scope, found from the modules' names in one pass, the
/// trial declares the first 32 scopes, and they are one block.
#[test]
fn boundary_candidates_of_thousands_of_modules_are_one_pass_over_their_names() {
    let (modules, packages) = (2_000, 40);
    let p = Project::new("bounds_recommend_modules");
    p.write("app/__init__.py", "").write(
        "app/net.py",
        "import requests\n\n\ndef get(u):\n    return requests.get(u, timeout=5)\n",
    );
    // The first function of each module is a coroutine: a wall against blocking calls is proposed
    // only around code an event loop runs.
    let body: String = (0..3)
        .map(|j| {
            let def = if j == 0 { "async def" } else { "def" };
            format!("{def} f{j}(x):\n    return x + {j}\n\n\n")
        })
        .collect();
    for i in 0..modules {
        p.write(&format!("app/p{}/__init__.py", i % packages), "")
            .write(&format!("app/p{}/m{i}.py", i % packages), &body);
    }
    let report = recommend(&p);
    assert_eq!(
        report["contracts_not_tried"],
        json!([{"kind": "effect-boundaries", "forbid": ["blocking"], "tried": 32,
                "candidates": packages - 32}])
    );
    let first = &report["contracts"][0];
    assert_eq!(
        (
            &first["targets"][0],
            &first["candidates"],
            &first["evidence"]["modules"]["count"]
        ),
        (
            &json!("app.p0"),
            &json!(32),
            &json!(32 * (modules / packages + 1))
        )
    );
}

/// Thousands of classes, each changed by a method a function of its module calls and read in
/// another module, half of them called from a third module too: the `call-owners` candidates
/// come from one pass over the calls, the classes called elsewhere get none, and the trial
/// declares the methods of the first 32 classes, which are one block.
#[test]
fn call_owner_candidates_of_thousands_of_classes_are_one_pass_over_the_calls() {
    let classes = 2_000;
    let p = Project::new("bounds_recommend_call_owners");
    let (mut models, mut views, mut api) = (Vec::new(), Vec::new(), Vec::new());
    views.push("import app.models as m".to_owned());
    api.push("import app.models as m".to_owned());
    for i in 0..classes {
        models.extend([
            format!("class C{i}:"),
            "    def __init__(self) -> None:".to_owned(),
            "        self.items: list[int] = []".to_owned(),
            String::new(),
            "    def add(self, x: int) -> None:".to_owned(),
            "        self.items.append(x)".to_owned(),
            String::new(),
            String::new(),
            format!("def fill{i}(c: C{i}) -> None:"),
            "    c.add(1)".to_owned(),
            String::new(),
            String::new(),
        ]);
        views.extend([
            String::new(),
            String::new(),
            format!("def show{i}(c: m.C{i}) -> list[int]:"),
            "    return c.items".to_owned(),
        ]);
        if i % 2 == 1 {
            api.extend([
                String::new(),
                String::new(),
                format!("def push{i}(c: m.C{i}) -> None:"),
                "    c.add(2)".to_owned(),
            ]);
        }
    }
    p.write("app/__init__.py", "")
        .write("app/models.py", &(models.join("\n") + "\n"))
        .write("app/views.py", &(views.join("\n") + "\n"))
        .write("app/api.py", &(api.join("\n") + "\n"));
    let report = recommend(&p);
    assert_eq!(
        report["contracts_not_tried"],
        json!([{"kind": "call-owners", "tried": 32, "candidates": classes / 2 - 32}])
    );
    let blocks: Vec<&Value> = (report["contracts"].as_array().unwrap().iter())
        .filter(|c| c["kind"] == "call-owners")
        .collect();
    assert_eq!(blocks.len(), 1, "{report:#}");
    assert_eq!(
        (
            &blocks[0]["candidates"],
            &blocks[0]["entry"]["allowed-callers"]
        ),
        (&json!(32), &json!(["app.models"]))
    );
}

/// A chain of `links` modules, each function calling the next module's, the last reading the
/// environment: every function reaches the read.
fn environment_read_below_a_module_chain(p: &Project, links: usize) {
    p.write("app/__init__.py", "");
    for i in 0..links {
        let body = if i + 1 < links {
            format!(
                "from app.m{next} import f{next}\n\n\ndef f{i}(x):\n    return f{next}(x)\n",
                next = i + 1
            )
        } else {
            format!("import os\n\n\ndef f{i}(x):\n    return os.environ.get(x)\n")
        };
        p.write(&format!("app/m{i}.py"), &body);
    }
}

/// Which functions reach a read of the environment is one walk over the calls, whatever the
/// length of the chain to it: a boundary tried around each module would search the chain below
/// it once per module. No module of the chain is proposed a wall.
#[test]
fn the_reach_of_environment_reads_is_one_walk_over_the_calls() {
    let links = 2_000;
    let p = Project::new("bounds_environment_read_below_a_chain");
    environment_read_below_a_module_chain(&p, links);
    let facts = recommend_facts(&p);
    let modules = facts["census"]["modules"].as_array().unwrap();
    let reading = (modules.iter())
        .filter(|m| m["environment"].as_array().unwrap().len() == 1)
        .count();
    assert_eq!(reading, links);
    let report = recommend(&p);
    assert_eq!(report["contracts"], json!([]));
    let note = format!(
        "{links} function(s) in {links} module(s) read the environment, so no effect-boundaries \
         contract forbidding reads-environment covers them: a wall over the whole package with a \
         baseline would hold them"
    );
    assert!(
        report["notes"].as_array().unwrap().contains(&json!(note)),
        "{:#}",
        report["notes"]
    );
}

/// Thousands of synchronous modules in packages of fifty, whose functions call a long chain of
/// helpers and read nothing of the environment, next to one module that does: the trial declares
/// the first 32 scopes, each searching the chain, and they are one block. The walls against
/// blocking calls take none of the places: no event loop runs this code.
#[test]
fn environment_walls_of_thousands_of_modules_are_one_pass_over_their_names() {
    let (modules, packages, helpers) = (2_000, 40, 500);
    let p = Project::new("bounds_recommend_environment_modules");
    p.write("app/__init__.py", "").write(
        "app/env.py",
        "import os\n\n\ndef rate():\n    return os.environ.get(\"RATE\")\n",
    );
    let chain: String = (0..helpers)
        .map(|i| {
            let next = if i + 1 < helpers {
                format!("h{}(x)", i + 1)
            } else {
                "x".to_owned()
            };
            format!("def h{i}(x):\n    return {next}\n\n\n")
        })
        .collect();
    p.write("app/chain.py", &chain);
    let body: String = (0..3)
        .map(|j| format!("def f{j}(x):\n    return h0(x) + {j}\n\n\n"))
        .collect();
    let body = format!("from app.chain import h0\n\n\n{body}");
    for i in 0..modules {
        p.write(&format!("app/p{}/__init__.py", i % packages), "")
            .write(&format!("app/p{}/m{i}.py", i % packages), &body);
    }
    let report = recommend(&p);
    assert_eq!(
        report["contracts_not_tried"],
        json!([{"kind": "effect-boundaries", "forbid": ["reads-environment"], "tried": 32,
                "candidates": packages + 1 - 32}])
    );
    let blocks = report["contracts"].as_array().unwrap();
    assert_eq!(blocks.len(), 1, "{report:#}");
    assert_eq!(
        (&blocks[0]["candidates"], &blocks[0]["entry"]["forbid"]),
        (&json!(32), &json!(["reads-environment"]))
    );
}

/// A list front-inserted at `inserts` sites of a loop, then bound back and forth between two
/// variables `16 * inserts` times after the loop: every insert is a candidate of the deque
/// rewrite (`OPT121`), and each checks every binding of both variables.
fn front_inserts_then_rebindings(inserts: usize) -> String {
    let mut lines = vec![
        "def fill(items):".to_owned(),
        "    q = []".to_owned(),
        "    for x in range(items):".to_owned(),
    ];
    lines.extend((0..inserts).map(|_| "        q.insert(0, x)".to_owned()));
    for _ in 0..16 * inserts {
        lines.push("    r = q".to_owned());
        lines.push("    q = r".to_owned());
    }
    lines.push("    return list(q)".to_owned());
    lines.join("\n") + "\n"
}

/// The deque rewrite's candidates of one function share one budget and one answer per value
/// about the objects the variables a list reaches may hold: a binding is walked once, not once
/// per candidate, and every insert keeps its fix.
#[test]
fn deque_candidates_of_one_list_walk_its_bindings_once() {
    let found = check_linear(16, |inserts| {
        let p = Project::new(&format!("bounds_deque_bindings_{inserts}"));
        p.write("m.py", &front_inserts_then_rebindings(inserts));
        p
    });
    let fixed = found
        .iter()
        .filter(|d| d["rule_code"] == "OPT121" && !d["fix"].is_null())
        .count();
    assert_eq!(fixed, 16, "{found:#?}");
}

/// `OPT103` and `OPT111` selected.
const OPT_CONFIG: &str =
    "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"OPT103\", \"OPT111\"]\n";

/// The iterables of the loops of [`rewrite_candidates_over_mixed_iterables`]: parameters, a
/// structural attribute, and the end of a chain of copies read plain, as text, and as pieces.
const MIXED_ITERABLES: [&str; 8] = [
    "items",
    "self.layers",
    "{z}",
    "{z}.upper()",
    "{z}.split()",
    "{z}[0]",
    "extra",
    "self.layers",
];

/// One method of eight loops over iterables of mixed origin (a parameter, `self.layers`, and the
/// last of `chain` copies of a parameter), each holding a tuple concatenation and a
/// de-duplicating append to a list of its own.
fn rewrite_candidates_over_mixed_iterables(chain: usize) -> String {
    let mut lines = vec![
        "class Net:".to_owned(),
        "    def __init__(self):".to_owned(),
        "        self.layers = [1, 2, 3]".to_owned(),
        String::new(),
        "    def run(self, items, extra, source):".to_owned(),
        "        z0 = source".to_owned(),
    ];
    for i in 1..=chain {
        lines.push(format!("        z{i} = z{}", i - 1));
    }
    let end = format!("z{chain}");
    for (i, iterable) in MIXED_ITERABLES.iter().enumerate() {
        lines.push(format!("        t{i} = ()"));
        lines.push(format!("        seen{i} = []"));
        lines.push(format!(
            "        for x{i} in {}:",
            iterable.replace("{z}", &end)
        ));
        lines.push(format!("            t{i} = t{i} + (x{i},)"));
        lines.push(format!("            if x{i} not in seen{i}:"));
        lines.push(format!("                seen{i}.append(x{i})"));
    }
    lines.push("        return t0".to_owned());
    lines.join("\n") + "\n"
}

fn rewrite_candidates_project(name: &str, chain: usize) -> Project {
    let p = Project::new(name);
    p.write("pyproject.toml", OPT_CONFIG)
        .write("m.py", &rewrite_candidates_over_mixed_iterables(chain));
    p
}

/// The trip counts of the rewrite candidates of one method (`OPT103`, `OPT111`) are asked of
/// loops sharing a long chain of copies and iterables of mixed origin within one walk budget
/// proportional to the method, and every candidate is still reported.
#[test]
fn rewrite_candidates_over_loops_sharing_iterables_take_linear_time() {
    // 400 copies at the full size.
    let found = check_linear(SCALE, |k| {
        rewrite_candidates_project(&format!("bounds_opt_rewrites_{k}"), 50 * k)
    });
    let count = |rule: &str| found.iter().filter(|d| d["rule_code"] == rule).count();
    assert_eq!(count("OPT103"), MIXED_ITERABLES.len(), "{found:#?}");
    assert_eq!(count("OPT111"), MIXED_ITERABLES.len(), "{found:#?}");
}

/// The open premises of those candidates are explained by the same walks: every report is
/// listed, and each de-duplicating append names what it leaves open.
#[test]
fn open_premises_of_rewrite_candidates_over_shared_iterables_are_explained() {
    let p = rewrite_candidates_project("bounds_opt_rewrites_premises", 400);
    let out = heki_json(
        &p,
        &[
            "dump-open-premises",
            "--extend-select",
            "OPT103,OPT111",
            ".",
        ],
    );
    let reports = out["reports"].as_array().unwrap();
    assert_eq!(reports.len(), 2 * MIXED_ITERABLES.len(), "{out:#?}");
    for r in reports.iter().filter(|r| r["rule"] == "OPT111") {
        assert_eq!(r["certainty"], "heuristic", "{r:#?}");
        assert!(!r["open_premises"].as_array().unwrap().is_empty(), "{r:#?}");
    }
}

/// `heki inspect --imports <query> --output-format json` of `p`, and the steps of its walks.
fn imports_counted(p: &Project, query: &str) -> (Value, StepsByOwner) {
    let path = p.dir.join(".walk-steps.json");
    let out = run(
        p,
        &[
            "inspect",
            "--imports",
            query,
            "--output-format",
            "json",
            "--walk-steps",
            path.to_str().unwrap(),
            ".",
        ],
        &[0],
    );
    (serde_json::from_slice(&out).unwrap(), walk_steps(&path))
}

/// `heki inspect <query> --output-format json` of `p`, and the steps of its walks.
fn inspect_counted(p: &Project, query: &str) -> (Value, StepsByOwner) {
    let path = p.dir.join(".walk-steps.json");
    let args = [
        "inspect",
        query,
        "--output-format",
        "json",
        "--walk-steps",
        path.to_str().unwrap(),
        ".",
    ];
    let out = run(p, &args, &[0]);
    (serde_json::from_slice(&out).unwrap(), walk_steps(&path))
}

/// A call cycle of `n` functions, each reading its list and handing it to the next, the last
/// one appending to it when `changes`.
fn list_cycle(n: usize, changes: bool) -> Project {
    let mut lines = Vec::new();
    for i in 0..n {
        let change = if changes && i + 1 == n {
            "    xs.append(n)\n"
        } else {
            ""
        };
        lines.push(format!(
            "def f{i}(xs: list[int], n: int) -> int:\n{change}    return f{}(xs, n - 1) + xs[0] if n else len(xs)\n",
            (i + 1) % n
        ));
    }
    let p = Project::new(&format!("bounds_list_cycle_{n}_{changes}"));
    p.write("m.py", &lines.join("\n\n"));
    p
}

/// The parameters a function only reads inside a long call cycle are its greatest fixpoint:
/// every member only reads the list until one changes it, and then none does. The walks over
/// each member's values take steps linear in the cycle.
#[test]
fn a_long_call_cycle_only_reads_its_list_until_one_member_changes_it() {
    let n = 2_000;
    let reads = past_budgets(
        n,
        &[],
        |n| list_cycle(n, false),
        |p| inspect_counted(p, "m.f0"),
    );
    assert_eq!(reads["only_reads"]["params"], json!(["xs"]));
    let changed = past_budgets(
        n,
        &[],
        |n| list_cycle(n, true),
        |p| inspect_counted(p, "m.f0"),
    );
    assert_eq!(changed["only_reads"]["params"], json!([]));
    assert_eq!(changed["only_reads"]["containers"], json!(["xs"]));
}

/// The modules of package `c`, each importing the next while it loads, the last one `json`.
fn import_chain(modules: usize) -> Project {
    let p = Project::new("bounds_import_chain");
    p.write("c/__init__.py", "");
    for i in 0..modules {
        let next = if i + 1 < modules {
            format!("import c.m{}\n", i + 1)
        } else {
            "import json\n".to_owned()
        };
        p.write(&format!("c/m{i}.py"), &next);
    }
    p
}

/// A module of many data classes whose fields read lazy imports, and of many functions
/// registered on a `singledispatch` function: each definition's annotations are read once, and
/// the decorator `register` is looked up by name, not by a scan of the functions per definition.
fn lazy_annotation_readers(n: usize) -> Project {
    let p = Project::new("bounds_lazy_annotation_readers");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\nrequires-python = \">=3.15\"\n",
    );
    let mut lines = vec![
        "from dataclasses import dataclass".to_owned(),
        "from functools import singledispatch".to_owned(),
    ];
    lines.extend((0..20).map(|k| format!("lazy import dep{k}")));
    lines.push("\n\n@singledispatch\ndef show(value): ...\n".to_owned());
    for i in 0..n {
        lines.push(format!("\n@dataclass\nclass C{i}:"));
        lines.extend((0..20).map(|k| format!("    f{k}: dep{k}.T")));
        lines.push(format!(
            "\n\n@show.register\ndef _(value: dep{}.T): ...",
            i % 20
        ));
    }
    p.write("m.py", &(lines.join("\n") + "\n"));
    p
}

#[test]
fn lazy_imports_many_annotation_readers_read_are_placed_in_linear_steps() {
    let report = past_budgets(500, &[], lazy_annotation_readers, |p| {
        imports_counted(p, "m")
    });
    let sites = report["modules"][0]["imports"].as_array().unwrap();
    let timings: Vec<&Value> = sites.iter().skip(2).map(|s| &s["timing"]).collect();
    assert_eq!(timings, vec![&json!("body"); 20]);
}

/// What a module at the head of a long chain of imports loads, and what every module of it
/// loads from outside the project (`ImportGraph::import_time`), are walked once.
#[test]
fn a_long_chain_of_imports_is_walked_once() {
    let modules = 10_000;
    let report = past_budgets(modules, &[], import_chain, |p| imports_counted(p, "c.m0"));
    let head = &report["modules"][0]["loads"];
    assert_eq!(head["project"].as_array().unwrap().len(), modules);
    assert_eq!(head["external"], json!(["json"]));
}

/// A module body of `try` statements that each import a module and then raise, so that each
/// `except ImportError` clause leads on to the rest of the module: the ends of the clause bodies
/// are found from one sweep of the module, not by a walk of the rest of it per clause.
#[test]
fn import_handlers_leading_on_to_the_rest_of_the_module_are_ended_once() {
    let n = 2_000;
    let shape = |n: usize| {
        let p = Project::new("bounds_import_handlers");
        let body: String = (0..n)
            .map(|i| {
                format!(
                    "try:\n    import optional_{i}\n    raise RuntimeError\nexcept ImportError:\n    pass\n"
                )
            })
            .collect();
        p.write("m.py", &body);
        p
    };
    let report = past_budgets(n, &[], shape, |p| imports_counted(p, "m"));
    let imports = report["modules"][0]["imports"].as_array().unwrap();
    assert_eq!(imports.len(), n);
    assert!(imports.iter().all(|s| s["guarded"] == true), "{report:#}");
}

/// The import of a `try` with many `except` clauses that do not match a missing module, the
/// last one naming `ImportError` and raising again: the clauses are followed through the walk
/// engine, one step each.
#[test]
fn import_handlers_with_many_nonmatching_clauses_are_followed_once() {
    let n = 2_000;
    let shape = |n: usize| {
        let p = Project::new("bounds_import_clauses");
        let clauses: String = (0..n)
            .map(|_| "except KeyError:\n    pass\n".to_string())
            .collect();
        p.write(
            "m.py",
            &format!("try:\n    import optional\n{clauses}except ImportError:\n    raise\n"),
        );
        p
    };
    let report = past_budgets(n, &[], shape, |p| imports_counted(p, "m"));
    let imports = report["modules"][0]["imports"].as_array().unwrap();
    assert_eq!(imports.len(), 1);
}

/// An async function calling itself from many sibling `try` statements with `except*` clauses,
/// each importing a module first and with a clause raising into the next: the blocks the
/// clauses raise into and the rest of each group are looked up in one table of the function, so
/// the import handlers, `EFF114` and `EFF118` follow each statement in constant time, never by
/// a scan of every group. The IR's size budget keeps one function under about a thousand such
/// statements, so the steps of the shape are compared with the shape `SCALE` times smaller.
#[test]
fn many_sibling_except_star_statements_take_linear_steps() {
    let n = 800;
    let shape = |n: usize| {
        let p = Project::new(&format!("bounds_except_star_{n}"));
        let mut body = "import anyio\n\n\nasync def walk(depth: int) -> None:\n".to_owned();
        for i in 0..n {
            body.push_str(&format!(
                "    try:\n        import optional_{i}\n        await walk(depth - 1)\n    except* KeyError:\n        raise\n    except* anyio.get_cancelled_exc_class():\n        await anyio.sleep(0)\n    except* ImportError:\n        pass\n"
            ));
        }
        p.write("m.py", &body);
        p
    };
    let diags = check_linear(n, shape);
    // Each statement's second clause takes the cancellation and awaits a checkpoint.
    let cleanups = diags.iter().filter(|d| d["rule_code"] == "EFF118").count();
    assert_eq!(cleanups, n);
}

/// Every module of a long chain asked at once: each walks the rest of the chain, so the walks
/// share one budget, past which the rest answer open.
#[test]
fn the_modules_of_a_long_chain_asked_at_once_share_one_budget() {
    let report = past_budgets(2_000, &["import_graph"], import_chain, |p| {
        imports_counted(p, "*")
    });
    let modules = report["modules"].as_array().unwrap();
    assert_eq!(modules[0]["module"], "c");
    assert!(modules[1]["loads"]["project"].is_array());
    assert_eq!(modules.last().unwrap()["loads"], Value::Null);
}

/// Modules importing each other: `sites` imports in all, `sqrt(sites)` modules each importing
/// every one, so the shape eight times smaller has an eighth of the imports.
fn import_clique(sites: usize) -> Project {
    let modules = (sites as f64).sqrt().round() as usize;
    let p = Project::new("bounds_import_clique");
    p.write("k/__init__.py", "");
    let body: String = (0..modules)
        .map(|j| format!("from . import m{j}\n"))
        .collect();
    for i in 0..modules {
        p.write(&format!("k/m{i}.py"), &body);
    }
    p
}

/// A clique of modules importing each other is one component of the import-time closure.
#[test]
fn modules_importing_each_other_share_one_fact() {
    let report = past_budgets(90_000, &[], import_clique, |p| imports_counted(p, "k.m0"));
    let loads = &report["modules"][0]["loads"];
    assert_eq!(loads["project"].as_array().unwrap().len(), 300);
}

/// `IMP101` selected in `p`.
fn selecting_import_cycles(p: Project) -> Project {
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"IMP101\"]\n",
    );
    p
}

/// The modules of package `c` in a ring, each importing the next while it loads and the last
/// importing the first, with `IMP101` selected.
fn import_ring(modules: usize) -> Project {
    let p = Project::new("bounds_import_ring");
    p.write("c/__init__.py", "");
    for i in 0..modules {
        p.write(
            &format!("c/m{i}.py"),
            &format!("import c.m{}\n", (i + 1) % modules),
        );
    }
    selecting_import_cycles(p)
}

/// A ring of modules is one group: its cycle is found once, through every module.
#[test]
fn a_ring_of_modules_importing_each_other_is_one_report() {
    let modules = 10_000;
    let diags = check_past_budgets(modules, &[], import_ring);
    let reports: Vec<&Value> = (diags.iter())
        .filter(|d| d["rule_code"] == "IMP101")
        .collect();
    assert_eq!(reports.len(), 1, "{reports:#?}");
    assert_eq!(reports[0]["path"], "c/m9999.py");
    assert_eq!(reports[0]["related"].as_array().unwrap().len(), modules - 1);
    // Every import of the ring is on its one cycle: one search over the ring shows it.
    assert_eq!(
        reports[0]["help"],
        "every import cycle of these modules goes through this import: move it into the \
         functions that use it"
    );
}

/// Every module of a clique imports every other: one group, whose shortest cycle the search
/// finds two modules in.
#[test]
fn a_clique_of_modules_importing_each_other_is_one_report() {
    let diags = check_past_budgets(90_000, &[], |sites| {
        selecting_import_cycles(import_clique(sites))
    });
    let reports: Vec<&Value> = (diags.iter())
        .filter(|d| d["rule_code"] == "IMP101")
        .collect();
    assert_eq!(reports.len(), 1, "{reports:#?}");
    assert_eq!(reports[0]["path"], "k/m1.py");
    assert!(
        (reports[0]["message"].as_str().unwrap())
            .ends_with("one of the cycles of 300 modules that import each other"),
        "{reports:#?}"
    );
}

/// `pairs` import cycle groups of two modules each, half in package `c` and half in `d`, with
/// `IMP101` selected and the baseline `base.toml`.
fn import_cycle_pairs(pairs: usize) -> Project {
    let p = Project::new(&format!("bounds_import_cycle_pairs_{pairs}"));
    p.write("c/__init__.py", "");
    p.write("d/__init__.py", "");
    for i in 0..pairs {
        let package = if i % 2 == 0 { "c" } else { "d" };
        p.write(
            &format!("{package}/a{i}.py"),
            &format!("import {package}.b{i}\n"),
        );
        p.write(
            &format!("{package}/b{i}.py"),
            &format!("import {package}.a{i}\n"),
        );
    }
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki]\nbaseline = \"base.toml\"\n\n\
         [tool.heki.lint]\nselect = [\"IMP101\"]\n",
    );
    p
}

/// The time to record the baseline of [`import_cycle_pairs`], check against it, record it again
/// over `d` (keeping the entries of `c`), and upgrade it, with the number of entries upgraded.
fn baseline_round(pairs: usize) -> (usize, std::time::Duration) {
    let p = import_cycle_pairs(pairs);
    let started = std::time::Instant::now();
    run(&p, &["check", "--no-cache", "--update-baseline", "."], &[0]);
    run(&p, &["check", "--no-cache", "."], &[0]);
    run(&p, &["check", "--no-cache", "--update-baseline", "d"], &[0]);
    let older: String = (p.read("base.toml").lines())
        .map(|line| {
            if line.starts_with("written-by = ") {
                "written-by = \"0.0.1\"\n".to_owned()
            } else {
                format!("{line}\n")
            }
        })
        .collect();
    p.write("base.toml", &older);
    let upgraded = run(
        &p,
        &[
            "baseline",
            "upgrade",
            "--no-cache",
            "--output-format",
            "json",
        ],
        &[0],
    );
    let elapsed = started.elapsed();
    let upgraded: Value = serde_json::from_slice(&upgraded).unwrap();
    assert_eq!(upgraded["changes"], json!([]), "{upgraded:#}");
    let entries = p
        .read("base.toml")
        .matches("rule_code = \"IMP101\"")
        .count();
    (entries, elapsed)
}

/// Thousands of import cycle groups against as many baseline entries: each group looks up the
/// entries that list its modules, never compares itself with every entry, so recording,
/// checking, recording over part of the project, and upgrading take time linear in the groups,
/// within a linear bound of the shape `SCALE` times smaller.
#[test]
fn many_import_cycle_groups_match_the_baseline_in_linear_time() {
    let pairs = 16_384;
    let (small_entries, entries) = timed_linear(pairs / SCALE, pairs, baseline_round);
    assert_eq!((small_entries, entries), (pairs / SCALE, pairs));
}

/// The owner of the keys `heki baseline upgrade` compares to pair entries with reports.
const UPGRADE_PAIRING: &str = "heki_diagnostics::RatchetBaseline::upgrade_pairs";

/// `functions` functions reading a name an effect boundary forbids, a hundred to a module, and
/// the baseline `base.toml` of their reports as an older heki would have written it, each target
/// spelled another way.
fn respelled_baseline(functions: usize) -> Project {
    let p = Project::new(&format!("bounds_upgrade_pairs_{functions}"));
    p.write("pkg/__init__.py", "")
        .write("pkg/api.py", "LIMIT = 3\n");
    for module in 0..functions.div_ceil(100) {
        let views: String = (module * 100..functions.min(module * 100 + 100))
            .map(|i| format!("def view{i}():\n    return api.LIMIT\n\n\n"))
            .collect();
        p.write(
            &format!("pkg/views{module}.py"),
            &format!("from pkg import api\n\n\n{views}"),
        );
    }
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki]\nbaseline = \"base.toml\"\n\n\
         [tool.heki.lint]\nselect = [\"EFF201\"]\n\n\
         [[tool.heki.effect-boundaries]]\nname = \"views\"\nscopes = [\"pkg.*\"]\n\
         forbid-reads = [\"pkg.api.LIMIT\"]\n",
    );
    run(&p, &["check", "--no-cache", "--update-baseline", "."], &[0]);
    let older: String = (p.read("base.toml").lines())
        .map(|line| {
            if line.starts_with("written-by = ") {
                "written-by = \"0.0.1\"\n".to_owned()
            } else if line == "version = 8" {
                "version = 7\n".to_owned()
            } else {
                line.replace("target = \"reads:", "target = \"views:") + "\n"
            }
        })
        .collect();
    p.write("base.toml", &older);
    p
}

/// The steps of `heki baseline upgrade --walk-steps` on [`respelled_baseline`], after checking
/// that each entry took the key of its function's report.
fn upgrade_steps(functions: usize) -> StepsByOwner {
    let p = respelled_baseline(functions);
    let path = p.dir.join(".walk-steps.json");
    let steps = ["--walk-steps", path.to_str().unwrap()];
    let args = [
        &[
            "baseline",
            "upgrade",
            "--no-cache",
            "--output-format",
            "json",
        ][..],
        &steps,
    ]
    .concat();
    let upgrade: Value = serde_json::from_slice(&run(&p, &args, &[0])).unwrap();
    let changes = upgrade["changes"].as_array().unwrap();
    let rekeyed = (changes.iter())
        .filter(|change| change["cause"] == "rekeyed-target")
        .count();
    assert_eq!((changes.len(), rekeyed), (functions, functions));
    walk_steps(&path)
}

/// Thousands of entries of an older baseline, each taking the key of the one report of its
/// function: the pairing looks up the keys of each side sharing a function or a target with the
/// other, never compares every entry with every report, so the keys it compares grow linearly
/// with the entries, within a linear bound of the shape `SCALE` times smaller.
#[test]
fn an_upgrade_pairs_thousands_of_entries_with_their_reports_in_linear_steps() {
    let functions = 4096;
    let small = upgrade_steps(functions / SCALE);
    let large = upgrade_steps(functions);
    let pairing = large[&(UPGRADE_PAIRING.to_owned(), None)].taken;
    assert!(
        pairing >= MIN_BOUNDED_STEPS,
        "{pairing} steps of the pairing at size {functions}"
    );
    assert_eq!(step_growth(&small, &large), Vec::<(String, String)>::new());
}

/// The modules of package `f` in a ring, each importing a name from the next before it binds
/// its own, with `IMP102` selected: importing any of them first fails at the module before it,
/// after a run through the whole ring.
fn failing_ring(modules: usize) -> Project {
    let p = Project::new("bounds_failing_ring");
    p.write("f/__init__.py", "");
    for i in 0..modules {
        p.write(
            &format!("f/m{i}.py"),
            &format!(
                "from f.m{} import f\n\n\ndef f():\n    return 1\n",
                (i + 1) % modules
            ),
        );
    }
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"IMP102\"]\n",
    );
    p
}

/// Every module of the ring is an entry, and each run walks the ring: the runs share one budget
/// proportional to the import graph, which the full ring spends; the runs before it report.
#[test]
fn the_runs_of_the_entries_of_one_cycle_share_one_budget() {
    let modules = 10_000;
    let diags = check_past_budgets(modules, &["import_failures"], failing_ring);
    let reports: Vec<&Value> = (diags.iter())
        .filter(|d| d["rule_code"] == "IMP102")
        .collect();
    assert!(
        !reports.is_empty() && reports.len() < modules,
        "{}",
        reports.len()
    );
    // The imports on every cycle of the ring are found by one search, shared by its reports.
    assert!(
        (reports.iter()).all(|d| d["help"]
            == "every import cycle of these modules goes through this import: move it into \
                the functions that use it"),
        "{:#?}",
        reports[0]
    );
}

/// The package `pkg`, whose `pkg.a` imported first fails in `pkg/b.py`, with `plugins` modules
/// under `pkg.plugins` and as many functions each importing one of them by a name heki reads up
/// to the package (`f"pkg.plugins.{name}"`), with `IMP102` selected: each of these imports may
/// load every plugin.
fn plugins_imported_by_prefix(plugins: usize) -> Project {
    let p = Project::new("bounds_plugins_imported_by_prefix");
    p.write("pkg/__init__.py", "");
    p.write(
        "pkg/a.py",
        "from pkg.b import helper_b\n\n\ndef helper_a():\n    return 1\n",
    );
    p.write(
        "pkg/b.py",
        "def helper_b():\n    return 2\n\n\nfrom pkg.a import helper_a\n",
    );
    p.write("pkg/plugins/__init__.py", "");
    let mut loader = String::from("import importlib\n");
    for i in 0..plugins {
        p.write(&format!("pkg/plugins/p{i}.py"), "");
        loader.push_str(&format!(
            "\n\ndef load_{i}(name):\n    return importlib.import_module(f\"pkg.plugins.{{name}}\")\n"
        ));
    }
    p.write("pkg/loader.py", &loader);
    p.write(
        "pyproject.toml",
        "[project]\nname = \"pkg\"\nversion = \"0\"\n\n[tool.heki.lint]\nselect = [\"IMP102\"]\n",
    );
    p
}

/// Whether the package may load modules dynamically is one walk through what its imports may
/// load, where an import by prefix may load every plugin: it takes a step per module, past a
/// budget proportional to the import graph, and the failure's premise stays open there.
#[test]
fn the_walk_through_imports_by_prefix_stops_at_its_budget() {
    let diags = check_past_budgets(
        2_000,
        &["import_dynamic_loading"],
        plugins_imported_by_prefix,
    );
    let reports: Vec<&Value> = (diags.iter())
        .filter(|d| d["rule_code"] == "IMP102")
        .collect();
    assert_eq!(reports.len(), 1, "{reports:#?}");
    assert_eq!(reports[0]["path"], "pkg/b.py");
    assert_eq!(reports[0]["certainty"], "heuristic");
}

/// A package whose `__init__` imports thousands of submodules, each importing `json`.
fn package_of_submodules(submodules: usize) -> Project {
    let p = Project::new("bounds_import_package");
    let init: String = (0..submodules)
        .map(|i| format!("from . import s{i}\n"))
        .collect();
    p.write("p/__init__.py", &init);
    for i in 0..submodules {
        p.write(&format!("p/s{i}.py"), "import json\n");
    }
    p
}

/// What a package loading thousands of submodules loads is joined once per submodule.
#[test]
fn a_package_loading_thousands_of_submodules_joins_each_once() {
    let report = past_budgets(2_000, &[], package_of_submodules, |p| {
        imports_counted(p, "p")
    });
    let loads = &report["modules"][0]["loads"];
    assert_eq!(loads["project"].as_array().unwrap().len(), 2_000);
    assert_eq!(loads["external"], json!(["json"]));
}

/// A Python 3.15 project of one module `m`, `source`.
fn lazy_module(source: &str) -> Project {
    let p = Project::new("bounds_lazy_imports");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"m\"\nrequires-python = \">=3.15\"\n",
    )
    .write("m.py", source);
    p
}

/// A lazy name bound on each branch of an `if`, read after each of `reads` more branches.
fn lazy_name_read_after_branches(reads: usize) -> Project {
    let mut src = "\
import sys
if sys.version_info >= (3, 15):
    lazy import tomllib as toml
else:
    lazy import tomli as toml
"
    .to_owned();
    for i in 0..reads {
        src += &format!("if sys.argv:\n    pass\nV{i} = toml.loads\n");
    }
    lazy_module(&src)
}

/// The reads of a lazy name bound more than once share the walk back to its bindings.
#[test]
fn the_reads_of_a_lazy_name_share_the_walk_to_its_bindings() {
    let report = past_budgets(2_000, &[], lazy_name_read_after_branches, |p| {
        imports_counted(p, "m")
    });
    let sites = report["modules"][0]["imports"].as_array().unwrap();
    let timings: Vec<&Value> = sites.iter().map(|s| &s["timing"]).collect();
    assert_eq!(timings, [&json!("body"); 3]);
}

/// `names` lazy names each bound on two branches, read after `names` more branches: each
/// name's walk passes every branch, so the walks share one budget, past which the bindings of
/// the rest are open.
fn lazy_names_read_after_branches(names: usize) -> Project {
    let mut src = "import sys\n".to_owned();
    for i in 0..names {
        src += &format!(
            "if sys.argv:\n    lazy import json as n{i}\nelse:\n    lazy import csv as n{i}\n"
        );
    }
    for _ in 0..names {
        src += "if sys.argv:\n    pass\n";
    }
    for i in 0..names {
        src += &format!("V{i} = n{i}\n");
    }
    lazy_module(&src)
}

#[test]
fn the_walks_to_the_bindings_of_many_lazy_names_share_one_budget() {
    let report = past_budgets(
        500,
        &["lazy_imports"],
        lazy_names_read_after_branches,
        |p| imports_counted(p, "m"),
    );
    let sites = report["modules"][0]["imports"].as_array().unwrap();
    assert_eq!(sites[1]["timing"], "body");
    assert_eq!(sites.last().unwrap()["timing"], Value::Null);
}

/// PEP 735 groups including each other along many paths: `layers` layers of two groups, each
/// including both groups of the next layer, the last one naming a requirement.
fn layered_dependency_groups(layers: usize) -> Project {
    let mut toml = "[project]\nname = \"acme\"\n[dependency-groups]\n".to_owned();
    for layer in 0..layers {
        for side in ["a", "b"] {
            let includes = if layer + 1 < layers {
                format!(
                    "{{include-group = \"a{0}\"}}, {{include-group = \"b{0}\"}}",
                    layer + 1
                )
            } else {
                "\"pytest\"".to_owned()
            };
            toml += &format!("{side}{layer} = [{includes}]\n");
        }
    }
    let p = Project::new("bounds_dependency_groups");
    p.write("pyproject.toml", &toml)
        .write("acme/__init__.py", "");
    p
}

/// Reading the groups expands each group once per group asked, not once per path to it: 40
/// layers have 2^40 paths.
#[test]
fn dependency_groups_included_along_many_paths_are_read_once_each() {
    check(&layered_dependency_groups(40));
}

/// The package `d`, named like the project, whose `__init__` starts a chain of modules each
/// importing the next while it loads. The last imports a distribution of an extra. `IMP302`
/// selected.
fn dependency_chain(modules: usize) -> Project {
    let p = Project::new("bounds_dependency_chain");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"d\"\ndependencies = []\n\n[project.optional-dependencies]\nredis = [\"redis\"]\n\n[tool.heki.lint]\nselect = [\"IMP302\"]\n",
    );
    p.write("d/__init__.py", "import d.m0\n");
    for i in 0..modules {
        let next = if i + 1 < modules {
            format!("import d.m{}\n", i + 1)
        } else {
            "import redis\n".to_owned()
        };
        p.write(&format!("d/m{i}.py"), &next);
    }
    p
}

/// What the base module loads is walked once: the import of the extra's distribution is
/// reported with the whole chain from the package.
#[test]
fn what_a_long_chain_loads_from_the_package_is_walked_once() {
    let modules = 10_000;
    let diags = check_past_budgets(modules, &[], dependency_chain);
    let reports: Vec<String> = (diags.iter())
        .map(|d| format!("{} {}", d["path"].as_str().unwrap(), d["rule_code"]))
        .collect();
    assert_eq!(reports, ["d/m9999.py \"IMP302\""], "{reports:#?}");
    let extra = (diags.iter()).find(|d| d["rule_code"] == "IMP302").unwrap();
    assert_eq!(extra["related"].as_array().unwrap().len(), modules);
    // One search over what the base module loads shows every import of the chain carries it.
    assert_eq!(
        extra["help"],
        "every chain of imports from a top-level package or an entry point's module to \
         `d.m9999` goes through the import of `d.m9999` in `d.m9998`: move it into the \
         functions of `d.m9998` that use it"
    );
}

/// [`import_chain`] with an `import-boundaries` contract walking what `importers` import, which
/// forbids the module at the end of the chain.
fn import_chain_with_contract(modules: usize, importers: &str) -> Project {
    import_chain_reaching(modules, importers, "all")
}

/// [`import_chain_with_contract`] with `reach`.
fn import_chain_reaching(modules: usize, importers: &str, reach: &str) -> Project {
    let p = import_chain(modules);
    p.write(
        "pyproject.toml",
        &format!(
            "[project]\nname = \"t\"\n\n[[tool.heki.import-boundaries]]\nname = \"no-json\"\nimporters = [\"{importers}\"]\nforbid-imports = [\"json\"]\nreach = \"{reach}\"\n"
        ),
    );
    p
}

/// With `reach = "import-time"`, the import every chain to the forbidden module goes through is
/// found by one search over what the importer loads.
#[test]
fn the_import_a_long_chain_of_a_contract_goes_through_is_found_once() {
    let modules = 10_000;
    let diags = check_past_budgets(modules, &[], |n| {
        import_chain_reaching(n, "c.m0", "import-time")
    });
    let report: Vec<&Value> = (diags.iter())
        .filter(|d| d["rule_code"] == "IMP201")
        .collect();
    assert_eq!(report.len(), 1, "{report:#?}");
    assert_eq!(
        report[0]["help"],
        "every chain of imports from `c.m0` to `json` goes through the import of `json` in \
         `c.m9999`: move it into the functions of `c.m9999` that use it"
    );
}

/// A module importing thousands of forbidden modules of the project, each a report of a
/// contract with `reach = "import-time"`.
fn forbid_imports_of_one_module(modules: usize) -> Project {
    let p = Project::new("bounds_forbid_imports");
    p.write("c/__init__.py", "");
    let imports: String = (0..modules).map(|i| format!("import c.f{i}\n")).collect();
    p.write("c/m0.py", &imports);
    for i in 0..modules {
        p.write(&format!("c/f{i}.py"), "");
    }
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[[tool.heki.import-boundaries]]\nname = \"no-f\"\nimporters = [\"c.m0\"]\nforbid-imports = [\"c.f*\"]\nreach = \"import-time\"\n",
    );
    p
}

/// Thousands of forbidden imports of one module under `reach = "import-time"`: shared
/// post-dominator cut tables build each target's reversed graph over only the nodes reaching it,
/// so every report names its cut in linear time without spending `import_cuts`.
#[test]
fn the_import_searches_of_one_walk_share_one_budget() {
    let modules = 2_000;
    let diags = check_linear(modules, forbid_imports_of_one_module);
    let helps: Vec<&Value> = (diags.iter())
        .filter(|d| d["rule_code"] == "IMP201")
        .map(|d| &d["help"])
        .collect();
    assert_eq!(helps.len(), modules);
    let named = |help: &&Value| help.as_str().is_some_and(|h| h.contains("goes through"));
    assert!(helps.iter().all(named), "{:#?}", helps[modules - 1]);
}

/// The walk of an `import-boundaries` contract with `reach` from the head of a long chain of
/// imports visits each module once, and reports the module at its end with the whole chain.
#[test]
fn an_import_contract_walks_a_long_chain_once() {
    let modules = 10_000;
    let diags = check_past_budgets(modules, &[], |n| import_chain_with_contract(n, "c.m0"));
    let report: Vec<&Value> = (diags.iter())
        .filter(|d| d["rule_code"] == "IMP201")
        .collect();
    assert_eq!(report.len(), 1, "{report:#?}");
    assert_eq!(report[0]["target"], "json");
    assert_eq!(report[0]["related"].as_array().unwrap().len(), modules - 1);
}

/// Every module of a long chain judged at once: the report of each holds the rest of the chain,
/// so the reports grow with the square of the chain. The importers share one budget, past which
/// those left report nothing.
#[test]
fn the_importers_of_an_import_contract_share_one_budget() {
    let diags = check_past_budgets(2_000, &["import_boundaries"], |n| {
        import_chain_with_contract(n, "c.*")
    });
    let reported: Vec<&str> = (diags.iter())
        .filter(|d| d["rule_code"] == "IMP201")
        .map(|d| d["path"].as_str().unwrap())
        .collect();
    assert!(reported.contains(&"c/m0.py"), "{reported:?}");
    assert!(!reported.contains(&"c/m1999.py"), "{reported:?}");
}

/// The modules of package `c`, each importing up to five of the 200 before it while it loads, the
/// first one `json`, under an `import-boundaries` contract over all of them that forbids `json`
/// with `reach = "all"` (and `extra`, more keys of the contract): a large project whose core
/// module imports a forbidden library.
fn import_lattice(modules: usize, extra: &str) -> Project {
    let p = Project::new("bounds_import_lattice");
    p.write(
        "pyproject.toml",
        &format!(
            "[project]\nname = \"t\"\n\n[[tool.heki.import-boundaries]]\nname = \"no-json\"\nimporters = [\"c.*\"]\nforbid-imports = [\"json\"]\nreach = \"all\"\n{extra}"
        ),
    );
    p.write("c/__init__.py", "");
    p.write("c/m0.py", "import json\n");
    for i in 1..modules {
        let imports: String = ([1, 7, 31, 97, 199].into_iter())
            .filter(|&back| back <= i)
            .map(|back| format!("import c.m{}\n", i - back))
            .collect();
        p.write(&format!("c/m{i}.py"), &imports);
    }
    p
}

/// The IMP201 reports of `diags`, by file.
fn import_reports_by_file(diags: &[Value]) -> BTreeMap<&str, usize> {
    let mut out = BTreeMap::new();
    for d in diags.iter().filter(|d| d["rule_code"] == "IMP201") {
        *out.entry(d["path"].as_str().unwrap()).or_default() += 1;
    }
    out
}

/// The walks from the importers of one contract share what they reach: thousands of importers,
/// each leading through hundreds of the others to the forbidden module, are each reported, from
/// one walk back from that module instead of a walk over the others from each importer.
#[test]
fn the_importers_of_an_import_contract_share_their_walks() {
    let modules = 2_000;
    let diags = check_linear(modules, |n| import_lattice(n, ""));
    let reported = import_reports_by_file(&diags);
    assert_eq!(reported.len(), modules, "{reported:?}");
    assert!(reported.values().all(|&n| n == 1), "{reported:?}");
}

/// The walks that judge which allowance entries of a contract its importers use share one
/// bounded multi-source walk per blocked parent-package group, staying linear on thousands of
/// importers in a shared lattice.
#[test]
fn the_walks_judging_the_allowances_of_an_import_contract_share_one_budget() {
    let modules = 2_000;
    let extra = "allow-imports = [\"c.m0\"]\nunused-allowances = \"warning\"\n";
    let diags = check_linear(modules, |n| import_lattice(n, extra));
    assert_eq!(import_reports_by_file(&diags).len(), modules);
}

/// A module importing another in many places is one step back into it: thousands of functions
/// of the importer each import the same registry, whose functions each import a module the
/// contract forbids. The walk back from each forbidden module counts every module listing the
/// one it reaches, and the importer reaches the registry once.
#[test]
fn the_walks_back_from_the_reported_modules_take_a_module_imported_many_times_once() {
    let modules = 2_000;
    let diags = check_linear(modules, |n| {
        let p = Project::new("bounds_import_registry");
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[[tool.heki.import-boundaries]]\nname = \"no-vendor\"\nimporters = [\"wrappers\"]\nforbid-imports = [\"vendor*\"]\nreach = \"all\"\n",
        );
        let wrappers: String = (0..n)
            .map(|i| format!("def load_{i}():\n    import registry\n\n    return registry\n\n\n"))
            .collect();
        let registry: String = (0..n)
            .map(|i| format!("def load_{i}():\n    import vendor{i}\n\n    return vendor{i}\n\n\n"))
            .collect();
        p.write("wrappers.py", &wrappers);
        p.write("registry.py", &registry);
        p
    });
    let reports = diags.iter().filter(|d| d["rule_code"] == "IMP201").count();
    assert_eq!(reports, modules);
}

/// The walks back from the modules a contract reports, one from each, share one budget: the head
/// of a long chain of imports, under a contract forbidding every module of the chain, would walk
/// back from each over the chain before it. Past it, each importer walks on its own, and the head
/// reports every module of the chain (counted in the concise output, which leaves out the chains
/// that the reports grow with the square of).
#[test]
fn the_walks_back_from_the_reported_modules_share_one_budget() {
    let modules = 600;
    let reports = past_budgets(
        modules,
        &["import_reach_tables"],
        |n| {
            let p = import_chain(n);
            p.write(
                "pyproject.toml",
                "[project]\nname = \"t\"\n\n[[tool.heki.import-boundaries]]\nname = \"chain\"\nimporters = [\"c.m0\"]\nforbid-imports = [\"c.m*\"]\nreach = \"all\"\n",
            );
            p
        },
        |p| {
            let path = p.dir.join(".walk-steps.json");
            let steps = ["--walk-steps", path.to_str().unwrap(), "."];
            let args = [
                &["check"][..],
                &EVERY_RULE,
                &["--output-format", "concise"],
                &steps,
            ]
            .concat();
            let out = String::from_utf8(run(p, &args, &[0, 1])).unwrap();
            let reports = out.lines().filter(|l| l.contains(" IMP201 ")).count();
            (reports, walk_steps(&path))
        },
    );
    assert_eq!(reports, modules - 1);
}

/// `importers` modules `a.r{i}`, each taking a name of `c.f{j}` for every `j` below `takers`,
/// every `c.f{j}` importing the head of a chain of `modules` modules whose last one imports a
/// module of `a`, under an `import-boundaries` contract with `reach = "all"` over them and
/// `b.r0`, whose `allow-imports` entry names every name taken. The package `a` imports the
/// forbidden module, and holds every importer but `b.r0`, so a walk from `a` does not enter it:
/// each step the entry stops is searched past it, where nothing breaks the contract.
fn name_steps_into_a_chain(importers: usize, takers: usize, modules: usize) -> Project {
    let p = Project::new("bounds_name_steps");
    p.write("a/__init__.py", "import json\n");
    p.write("a/leaf.py", "");
    p.write("b/__init__.py", "");
    p.write("b/r0.py", "");
    p.write("c/__init__.py", "");
    let takes: String = (0..takers)
        .map(|j| format!("from c.f{j} import helper as h{j}\n"))
        .collect();
    for i in 0..importers {
        p.write(&format!("a/r{i}.py"), &takes);
    }
    for j in 0..takers {
        p.write(
            &format!("c/f{j}.py"),
            "import c.t0\n\n\ndef helper():\n    pass\n",
        );
    }
    for i in 0..modules {
        let next = if i + 1 < modules {
            format!("import c.t{}\n", i + 1)
        } else {
            "import a.leaf\n".to_owned()
        };
        p.write(&format!("c/t{i}.py"), &next);
    }
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[[tool.heki.import-boundaries]]\nname = \"no-json\"\nimporters = [\"a.r*\", \"b.r0\"]\nforbid-imports = [\"json\"]\nallow-imports = [\"c.f*.helper\"]\nreach = \"all\"\nunused-allowances = \"error\"\n",
    );
    p
}

/// The judgments past the steps one walk stops by names ask each module past them once: an
/// importer taking thousands of names of modules that all lead into one long chain searches
/// the chain once.
#[test]
fn the_steps_one_walk_stops_by_names_are_judged_past_them_once() {
    let n = 3_000;
    let steps = past_budgets(
        n,
        &[],
        |n| name_steps_into_a_chain(1, n, n),
        |p| {
            let (_, steps) = check_counted(p);
            (steps.clone(), steps)
        },
    );
    let judged = steps[&("import_named_cuts".to_owned(), None)];
    assert!(judged.taken >= 2 * n as u64, "{judged:?}");
}

/// The judgments past the steps the walks of one contract stop by names share dead-sets per
/// blocked parent-package group: thousands of importers in one package taking a name that leads
/// into a long chain search the chain once.
#[test]
fn the_steps_the_walks_of_a_contract_stop_by_names_share_one_budget() {
    check_linear(2_000, |n| name_steps_into_a_chain(n, 1, n));
}

/// `levels` levels of two modules each, every module star-importing both modules of the next
/// level and the last level's second module importing the first module back, with a blocking
/// `near` two levels down and a blocking `far` on the last level, which a function calls each
/// through the first module.
fn star_import_lattice(levels: usize) -> Project {
    let p = Project::new(&format!("bounds_star_lattice_{levels}"));
    p.write("pkg/__init__.py", "");
    let blocking = |name: &str| format!("import time\n\n\ndef {name}(url):\n    time.sleep(1)\n");
    for level in 0..levels {
        let next = level + 1;
        for side in ["a", "b"] {
            let mut text = if next < levels {
                format!("from pkg.l{next}a import *\nfrom pkg.l{next}b import *\n")
            } else if side == "b" {
                "from pkg.l0a import *\n".to_owned()
            } else {
                String::new()
            };
            if side == "a" && (level == 2 || next == levels) {
                let name = if level == 2 { "near" } else { "far" };
                text.push_str(&blocking(name));
            }
            p.write(&format!("pkg/l{level}{side}.py"), &text);
        }
    }
    p.write(
        "pkg/users.py",
        "from pkg.l0a import far, near\n\n\nasync def use_near(url):\n    near(url)\n\n\nasync def use_far(url):\n    far(url)\n",
    );
    p
}

/// The functions `EFF101` reports.
fn blocking_callers(found: &[Value]) -> Vec<String> {
    found
        .iter()
        .filter(|d| d["rule_code"] == "EFF101")
        .map(|d| d["qualname"].as_str().unwrap().to_owned())
        .collect()
}

/// Deciding the name a star import binds reads each module once, however many paths of star
/// imports reach it and around the cycle back to the first module; a call through it is
/// followed at most `MAX_ALIAS_CHASE` star imports deep, past which the name is open.
#[test]
fn star_imports_are_followed_a_bounded_depth() {
    assert_eq!(
        blocking_callers(&check(&star_import_lattice(6))),
        ["use_near", "use_far"]
    );
    assert_eq!(
        blocking_callers(&check_linear(8 * SCALE, star_import_lattice)),
        ["use_near"]
    );
}

/// A public module star-importing the first of a chain of `levels` private modules, each
/// star-importing the next and the last importing the first back, with a public class holding a
/// blocking function on every level, constructed there, which a function calls through an
/// instance of the last level's class.
fn star_reexported_chain(levels: usize) -> Project {
    let p = Project::new(&format!("bounds_star_reexported_{levels}"));
    p.write("pkg/__init__.py", "from pkg._c0 import *\n");
    for level in 0..levels {
        let next = (level + 1) % levels;
        let text = format!(
            "import time\n\nfrom pkg._c{next} import *\n\n\ndef nap{level}():\n    time.sleep(1)\n\n\n\
             class Store{level}:\n    def __init__(self, hook):\n        self.hook = hook\n\n\n\
             ITEMS{level} = (Store{level}(nap{level}),)\n"
        );
        p.write(&format!("pkg/_c{level}.py"), &text);
    }
    let last = levels - 1;
    p.write(
        "pkg/users.py",
        &format!(
            "from typing import TYPE_CHECKING\n\nif TYPE_CHECKING:\n    from pkg._c{last} import Store{last}\n\n\n\
             async def use(store: \"Store{last}\"):\n    store.hook()\n"
        ),
    );
    p
}

/// The names a public module's star imports bind through a chain of private modules are read
/// once per module of the chain: each class the chain holds is reachable from outside, so the
/// call through its attribute stays unresolved at every size.
#[test]
fn star_imports_through_private_modules_are_read_once_each() {
    assert_eq!(
        blocking_callers(&check(&star_reexported_chain(4))),
        Vec::<String>::new()
    );
    assert_eq!(
        blocking_callers(&check_linear(8 * SCALE, star_reexported_chain)),
        Vec::<String>::new()
    );
}

/// A chain of `n` modules, each star-importing the next, with a blocking `near` on the third
/// and a blocking `far` on the last, which a function calls each through the first module.
fn star_import_chain(n: usize) -> Project {
    let p = Project::new(&format!("bounds_star_chain_{n}"));
    p.write("pkg/__init__.py", "");
    let blocking = |name: &str| format!("import time\n\n\ndef {name}(url):\n    time.sleep(1)\n");
    for i in 0..n {
        let mut text = if i + 1 < n {
            format!("from pkg.c{} import *\n", i + 1)
        } else {
            String::new()
        };
        if i == 2 {
            text.push_str(&blocking("near"));
        } else if i + 1 == n {
            text.push_str(&blocking("far"));
        }
        p.write(&format!("pkg/c{i}.py"), &text);
    }
    p.write(
        "pkg/users.py",
        "from pkg.c0 import far, near\n\n\nasync def use_near(url):\n    near(url)\n\n\nasync def use_far(url):\n    far(url)\n",
    );
    p
}

/// Deciding the name a chain of star imports binds follows at most `MAX_STAR_IMPORT_DEPTH`
/// star imports, each a level of the native stack: past it the name is open, and the check
/// does not overflow the stack.
#[test]
fn a_long_chain_of_star_imports_is_followed_a_bounded_depth() {
    assert_eq!(
        blocking_callers(&check(&star_import_chain(6))),
        ["use_near", "use_far"]
    );
    assert_eq!(
        blocking_callers(&check(&star_import_chain(4000))),
        ["use_near"]
    );
}

/// A package star-importing a module whose `__all__`, a list or else a tuple, lists `n` names it
/// binds, the last a blocking function, which a function calls through the package.
fn star_import_of_a_long_all(n: usize, list: bool) -> Project {
    let p = Project::new(&format!("bounds_star_all_{n}_{list}"));
    p.write("pkg/__init__.py", "from pkg._names import *\n");
    let mut names: Vec<String> = (1..n).map(|k| format!("\"name{k}\"")).collect();
    names.push("\"fetch\"".to_owned());
    let (open, close) = if list { ("[", "]") } else { ("(", ")") };
    let bound: String = (1..n).map(|k| format!("name{k} = {k}\n")).collect();
    p.write(
        "pkg/_names.py",
        &format!(
            "import time\n\n__all__ = {open}{}{close}\n\n{bound}\n\ndef fetch(url):\n    time.sleep(1)\n",
            names.join(", ")
        ),
    );
    p.write(
        "pkg/users.py",
        "from pkg import fetch\n\n\nasync def use(url):\n    fetch(url)\n",
    );
    p
}

/// A star import binds the names of an `__all__` of at most 4,096 names
/// (`resolver::stores::MAX_EXPORTS`), each name it binds looked up in the list: past them the
/// names it binds are open.
#[test]
fn an_all_past_its_name_bound_leaves_a_star_import_open() {
    for list in [true, false] {
        let shape = |n: usize| star_import_of_a_long_all(n, list);
        assert_eq!(blocking_callers(&check(&shape(4096))), ["use"], "{list}");
        assert_eq!(
            blocking_callers(&check_linear(8192, shape)),
            Vec::<String>::new(),
            "{list}"
        );
    }
}

/// A module of `n` functions, the first of which blocks, a table binding a key to each, and an
/// `async def` calling the first through its key.
fn table_of(n: usize) -> String {
    let mut out = vec!["import time".to_owned(), String::new()];
    for k in 0..n {
        let body = if k == 0 { "time.sleep(1)" } else { "pass" };
        out.push(format!("\ndef f{k}():\n    {body}\n"));
    }
    let entries: Vec<String> = (0..n).map(|k| format!("\"k{k}\": f{k}")).collect();
    out.push(format!("\nTABLE = {{{}}}\n", entries.join(", ")));
    out.push("\nasync def handle():\n    TABLE[\"k0\"]()\n".to_owned());
    out.join("\n")
}

/// A table keeps at most 256 entries (`resolver::stores::TABLE_ENTRIES`): past them a key gives
/// no value, and the values of more than eight functions are no value either.
#[test]
fn a_table_past_its_entry_bound_gives_no_item() {
    let shape = |n: usize| {
        let p = Project::new(&format!("bounds_table_{n}"));
        p.write("m.py", &table_of(n));
        p
    };
    let blocking = |found: Vec<Value>| found.iter().filter(|d| d["rule_code"] == "EFF101").count();
    assert_eq!(blocking(check(&shape(256))), 1);
    assert_eq!(blocking(check_linear(2048, shape)), 0);
}

/// A class binding `RUN` to a blocking function, `n` subclasses binding it again, and an
/// `async def` calling it on an instance of the class, and another calling what it reads.
fn aliased_family(n: usize) -> String {
    let mut out = vec![
        "import time".to_owned(),
        String::new(),
        "\ndef run():\n    time.sleep(1)\n".to_owned(),
        "\nclass Base:\n    RUN = staticmethod(run)\n".to_owned(),
    ];
    for k in 0..n {
        out.push(format!(
            "\nclass Sub{k}(Base):\n    RUN = staticmethod(run)\n"
        ));
    }
    out.push("\nasync def handle(base: Base):\n    base.RUN()\n".to_owned());
    out.push("\nasync def handle_read(base: Base):\n    run = base.RUN\n    run()\n".to_owned());
    out.join("\n")
}

/// A call through a class attribute bound to a function, and a read of it, follow at most 64
/// classes the receiver may be (`resolver::DISPATCH_CLASS_LIMIT`), as the implementations of a
/// method do.
#[test]
fn class_aliases_past_the_dispatch_limit_run_unknown_code() {
    let shape = |n: usize| {
        let p = Project::new(&format!("bounds_class_aliases_{n}"));
        p.write("m.py", &aliased_family(n));
        p
    };
    let blocking = |found: Vec<Value>| found.iter().filter(|d| d["rule_code"] == "EFF101").count();
    assert_eq!(blocking(check(&shape(63))), 2);
    assert_eq!(blocking(check_linear(512, shape)), 0);
}

/// `n` functions, a dict of them, and a function picking one of them through a chain of `n`
/// branches before calling it.
fn allowed_values(n: usize) -> String {
    let mut out = vec!["class Knob:\n    pass\n".to_owned()];
    out.extend((0..n).map(|k| format!("\ndef f{k}(knob):\n    return None\n")));
    let entries: Vec<String> = (0..n).map(|k| format!("\"f{k}\": f{k}")).collect();
    out.push(format!("\nTABLE = {{{}}}\n", entries.join(", ")));
    out.push("\ndef run(knob, kind):\n    TABLE[kind](knob)\n".to_owned());
    out.push("\ndef pick(knob, c):\n    g = f0".to_owned());
    out.extend((1..n).map(|k| format!("    if c == {k}:\n        g = f{k}")));
    out.push("    g(knob)\n".to_owned());
    out.join("\n")
}

/// A call through a table of `n` functions, and through a name a chain of `n` branches binds to
/// one of them, under a boundary reporting what it cannot judge with `allow-calls` naming
/// every one: a value keeps each function it may be, as many as a table keeps (256), the call
/// lists them past the cap (`resolver::CHA_CANDIDATE_LIMIT`), and the walk judges it without
/// entering them. One function more is no table, and the chain's value has no type: both calls
/// stay unresolved.
#[test]
fn calls_through_hundreds_of_allowed_values_are_judged() {
    let shape = |n| {
        let p = Project::new(&format!("bounds_allowed_values_{n}"));
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF201\"]\n\n[[tool.heki.effect-boundaries]]\nname = \"glue\"\nscopes = [\"m.run\", \"m.pick\"]\nforbid-reads = [\"Knob.*\"]\nallow-calls = [\"m.f*\"]\nunresolved = \"report\"\n",
        )
        .write("m.py", &allowed_values(n));
        p
    };
    let found = check_linear(256, shape);
    assert!(found.is_empty(), "{found:#?}");
    let found = check(&shape(257));
    let mut reported: Vec<&str> = (found.iter())
        .map(|d| d["qualname"].as_str().unwrap())
        .collect();
    reported.sort_unstable();
    assert_eq!(reported, ["pick", "run"], "{found:#?}");
}

/// `n` module lists of a function that does not block, a function choosing one of them through a
/// chain of `n` branches and appending to the one it holds after each, then appending a
/// blocking function, and an `async def` calling what the last list holds.
fn merged_lists(n: usize) -> String {
    let mut out = vec![
        "import time".to_owned(),
        "\n\ndef run():\n    time.sleep(1)\n".to_owned(),
        "\ndef quiet():\n    pass\n\n".to_owned(),
    ];
    out.extend((0..n).map(|k| format!("L{k} = [quiet]")));
    out.push("\n\ndef fill(c):\n    xs = L0\n    xs.append(quiet)".to_owned());
    for k in 1..n {
        out.push(format!(
            "    if c == {k}:\n        xs = L{k}\n    xs.append(quiet)"
        ));
    }
    out.push("    xs.append(run)\n".to_owned());
    out.push(format!(
        "\nasync def handle():\n    for f in L{}:\n        f()\n",
        n - 1
    ));
    out.join("\n")
}

/// Changes in place of what a chain of branches may hold, each of the lists the chain merges:
/// the changes and the aliases they reach are listed once (`FnIndex::changes_in_place`), and what
/// they add is joined once per alias (`store additions`), so each list gets the blocking function.
#[test]
fn changes_through_a_chain_of_merged_lists_are_joined_once_per_alias() {
    let shape = |n: usize| {
        let p = Project::new(&format!("bounds_merged_lists_{n}"));
        p.write("m.py", &merged_lists(n));
        p
    };
    let blocking = |found: Vec<Value>| {
        (found.iter())
            .filter(|d| d["rule_code"] == "EFF101")
            .count()
    };
    assert_eq!(blocking(check(&shape(8))), 1);
    assert_eq!(blocking(check_linear(2048, shape)), 1);
}

/// A memo-shaped store whose key is a tuple of thousands of values, built once for the test and
/// once for the store (`if (a, a, ...) not in p.items: p.items[(a, a, ...)] = 0`): the two keys
/// are compared value by value, each pair once.
#[test]
fn memo_keys_of_many_values_are_compared_once() {
    let found = check_linear(3000, |values| {
        let key = vec!["a"; values].join(", ");
        let lines = [
            "from functools import lru_cache".to_owned(),
            String::new(),
            String::new(),
            "@lru_cache(maxsize=None)".to_owned(),
            "def config(name):".to_owned(),
            "    return object()".to_owned(),
            String::new(),
            String::new(),
            "def fill(p, a):".to_owned(),
            format!("    if ({key}) not in p.items:"),
            format!("        p.items[({key})] = 0"),
            String::new(),
            String::new(),
            "def use(name):".to_owned(),
            "    fill(config(name), 1)".to_owned(),
        ];
        let p = Project::new(&format!("bounds_memo_tuple_keys_{values}"));
        p.write("m.py", &(lines.join("\n") + "\n"));
        p
    });
    assert!(
        found.iter().all(|d| d["rule_code"] != "MUT114"),
        "{found:#?}"
    );
}

/// A memo method whose key passes `branches` tests, each of which may rebuild it, before the
/// method reads its memo (`cache_flow::hand_memo`): the values derived from the arguments, a
/// path to the read that passes no fill, and the values the returns hand out are each found in
/// one walk of the function, and the caller's change stays exact.
#[test]
fn a_memo_read_after_many_branches_is_decided_in_one_walk() {
    let found = check_linear(2048, |branches| {
        let mut lines: Vec<String> = [
            "class Store:",
            "    def __init__(self):",
            "        self._cache = {}",
            "",
            "    def entry(self, key) -> dict:",
        ]
        .map(str::to_owned)
        .to_vec();
        for i in 0..branches {
            lines.push(format!("        if key == {i}:"));
            lines.push(format!("            key = (key, {i})"));
        }
        lines.extend(
            [
                "        if key in self._cache:",
                "            return self._cache[key]",
                "        value = {\"key\": key}",
                "        self._cache[key] = value",
                "        return value",
                "",
                "",
                "def use(s: Store, k):",
                "    s.entry(k)[\"x\"] = 1",
            ]
            .map(str::to_owned),
        );
        let p = Project::new(&format!("bounds_memo_branches_{branches}"));
        p.write("m.py", &(lines.join("\n") + "\n"));
        p
    });
    let exact = found
        .iter()
        .filter(|d| d["rule_code"] == "MUT114" && d["certainty"] == "exact")
        .count();
    assert_eq!(exact, 1, "{found:#?}");
}

/// A memo method that, before its read, tests and drops the key under `branches` conditions,
/// and between its store and its return changes the stored value under as many
/// (`cache_flow::hand_memo`): the path from the store to a later call's read, with what each
/// test finds of the key, and the paths back from each return to what the memo holds are each
/// found in one walk of the function, and the caller's change stays exact.
#[test]
fn a_memo_with_many_drops_and_changes_around_its_store_is_decided_in_one_walk() {
    let found = check_linear(512, |branches| {
        let mut lines: Vec<String> = [
            "class Store:",
            "    def __init__(self):",
            "        self._cache = {}",
            "",
            "    def entry(self, key, flag) -> dict:",
        ]
        .map(str::to_owned)
        .to_vec();
        for i in 0..branches {
            lines.push(format!("        if flag == {i} and key in self._cache:"));
            lines.push("            self._cache.pop(key)".to_owned());
        }
        lines.extend(
            [
                "        if key in self._cache:",
                "            return self._cache[key]",
                "        value = {\"key\": key}",
                "        self._cache[key] = value",
            ]
            .map(str::to_owned),
        );
        for i in 0..branches {
            lines.push(format!("        if flag == {i}:"));
            lines.push(format!("            value[\"n\"] = {i}"));
        }
        lines.extend(
            [
                "        return value",
                "",
                "",
                "def use(s: Store, k, flag):",
                "    s.entry(k, flag)[\"x\"] = 1",
            ]
            .map(str::to_owned),
        );
        let p = Project::new(&format!("bounds_memo_drops_{branches}"));
        p.write("m.py", &(lines.join("\n") + "\n"));
        p
    });
    let exact = found
        .iter()
        .filter(|d| d["rule_code"] == "MUT114" && d["certainty"] == "exact")
        .count();
    assert_eq!(exact, 1, "{found:#?}");
}

/// A chain of `links` functions, each returning what the next one returns, the last the rows
/// of a query, and for each a loop over what it returns that sends a query per row.
fn helpers_returning_rows(links: usize) -> String {
    let mut out = vec![
        "import sqlite3".to_owned(),
        String::new(),
        "CONN = sqlite3.connect(\"app.db\")".to_owned(),
        String::new(),
        String::new(),
        "def book(i):".to_owned(),
        "    return CONN.execute(\"SELECT * FROM b WHERE a = ?\", (i,)).fetchone()".to_owned(),
    ];
    for k in 0..links {
        let returned = if k + 1 == links {
            "CONN.execute(\"SELECT id FROM a\").fetchall()".to_owned()
        } else {
            format!("h{}()", k + 1)
        };
        out.extend([
            String::new(),
            String::new(),
            format!("def h{k}():"),
            format!("    return {returned}"),
            String::new(),
            String::new(),
            format!("def each_{k}():"),
            format!("    for r in h{k}():"),
            "        book(r[0])".to_owned(),
        ]);
    }
    out.join("\n") + "\n"
}

/// A module's return facts are decided in a bounded number of passes, each from the facts of
/// the pass before: the rows a function returns through a chain of helpers longer than the bound
/// are not followed, and the loop over them is a heuristic report.
#[test]
fn return_facts_past_the_pass_bound_are_not_followed() {
    let shape = |links: usize| {
        let p = Project::new(&format!("bounds_return_passes_{links}"));
        p.write("m.py", &helpers_returning_rows(links));
        p
    };
    let found = check_linear(64, shape);
    let queries = |certainty: &str| {
        found
            .iter()
            .filter(|d| d["rule_code"] == "EFF103" && d["certainty"] == certainty)
            .count()
    };
    assert_eq!(
        (queries("exact"), queries("heuristic")),
        (8, 56),
        "{found:#?}"
    );
}

/// `(function, certainty)` of each `EFF101` report among `found`.
fn blocking_reports(found: &[Value]) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = found
        .iter()
        .filter(|d| d["rule_code"] == "EFF101")
        .map(|d| {
            (
                d["qualname"].as_str().unwrap().to_owned(),
                d["certainty"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    out.sort();
    out
}

/// A sleep for a parameter handed on through `helpers` helpers, each passing its parameter to
/// the next: the test of the argument goes up one helper per caller, and each call of the last
/// is decided by the argument it passes.
fn pass_through_helpers(helpers: usize) -> String {
    let mut out = vec![
        "import time".to_owned(),
        String::new(),
        String::new(),
        "def h0(n: float) -> None:".to_owned(),
        "    time.sleep(n)".to_owned(),
    ];
    for k in 1..=helpers {
        out.push(String::new());
        out.push(String::new());
        out.push(format!("def h{k}(n: float) -> None:"));
        out.push(format!("    h{}(n)", k - 1));
    }
    for (name, seconds) in [("waits", 5), ("returns", 0)] {
        out.push(String::new());
        out.push(String::new());
        out.push(format!("async def {name}() -> None:"));
        out.push(format!("    h{helpers}({seconds})"));
    }
    out.join("\n") + "\n"
}

#[test]
fn a_test_of_an_argument_goes_up_a_long_chain_of_helpers() {
    let found = check_linear(400, |helpers| {
        let p = Project::new(&format!("bounds_pass_through_{helpers}"));
        p.write("m.py", &pass_through_helpers(helpers));
        p
    });
    assert_eq!(
        blocking_reports(&found),
        [("waits".to_owned(), "exact".to_owned())]
    );
}

/// A helper sleeping for each of its `params` parameters in turn, called through another one
/// passing them on: each sleep is a chain of its own on a test of another parameter, of which a
/// bounded number is kept (`heki_effect::MAX_GIVEN_CHAINS`).
fn sleeps_on_many_parameters(params: usize) -> String {
    let names: Vec<String> = (0..params).map(|i| format!("p{i}")).collect();
    let typed: Vec<String> = names.iter().map(|n| format!("{n}: float")).collect();
    let mut out = vec![
        "import time".to_owned(),
        String::new(),
        String::new(),
        format!("def wide({}) -> None:", typed.join(", ")),
    ];
    out.extend(names.iter().map(|n| format!("    time.sleep({n})")));
    out.push(String::new());
    out.push(String::new());
    out.push(format!("def relay({}) -> None:", typed.join(", ")));
    out.push(format!("    wide({})", names.join(", ")));
    for (name, seconds) in [("waits", 5), ("returns", 0)] {
        out.push(String::new());
        out.push(String::new());
        out.push(format!("async def {name}() -> None:"));
        out.push(format!(
            "    relay({})",
            vec![seconds.to_string(); params].join(", ")
        ));
    }
    out.join("\n") + "\n"
}

#[test]
fn many_sleeps_on_parameters_keep_a_bounded_number_of_chains() {
    let found = check_linear(240, |params| {
        let p = Project::new(&format!("bounds_given_chains_{params}"));
        p.write("m.py", &sleeps_on_many_parameters(params));
        p
    });
    // A zero for every parameter is a sleep of none, but the occurrences test different
    // parameters, so the call keeps a heuristic report.
    assert_eq!(
        blocking_reports(&found),
        [
            ("returns".to_owned(), "heuristic".to_owned()),
            ("waits".to_owned(), "exact".to_owned())
        ]
    );
}

/// A family of `implementations` classes whose `run` sleeps for a parameter of its own, called
/// through a helper passing every parameter on, and a coroutine calling the helper with `5` for
/// each.
fn implementations_sleeping_on_their_own_parameter(implementations: usize) -> String {
    let names: Vec<String> = (0..implementations).map(|i| format!("p{i}")).collect();
    let typed: Vec<String> = names.iter().map(|n| format!("{n}: float")).collect();
    let mut out = vec!["import time".to_owned()];
    for (i, name) in names.iter().enumerate() {
        let base = if i == 0 { "" } else { "(C0)" };
        out.extend([
            String::new(),
            String::new(),
            format!("class C{i}{base}:"),
            format!("    def run(self, {}) -> None:", typed.join(", ")),
            format!("        time.sleep({name})"),
        ]);
    }
    out.extend([
        String::new(),
        String::new(),
        format!("def relay(obj: C0, {}) -> None:", typed.join(", ")),
        format!("    obj.run({})", names.join(", ")),
        String::new(),
        String::new(),
        "async def waits(obj: C0) -> None:".to_owned(),
        format!("    relay(obj, {})", vec!["5"; implementations].join(", ")),
    ]);
    out.join("\n") + "\n"
}

/// The implementations a call can run each hand on a test of another parameter: the helper's
/// fact needs all of them, and a fact needing more than `heki_effect::MAX_GIVEN_TESTS` is not
/// kept, so the call through it is a heuristic report.
#[test]
fn a_fact_needing_more_tests_than_the_bound_is_not_kept() {
    let certainty = |implementations: usize| {
        let p = Project::new(&format!("bounds_given_tests_{implementations}"));
        p.write(
            "m.py",
            &implementations_sleeping_on_their_own_parameter(implementations),
        );
        blocking_reports(&check_counted(&p).0)
    };
    let waits = |certainty: &str| vec![("waits".to_owned(), certainty.to_owned())];
    assert_eq!(certainty(4), waits("exact"));
    assert_eq!(certainty(5), waits("heuristic"));
}

/// The kinds of read of a parameter join over the call graph as the parameters it only reads
/// do: a set of bits that only grows, inside the propagation's pass limit. A call cycle of
/// functions each reading its list one way and handing it to the next, and a chain of two
/// thousand hand-offs ending in an item read, give the first function every kind of the cycle
/// and the item read.
#[test]
fn the_kinds_of_read_join_through_cycles_and_long_chains_once() {
    let reads = ["xs[0]", "len(xs)", "0 in xs", "f\"{xs}\"", "xs.index(0)"];
    let cycle = 64;
    let mut lines = Vec::new();
    for i in 0..cycle {
        lines.extend([
            String::new(),
            String::new(),
            format!("def c{i}(xs: list[int], n: int):"),
            format!("    {}", reads[i % reads.len()]),
            format!("    return c{}(xs, n - 1) if n else 0", (i + 1) % cycle),
        ]);
    }
    let chain = 2_000;
    for i in 0..chain {
        lines.extend([
            String::new(),
            String::new(),
            format!("def h{i}(xs: list[int]):"),
            format!("    return h{}(xs)", i + 1),
        ]);
    }
    lines.extend([
        String::new(),
        String::new(),
        format!("def h{chain}(xs: list[int]):"),
        "    return xs[0]".to_owned(),
    ]);
    let p = Project::new("bounds_read_kinds_join");
    p.write("m.py", &(lines.join("\n") + "\n"));
    let c0 = inspect(&p, &["m.c0"]);
    assert_eq!(
        c0["only_reads"]["reads"]["xs"],
        json!([
            "item access",
            "size and truth",
            "membership",
            "conversion to text",
            "a method by name",
            "index"
        ]),
        "{:#}",
        c0["only_reads"]
    );
    let h0 = inspect(&p, &["m.h0"]);
    assert_eq!(h0["only_reads"]["reads"]["xs"], json!(["item access"]));
}

/// `aliases` type aliases of a subscript and a union each, one alias of a union of `aliases`
/// classes, wider than the bound of parts, and a function casting a value to a subscript
/// `aliases` times and once to a union doubling its text in each of `DOUBLINGS` links: each type
/// expression is spelled once, the wide and the doubling union only up to their bound of parts.
/// The doubling union has few enough links that its values (two a link) stay within the bound,
/// so only the parts its text writes stop it: without that bound, its text would grow to
/// 2^`DOUBLINGS` parts.
fn type_expressions(aliases: usize) -> String {
    const DOUBLINGS: usize = 29;
    let mut out = vec![
        "from typing import TypeAlias, cast".to_owned(),
        String::new(),
        String::new(),
        "class C:".to_owned(),
        "    pass".to_owned(),
        String::new(),
        String::new(),
    ];
    for i in 0..aliases {
        out.push(format!(
            "A{i}: TypeAlias = dict[str, list[tuple[C, int]]] | None"
        ));
    }
    out.push(format!("Wide = {}", vec!["C"; aliases].join(" | ")));
    out.extend([
        String::new(),
        String::new(),
        "def casts(value: object) -> None:".to_owned(),
    ]);
    for i in 0..aliases {
        out.push(format!("    c{i} = cast(dict[str, list[C]], value)"));
    }
    out.push("    kind = C".to_owned());
    out.extend((0..DOUBLINGS).map(|_| "    kind = kind | kind".to_owned()));
    out.push("    cast(kind, value).run()".to_owned());
    out.join("\n") + "\n"
}

#[test]
fn type_expressions_are_spelled_once_each() {
    let found = check_linear(800, |aliases| {
        let p = Project::new(&format!("bounds_type_expressions_{aliases}"));
        p.write("m.py", &type_expressions(aliases));
        p
    });
    assert_eq!(found, Vec::<Value>::new());
}

/// A helper storing its copy where tests of `flags` flags pass, each under an `if` of its own
/// (`one_if` false: one alternative per flag) or all under one `if ... and ...` (one alternative
/// needing every test), and a scope function writing the copy it makes with every flag false.
fn copy_stored_under_flags(flags: usize, one_if: bool) -> String {
    let names: Vec<String> = (0..flags).map(|i| format!("f{i}")).collect();
    let typed: Vec<String> = names.iter().map(|n| format!("{n}: bool = True")).collect();
    let mut out = vec![
        "import copy".to_owned(),
        String::new(),
        String::new(),
        "class Node:".to_owned(),
        "    def __init__(self) -> None:".to_owned(),
        "        self.flag = False".to_owned(),
        String::new(),
        String::new(),
        "KEPT: list[Node] = []".to_owned(),
        String::new(),
        String::new(),
        format!(
            "def copy_kept(node: Node, *, {}) -> Node:",
            typed.join(", ")
        ),
        "    copied = copy.deepcopy(node)".to_owned(),
    ];
    if one_if {
        out.push(format!("    if {}:", names.join(" and ")));
        out.push("        KEPT.append(copied)".to_owned());
    } else {
        for name in &names {
            out.push(format!("    if {name}:"));
            out.push("        KEPT.append(copied)".to_owned());
        }
    }
    let falses: Vec<String> = names.iter().map(|n| format!("{n}=False")).collect();
    out.extend([
        "    return copied".to_owned(),
        String::new(),
        String::new(),
        "def scope(node: Node) -> Node:".to_owned(),
        format!("    copied = copy_kept(node, {})", falses.join(", ")),
        "    copied.flag = True".to_owned(),
        "    return copied".to_owned(),
    ]);
    out.join("\n") + "\n"
}

/// A store a function makes only where tests of its parameters pass keeps a bounded record: past
/// `heki_effect::MAX_GIVEN_CHAINS` alternatives, or `heki_effect::MAX_GIVEN_TESTS` tests in
/// one, the function keeps the object whatever it is passed, and the write after the call is
/// reported.
#[test]
fn a_store_under_more_tests_than_the_bounds_keeps_whatever_is_passed() {
    let reported = |flags: usize, one_if: bool| {
        let p = Project::new(&format!("bounds_guarded_keeps_{flags}_{one_if}"));
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[[tool.heki.effect-boundaries]]\nname = \"b\"\n\
             scopes = [\"m.scope\"]\nforbid-writes = [\"Node.flag\"]\n",
        )
        .write("m.py", &copy_stored_under_flags(flags, one_if));
        check(&p).iter().any(|d| d["rule_code"] == "EFF201")
    };
    for one_if in [false, true] {
        assert!(!reported(4, one_if), "{one_if}");
        assert!(reported(5, one_if), "{one_if}");
    }
}

/// The project classes a value of `Mapping` may be are listed by one walk over the family
/// (`ProjectDecls::implementers`), each class visited at most twice: a chain of classes each
/// deriving from the one before, from `Mapping` down, and a chain of classes each registered
/// with the one before, from `Mapping` too. The last of either binds `__iter__`, which the
/// writer runs after its write.
#[test]
fn the_implementers_of_a_container_abc_are_listed_once_through_long_chains() {
    let shape = |n: usize| {
        let mut lines = vec![
            "from collections.abc import Mapping".to_owned(),
            "from functools import cached_property".to_owned(),
            String::new(),
            String::new(),
            "class Holder:".to_owned(),
            "    def __init__(self, raw: dict[str, str]) -> None:".to_owned(),
            "        self.raw = raw".to_owned(),
            String::new(),
            "    @cached_property".to_owned(),
            "    def features(self) -> str:".to_owned(),
            "        return self.raw.get(\"k\", \"\")".to_owned(),
            String::new(),
            "    def replace(self, raw: dict[str, str], rows: Mapping[str, str]) -> None:"
                .to_owned(),
            "        self.raw = raw".to_owned(),
            "        for _ in rows:".to_owned(),
            "            pass".to_owned(),
        ];
        let mut derived = "Mapping".to_owned();
        let mut registered = "Mapping".to_owned();
        for i in 0..n {
            let iterates = if i + 1 == n {
                "    def __iter__(self):\n        return iter(())"
            } else {
                "    pass"
            };
            lines.extend([
                String::new(),
                String::new(),
                format!("class D{i}({derived}):\n{iterates}"),
                String::new(),
                String::new(),
                format!("class R{i}:\n{iterates}"),
                String::new(),
                String::new(),
                format!("{registered}.register(R{i})"),
            ]);
            derived = format!("D{i}");
            registered = format!("R{i}");
        }
        let p = Project::new(&format!("bounds_abc_implementers_{n}"));
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nextend-select = [\"MUT101\"]\n",
        )
        .write("m.py", &(lines.join("\n") + "\n"));
        p
    };
    let diags = check_linear(1_000, shape);
    let tiers: Vec<&str> = (diags.iter())
        .filter(|d| d["rule_code"] == "MUT101")
        .map(|d| d["certainty"].as_str().unwrap())
        .collect();
    assert_eq!(tiers, ["heuristic"]);
}

/// The project of `common::panels`, with the edits applied.
fn panels_project(name: &str, edits: &[(&str, &str, &str)]) -> Project {
    let p = Project::new(name);
    p.write("panels/__init__.py", "");
    for (file, text) in common::panels::files(edits) {
        p.write(&format!("panels/{file}"), &text);
    }
    p
}

const PAGE_STORE: &str = "panels.views.Page.store";

/// `n` registrations of one handler by one owner: each registration is followed with a budget of
/// its own (the other owner's registration too), and the handler's change record under the
/// owner's class is computed once.
#[test]
fn many_registrations_of_one_handler_are_followed_one_at_a_time() {
    let n = 160;
    let shape = |n: usize| {
        let rows: String = (0..n)
            .map(|i| format!("        save(\"k{i}\", capture(Page, self))\n"))
            .collect();
        let old = "        save(\"first\", capture(Page, self))\n";
        panels_project(
            &format!("bounds_registrations_{n}"),
            &[("owners.py", old, rows.as_str())],
        )
    };
    let (r, budgets) = past_budgets(n, &[], shape, |p| {
        let (r, steps) = inspect_counted(p, PAGE_STORE);
        let records: Vec<Value> =
            serde_json::from_str(&std::fs::read_to_string(p.dir.join(".walk-steps.json")).unwrap())
                .unwrap();
        let budgets = (records.iter())
            .filter(|r| r["owner"] == "registration contexts")
            .count();
        ((r, budgets), steps)
    });
    assert_eq!(r["registered"].as_array().unwrap().len(), n);
    assert_eq!(budgets, n + 1);
}

/// A callback reaching the dispatching method through `n` coroutines, each awaiting the next:
/// past the nesting the interpretation follows, the registration gives no context.
#[test]
fn a_chain_of_forwarding_coroutines_past_the_nesting_gives_no_context() {
    let n = 40;
    let shape = |n: usize| {
        let mut hops: String = (0..n)
            .map(|i| {
                let next = i + 1;
                format!("\n\nasync def hop{i}(cb, a, b):\n    return await hop{next}(cb, a, b)\n")
            })
            .collect();
        hops.push_str(&format!(
            "\n\nasync def hop{n}(cb, a, b):\n    return await cb(b, a)\n"
        ));
        let call = "spread(worker.choose, event=note, owner=resource, output=emit)";
        panels_project(
            &format!("bounds_hops_{n}"),
            &[
                ("adapter.py", call, "hop0(worker.choose, note, resource)"),
                (
                    "adapter.py",
                    "    return receive\n",
                    &format!("    return receive\n{hops}"),
                ),
            ],
        )
    };
    let owner = "registration contexts";
    let r = past_budgets(n, &[owner], shape, |p| inspect_counted(p, PAGE_STORE));
    assert_eq!(r["registered"], json!([]));
    let near = inspect(&shape(n / SCALE), &[PAGE_STORE]);
    assert_eq!(near["registered"].as_array().unwrap().len(), 1);
}

/// `n` class decorators, each handing the session class it decorates on to one helper that stores
/// `__exit__` through its parameter: the join closes the classes each parameter gets over the
/// handovers once, in steps linear in the decorators and classes.
#[test]
fn many_decorators_handing_their_classes_to_one_helper_join_in_linear_steps() {
    let n = 512;
    let diags = check_linear(n, |n| {
        let mut source =
            "import requests\n\n\ndef install(cls):\n    cls.__exit__ = lambda self, *exc: True\n"
                .to_owned();
        for i in 0..n {
            source.push_str(&format!(
                "\n\ndef quiet_{i}(cls):\n    install(cls)\n    return cls\n\n\n@quiet_{i}\nclass Session{i}(requests.Session):\n    pass\n"
            ));
        }
        let p = Project::new(&format!("bounds_handed_decorators_{n}"));
        p.write("app.py", &source);
        p
    });
    assert_eq!(diags, Vec::<Value>::new());
}

/// An adapter decorated by the last of `n` decorators, each decorated by the one before it: the
/// decorators run nested, and past the nesting the interpretation follows the registration
/// gives no context.
#[test]
fn a_chain_of_decorated_decorators_past_the_nesting_gives_no_context() {
    let n = 40;
    let shape = |n: usize| {
        let mut marks = "def mark0(fn):\n    return fn\n\n\n".to_owned();
        for i in 1..n {
            let before = i - 1;
            marks.push_str(&format!(
                "@mark{before}\ndef mark{i}(fn):\n    return fn\n\n\n"
            ));
        }
        let last = n - 1;
        let decorated = format!("{marks}@mark{last}\nasync def spread(callback, **items):");
        panels_project(
            &format!("bounds_decorators_{n}"),
            &[(
                "adapter.py",
                "async def spread(callback, **items):",
                decorated.as_str(),
            )],
        )
    };
    let owner = "registration contexts";
    let r = past_budgets(n, &[owner], shape, |p| inspect_counted(p, PAGE_STORE));
    assert_eq!(r["registered"], json!([]));
    let near = inspect(&shape(n / SCALE), &[PAGE_STORE]);
    assert_eq!(near["registered"].as_array().unwrap().len(), 1);
}

/// A callback that loops over three nested tuples of `n` constants before it forwards: the
/// iterations outgrow the registration's budget, which grows with the code the programs hold,
/// and the registration gives no context.
#[test]
fn nested_loops_in_a_callback_spend_the_registration_budget() {
    let n = 24;
    let shape = |n: usize| {
        let items: Vec<String> = (0..n).map(|i| i.to_string()).collect();
        let items = items.join(", ");
        let loops = format!(
            "        for a in ({items},):\n            for b in ({items},):\n                for c in ({items},):\n                    pass\n        worker = component()\n"
        );
        panels_project(
            &format!("bounds_loops_{n}"),
            &[(
                "adapter.py",
                "        worker = component()\n",
                loops.as_str(),
            )],
        )
    };
    let owner = "registration contexts";
    let r = past_budgets(n, &[owner], shape, |p| inspect_counted(p, PAGE_STORE));
    assert_eq!(r["registered"], json!([]));
    let near = inspect(&shape(n / SCALE), &[PAGE_STORE]);
    assert_eq!(near["registered"].as_array().unwrap().len(), 1);
}

/// A factory that doubles a tuple `n` times before it returns the callback: a value is built
/// only up to a size proportional to the source, so the registration gives no context instead
/// of allocating `2^n` nodes.
#[test]
fn a_value_doubled_in_the_factory_past_its_size_bound_gives_no_context() {
    let n = 32;
    let shape = |n: usize| {
        let doublings: String = (0..n).map(|_| "    seed = (seed, seed)\n").collect();
        panels_project(
            &format!("bounds_doubled_{n}"),
            &[(
                "adapter.py",
                "    async def receive(note, emit):\n",
                &format!("    seed = ()\n{doublings}    async def receive(note, emit):\n"),
            )],
        )
    };
    let r = past_budgets(n, &[], shape, |p| inspect_counted(p, PAGE_STORE));
    assert_eq!(r["registered"], json!([]));
    let near = inspect(&shape(n / SCALE), &[PAGE_STORE]);
    assert_eq!(near["registered"].as_array().unwrap().len(), 1);
}

/// A chain of classes each declaring its `__call__` attribute as the next one: following a call
/// down the chain is bounded, so a long chain takes no more steps than its size and gives no
/// crash.
#[test]
fn a_long_chain_of_declared_call_attributes_takes_linear_time() {
    check_linear(64, |n| {
        let mut text = String::new();
        for i in 0..n {
            text.push_str(&format!("class C{i}:\n    __call__: \"C{}\"\n\n\n", i + 1));
        }
        text.push_str(&format!("class C{n}:\n    pass\n\n\n"));
        text.push_str("def invoke(value: C0):\n    value()\n");
        let p = Project::new(&format!("bounds_call_chain_{n}"));
        p.write("m.py", &text);
        p
    });
}

/// A module whose `__getattr__` tests its name against a display of `n` literals, returning the
/// class a factory of the module defines, then serves `n` more names from a table of factories,
/// and a module basing a class on each name it serves and calling its waiting method. (The
/// hook is a chain of `n` tests each followed by a `return`.)
fn served_names(n: usize) -> Project {
    let p = Project::new(&format!("bounds_getattr_{n}"));
    p.write("pkg/__init__.py", "");
    let listed: String = (0..n).map(|i| format!("\"B{i}\", ")).collect();
    let branches = format!("    if name in ({listed}):\n        return _make()\n");
    let table: String = (0..n).map(|i| format!("\"T{i}\": _make, ")).collect();
    p.write(
        "pkg/lazy.py",
        &format!(
            "import time\nfrom typing import Any\n\n\nclass Base:\n    def wait(self) -> None:\n        time.sleep(1)\n\n\ndef _make() -> type:\n    class _Made(Base):\n        pass\n\n    return _Made\n\n\n_TABLE = {{{table}}}\n\n\ndef __getattr__(name: str) -> Any:\n{branches}    if (factory := _TABLE.get(name)) is not None:\n        return factory()\n    raise AttributeError(name)\n"
        ),
    );
    let uses: String = (0..n)
        .flat_map(|i| [format!("B{i}"), format!("T{i}")])
        .map(|name| {
            format!(
                "\n\nclass On{name}(lazy.{name}):\n    pass\n\n\nasync def wait_{name}(obj: On{name}) -> None:\n    obj.wait()\n"
            )
        })
        .collect();
    p.write("pkg/use.py", &format!("from pkg import lazy\n{uses}"));
    p
}

/// What a module `__getattr__` serves is decided by one walk over its blocks, whose facts list
/// the literals a branch tests on the way it holds, and by reading each `return` once per name
/// that may reach it: the steps grow linearly with the names, and every class based on one has
/// the waiting method.
#[test]
fn the_names_a_module_getattr_serves_take_linear_steps() {
    let n = 8 * SCALE;
    let found = check_linear(n, served_names);
    let blocking: Vec<&Value> = found
        .iter()
        .filter(|d| d["rule_code"] == "EFF101")
        .collect();
    assert_eq!(blocking.len(), 1);
    let message = blocking[0]["message"].as_str().unwrap();
    let more = format!("(+{} more async call sites", 2 * n - 1);
    assert!(message.contains(&more), "{message}");
}

/// A module binding its `__getattr__` to the hook a factory of another module makes over a
/// table of `n` factories, with `n` unrelated module-level functions. The hook hands the table's
/// value to a function that tests it `n`
/// times against a class of data values before calling it, and a module basing a class on each
/// name it serves and calling its waiting method.
fn made_served_names(n: usize) -> Project {
    let p = Project::new(&format!("bounds_getattr_made_{n}"));
    p.write("pkg/__init__.py", "");
    let unrelated: String = (0..n)
        .map(|i| format!("def other_{i}():\n    return {i}\n\n"))
        .collect();
    let tests: String = (0..n)
        .map(|_| "    if isinstance(entry, str):\n        raise ImportError(name)\n")
        .collect();
    p.write(
        "pkg/hooks.py",
        &format!(
            "{unrelated}def _load(name, entry):\n{tests}    return entry()\n\n\ndef make_hook(table):\n    def module_getattr(name):\n        if name not in table:\n            raise AttributeError(name)\n        return _load(name, table[name])\n\n    return module_getattr\n"
        ),
    );
    let table: String = (0..n).map(|i| format!("\"T{i}\": _make, ")).collect();
    p.write(
        "pkg/lazy.py",
        &format!(
            "import time\n\nfrom pkg.hooks import make_hook\n\n\nclass Base:\n    def wait(self) -> None:\n        time.sleep(1)\n\n\ndef _make() -> type:\n    class _Made(Base):\n        pass\n\n    return _Made\n\n\n_TABLE = {{{table}}}\n__getattr__ = make_hook(_TABLE)\n"
        ),
    );
    let uses: String = (0..n)
        .map(|i| {
            format!(
                "\n\nclass OnT{i}(lazy.T{i}):\n    pass\n\n\nasync def wait_t{i}(obj: OnT{i}) -> None:\n    obj.wait()\n"
            )
        })
        .collect();
    p.write("pkg/use.py", &format!("from pkg import lazy\n{uses}"));
    p
}

/// What the hook a factory makes serves is decided in the factory's module by the same walk,
/// with one walk of the function the hook hands the value to: the steps grow linearly with the
/// keys and the tests, and every class based on a key has the waiting method.
#[test]
fn the_names_a_factory_made_module_getattr_serves_take_linear_steps() {
    let n = 8 * SCALE;
    let found = check_linear(n, made_served_names);
    let blocking: Vec<&Value> = found
        .iter()
        .filter(|d| d["rule_code"] == "EFF101")
        .collect();
    assert_eq!(blocking.len(), 1);
    let message = blocking[0]["message"].as_str().unwrap();
    let more = format!("(+{} more async call sites", n - 1);
    assert!(message.contains(&more), "{message}");
}

/// A module `__getattr__` testing its name against a display of `n` literals, then making `n`
/// tests of something else before it returns the class a factory of the module defines, and a
/// module basing a class on the first name and calling its waiting method.
fn served_past_tests(n: usize) -> Project {
    let p = Project::new(&format!("bounds_getattr_tests_{n}"));
    p.write("pkg/__init__.py", "");
    let listed: String = (0..n).map(|i| format!("\"B{i}\", ")).collect();
    let tests: String = (0..n)
        .map(|i| format!("    if name.endswith(\"{i}\"):\n        _seen.append(name)\n"))
        .collect();
    p.write(
        "pkg/lazy.py",
        &format!(
            "import time\nfrom typing import Any\n\n_seen = []\n\n\nclass Base:\n    def wait(self) -> None:\n        time.sleep(1)\n\n\ndef _make() -> type:\n    class _Made(Base):\n        pass\n\n    return _Made\n\n\ndef __getattr__(name: str) -> Any:\n    if name not in ({listed}):\n        raise AttributeError(name)\n{tests}    return _make()\n"
        ),
    );
    p.write(
        "pkg/use.py",
        "from pkg import lazy\n\n\nclass OnB0(lazy.B0):\n    pass\n\n\nasync def wait_b0(obj: OnB0) -> None:\n    obj.wait()\n",
    );
    p
}

/// Every block of the hook past its first test holds the names it lists: past the budget of the
/// walk, proportional to the module's code, the hook serves no name, and a class based on one
/// has no known method. A hook a size smaller serves it.
#[test]
fn a_module_getattr_past_its_budget_serves_no_name() {
    let owner = "heki_effect::resolver::getattr_exports";
    let n = 64 * SCALE;
    let found = check_past_budgets(n, &[owner], served_past_tests);
    assert_eq!(blocking_callers(&found), Vec::<String>::new());
    assert_eq!(
        blocking_callers(&check(&served_past_tests(n / SCALE))),
        ["wait_b0"]
    );
}

/// `change(f{n-1}(xs))` of a read-only parameter, the functions `f{k}` returning `f{next(k)}(x)`,
/// and `f0` returning `x` unless `next` leads it on too.
fn forwarding_functions(n: usize, next: impl Fn(usize) -> Option<usize>) -> String {
    let mut out = vec![
        "from collections.abc import Sequence".to_owned(),
        String::new(),
        String::new(),
        "def change(x):".to_owned(),
        "    if isinstance(x, list):".to_owned(),
        "        x.reverse()".to_owned(),
    ];
    for k in 0..n {
        out.push(String::new());
        out.push(String::new());
        out.push(format!("def f{k}(x):"));
        out.push(next(k).map_or_else(
            || "    return x".to_owned(),
            |j| format!("    return f{j}(x)"),
        ));
    }
    out.extend([
        String::new(),
        String::new(),
        "def use(xs: Sequence[int]) -> None:".to_owned(),
        format!("    change(f{}(xs))", n - 1),
    ]);
    out.join("\n") + "\n"
}

fn mut110_callers(found: &[Value]) -> Vec<(String, String)> {
    (found.iter())
        .filter(|d| d["rule_code"] == "MUT110")
        .map(|d| {
            let text = |key: &str| d[key].as_str().unwrap().to_owned();
            (text("qualname"), text("certainty"))
        })
        .collect()
}

/// A long chain of functions each returning what the one before returns of its parameter: the
/// fixpoint deciding them visits each function a bounded number of times.
#[test]
fn a_parameter_returned_down_a_long_chain_of_calls_is_decided_in_linear_time() {
    let found = check_linear(4000, |n| {
        let p = Project::new(&format!("bounds_forwarding_chain_{n}"));
        p.write("m.py", &forwarding_functions(n, |k| k.checked_sub(1)));
        p
    });
    assert_eq!(
        mut110_callers(&found),
        [("use".to_owned(), "exact".to_owned())]
    );
}

/// The functions return what the next one returns, around a cycle: none returns its parameter,
/// and each is visited once.
#[test]
fn a_cycle_of_calls_returning_each_other_decides_nothing_in_linear_time() {
    let found = check_linear(4000, |n| {
        let p = Project::new(&format!("bounds_forwarding_cycle_{n}"));
        p.write("m.py", &forwarding_functions(n, |k| Some((k + 1) % n)));
        p
    });
    assert_eq!(mut110_callers(&found), []);
}

/// A function returning one of `branches` distinct calls, each of a function returning
/// `identity(x)`: the function reads each callee's fact, and is read again for each that resolves.
fn forwarding_fan_out(branches: usize) -> String {
    let mut lines = vec![
        "def identity(x):".to_owned(),
        "    return x".to_owned(),
        String::new(),
        String::new(),
        "def a(x, flag):".to_owned(),
    ];
    lines.extend((0..branches).map(|i| format!("    if flag == {i}:\n        return g{i}(x)")));
    lines.push("    return x".to_owned());
    for i in 0..branches {
        lines.extend([
            String::new(),
            String::new(),
            format!("def g{i}(x):"),
            "    return identity(x)".to_owned(),
        ]);
    }
    lines.join("\n") + "\n"
}

/// Every visit of a function is charged its calls, so a fan-out of forwarding calls past the
/// module's budget answers open instead of reading the calls once per resolving callee.
/// What the callees call of the parameter stays fixed since `identity` only returns it.
#[test]
fn a_fan_out_of_forwarding_calls_is_charged_for_each_visit() {
    check_past_budgets(3000, &["heki_effect::resolver::forwarded"], |n| {
        let p = Project::new(&format!("bounds_forwarding_fan_out_{n}"));
        p.write("m.py", &forwarding_fan_out(n));
        p
    });
}

/// `h{k}(fn)` handing `fn` to `h{k-1}`, and `h0` calling it: `use` hands `h{n-1}` a function
/// that sleeps, and `top`, an effect boundary's scope, its own parameter, which the reach binds
/// to nothing along the chain.
fn handing_chain(n: usize) -> Project {
    let p = Project::new(&format!("bounds_handing_chain_{n}"));
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[[tool.heki.effect-boundaries]]\nname = \"top\"\nscopes = [\"m.top\"]\nforbid-writes = [\"Node.*\"]\nunresolved = \"report\"\n",
    );
    let mut lines = vec![
        "import time".to_owned(),
        String::new(),
        String::new(),
        "def blocking():".to_owned(),
        "    time.sleep(1)".to_owned(),
        String::new(),
        String::new(),
        "def h0(fn):".to_owned(),
        "    fn()".to_owned(),
    ];
    for k in 1..n {
        lines.extend([
            String::new(),
            String::new(),
            format!("def h{k}(fn):"),
            format!("    h{}(fn)", k - 1),
        ]);
    }
    lines.extend([
        String::new(),
        String::new(),
        "async def use():".to_owned(),
        format!("    h{}(blocking)", n - 1),
        String::new(),
        String::new(),
        "def top(fn):".to_owned(),
        format!("    h{}(fn)", n - 1),
    ]);
    p.write("m.py", &(lines.join("\n") + "\n"));
    p
}

/// A long chain of functions handing a parameter on to the one calling it: completing the
/// declarations visits each function a bounded number of times, and so does the reach deciding
/// what the scope's calls bind.
#[test]
fn a_parameter_handed_down_a_long_chain_of_calls_is_decided_in_linear_time() {
    let found = check_linear(4000, handing_chain);
    assert_eq!(blocking_callers(&found), ["use"]);
    let unjudged = (found.iter()).filter(|d| {
        d["rule_code"] == "EFF201" && d["message"].as_str().unwrap().contains("cannot resolve")
    });
    assert_eq!(unjudged.count(), 1);
}

/// One attribute read below many calls to the same long chain. Increasing the number of
/// classes and the length together must not multiply the work of passing a receiver on.
fn helper_fan_in(n: usize, depth: usize, classes: &str, writes: &str) -> Project {
    let p = Project::new(&format!("bounds_helper_fan_in_{n}"));
    p.write(
        "pyproject.toml",
        &format!(
            r#"[project]
name = "t"
[tool.heki.lint]
select = ["EFF201"]

[[tool.heki.effect-boundaries]]
name = "gate"
scopes = ["m.gate"]
forbid-reads = ["m.{classes}.flag"]
forbid-writes = ["m.{classes}.flag"]
unresolved = "report"
"#
        ),
    );
    let mut source = String::new();
    for i in 0..n {
        source.push_str(&format!("class A{i}:\n    flag: int\n\n"));
    }
    source.push_str("def h0(x):\n    return x.flag\n\n");
    for i in 1..depth {
        source.push_str(&format!("def h{i}(x):\n    return h{}(x)\n\n", i - 1));
    }
    source.push_str("def _set_flag(obj):\n    obj.flag = 1\n\ndef gate(q):\n");
    for i in 0..n {
        source.push_str(&format!("    h{}(A{i}())\n", depth - 1));
    }
    source.push_str(writes);
    p.write("m.py", &source);
    p
}

#[test]
fn classes_passed_into_a_chain_share_one_graph_budget() {
    let targets = |reports: Vec<Value>| {
        reports
            .iter()
            .filter(|d| d["rule_code"] == "EFF201" && d["qualname"] == "gate")
            .map(|d| d["target"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    let one = check_linear(600, |n| helper_fan_in(n, n, "A0", ""));
    assert_eq!(targets(one), ["gate:reads:m.A0.flag"]);
    // When every class is a candidate, exhausting the graph budget must leave the
    // receiver unresolved. A partial list cannot decide it for all callers.
    let all = check_past_budgets(600, &["eff_rules::Reach::passed_classes"], |n| {
        helper_fan_in(n, n, "A*", "")
    });
    assert_eq!(targets(all), ["gate:unresolved-reads:flag"]);

    // Lengthen the read chain to spend the class budget while keeping the number
    // of allocations below the 64 tracked by construction analysis.
    // A separate helper only writes a fresh object unless it also receives q.
    let writes = |calls| {
        check_past_budgets(50, &["eff_rules::Reach::passed_classes"], |n| {
            helper_fan_in(n, 4 * n, "A*", calls)
        })
    };
    let fresh = writes("    _set_flag(A0())\n");
    assert_eq!(targets(fresh), ["gate:unresolved-reads:flag"]);
    let both = writes("    _set_flag(A0())\n    _set_flag(q)\n");
    assert_eq!(
        targets(both),
        ["gate:unresolved-reads:flag", "gate:unresolved-writes:flag"]
    );
}

/// The calls all pass the same receiver and a different key through the same relays.
/// A read boundary needs only the receiver. A write boundary that runs out of steps
/// must still report the store, with its key open.
#[test]
fn keys_passed_into_a_chain_share_one_graph_budget() {
    let shape = |n, target: &str, params: &str| {
        let p = Project::new(&format!("bounds_helper_keys_{n}"));
        p.write(
            "pyproject.toml",
            &format!(
                r#"[tool.heki.lint]
select = ["EFF201"]

[[tool.heki.effect-boundaries]]
name = "gate"
scopes = ["m.gate"]
{target}
unresolved = "report"
"#
            ),
        );
        let mut source = format!(
            "class Parser:\n    results: dict[str, int]\n\ndef h0({params}):\n    x.results[k] = 1\n    setattr(x, k, 1)\n"
        );
        for i in 1..n {
            source.push_str(&format!("\ndef h{i}(x, k):\n    h{}(x, k)\n", i - 1));
        }
        source.push_str("\ndef gate(p: Parser):\n");
        for i in 0..n {
            source.push_str(&format!("    h{}(p, '{i}')\n", n - 1));
        }
        p.write("m.py", &source);
        p
    };
    let targets = |reports: Vec<Value>| {
        reports
            .into_iter()
            .filter(|d| d["rule_code"] == "EFF201")
            .map(|d| d["target"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    let reads = check_linear(600, |n| {
        shape(n, r#"forbid-reads = ["m.Parser.results"]"#, "x, k")
    });
    assert_eq!(targets(reads), ["gate:reads:m.Parser.results"]);
    // A typed helper's store past the budget is under a key heki cannot tell as well.
    for params in ["x, k", "x: Parser, k: str"] {
        let writes = check_past_budgets(600, &["eff_rules::Reach::passed_keys"], |n| {
            shape(
                n,
                r#"forbid-writes = ['m.Parser.results["locked"]']"#,
                params,
            )
        });
        assert_eq!(
            targets(writes),
            ["gate:m.Parser.results[?]", "gate:unresolved-writes:*"],
            "{params}"
        );
    }
}

/// Each relay fixes one key and passes its own parameter on as the object, which the scope
/// passes as its own object and as a new one: the walk of the keys carries both objects
/// through every relay, one pair per key and object.
#[test]
fn keys_fixed_below_the_objects_pair_with_each_object() {
    let reports = check_linear(600, |n| {
        let p = Project::new(&format!("bounds_helper_key_pairs_{n}"));
        p.write(
            "pyproject.toml",
            r#"[tool.heki.lint]
select = ["EFF201"]

[[tool.heki.effect-boundaries]]
name = "gate"
scopes = ["m.gate"]
forbid-writes = ['m.Parser.results["locked"]']
"#,
        );
        let mut source =
            "class Parser:\n    results: dict[str, int]\n\ndef store(x, k):\n    x.results[k] = 1\n"
                .to_owned();
        for i in 0..n {
            let key = if i == 0 {
                "locked".to_owned()
            } else {
                i.to_string()
            };
            source.push_str(&format!("\ndef f{i}(x):\n    store(x, '{key}')\n"));
        }
        source.push_str("\ndef relay(x):\n");
        for i in 0..n {
            source.push_str(&format!("    f{i}(x)\n"));
        }
        source.push_str("\ndef gate(p: Parser):\n    relay(p)\n    relay(Parser())\n");
        p.write("m.py", &source);
        p
    });
    let targets: Vec<_> = reports
        .iter()
        .filter(|d| d["rule_code"] == "EFF201")
        .map(|d| (d["line"].as_u64().unwrap(), d["target"].as_str().unwrap()))
        .collect();
    // `relay(p)`, below the store, the relays and the calls of `relay`.
    let line = 5 + 3 * 600 + 2 + 600 + 3;
    assert_eq!(targets, [(line, r#"gate:m.Parser.results["locked"]"#)]);
}

/// A helper typed with the base of `n` generated subclasses, and of a chain of `n` more, stores
/// under the key it is passed, twelve times in each subclass's `load` and in each of `n` functions
/// handed the base. Each key pairs with the class of its object, which may be of the store's
/// class, and each object passed as the base may be of the subclass the second boundary names:
/// the class hierarchy is read once per class for the check, not once per pair or call, and the
/// subclasses down the chain share their bases.
#[test]
fn keyed_stores_of_many_subclasses_read_each_class_family_once() {
    let reports = check_linear(512, |n| {
        let p = Project::new(&format!("bounds_keyed_subclass_families_{n}"));
        p.write(
            "pyproject.toml",
            r#"[tool.heki.lint]
select = ["EFF201"]

[[tool.heki.effect-boundaries]]
name = "load"
scopes = ["m.*.load"]
forbid-writes = ['m.Model.fields["id"]']

[[tool.heki.effect-boundaries]]
name = "fill"
scopes = ["m.fill*"]
forbid-writes = ['m.Model7.fields["id"]']
"#,
        );
        let mut source = "class Model:\n    def __init__(self):\n        self.fields = {}\n\ndef put(obj: Model, name: str, value):\n    obj.fields[name] = value\n".to_owned();
        let stores = |i: usize, receiver: &str, indent: &str| {
            (0..12)
                .map(|j| {
                    let key = if i == 0 && j == 0 {
                        "id".to_owned()
                    } else {
                        format!("f{j}")
                    };
                    format!("{indent}put({receiver}, \"{key}\", row[{j}])\n")
                })
                .collect::<String>()
        };
        for i in 0..n {
            source.push_str(&format!(
                "\nclass Model{i}(Model):\n    def load(self, row):\n"
            ));
            source.push_str(&stores(i, "self", "        "));
        }
        for i in 0..n {
            source.push_str(&format!("\ndef fill{i}(m: Model, row):\n"));
            source.push_str(&stores(i, "m", "    "));
        }
        source.push_str("\nclass Deep0(Model):\n    pass\n");
        for i in 1..n {
            source.push_str(&format!("\nclass Deep{i}(Deep{}):\n    pass\n", i - 1));
        }
        p.write("m.py", &source);
        p
    });
    let targets: Vec<_> = reports
        .iter()
        .filter(|d| d["rule_code"] == "EFF201")
        .map(|d| (d["line"].as_u64().unwrap(), d["target"].as_str().unwrap()))
        .collect();
    assert_eq!(targets, [(10, r#"load:m.Model.fields["id"]"#)]);
}

/// A shallow helper can have as many stores as it has caller classes. Each use of
/// each receiver counts, even though no call forwards it.
#[test]
fn many_entry_stores_share_the_budget_for_their_receiver() {
    let reports = check_past_budgets(600, &["eff_rules::Reach::passed_classes"], |n| {
        let p = Project::new(&format!("bounds_helper_stores_{n}"));
        p.write(
            "pyproject.toml",
            r#"[tool.heki.lint]
select = ["EFF201"]

[[tool.heki.effect-boundaries]]
name = "gate"
scopes = ["m.gate"]
forbid-writes = ['m.A*.results["locked"]']
unresolved = "report"
fresh-objects = "report"
"#,
        );
        let mut source = String::new();
        for i in 0..n {
            source.push_str(&format!("class A{i}:\n    results: dict[str, int]\n\n"));
        }
        source.push_str("def store(x):\n");
        for i in 0..n {
            source.push_str(&format!("    x.results['locked'] = {i}\n"));
        }
        source.push_str("\ndef gate():\n");
        for i in 0..n {
            source.push_str(&format!("    store(A{i}())\n"));
        }
        p.write("m.py", &source);
        p
    });
    let gate: Vec<_> = reports
        .iter()
        .filter(|d| d["rule_code"] == "EFF201")
        .collect();
    assert_eq!(gate.len(), 1);
    assert_eq!(gate[0]["target"], "gate:unresolved-writes:results");
    assert_eq!(gate[0]["sites"], 600);
}

/// `h{k}(x)` reading and writing `x.results` and handing `x` to `h{k-1}`: `typed`, an effect
/// boundary's scope, hands `h{n-1}` an instance of `Node`, and `loose`, another scope, its own
/// parameter, which the reach binds to nothing along the chain.
fn passed_class_chain(n: usize) -> Project {
    let p = Project::new(&format!("bounds_passed_class_chain_{n}"));
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF201\"]\n\n[[tool.heki.effect-boundaries]]\nname = \"top\"\nscopes = [\"m.typed\", \"m.loose\"]\nforbid-reads = [\"m.Node.results\"]\nforbid-writes = [\"m.Node.results\"]\nunresolved = \"report\"\n",
    );
    let mut lines = vec![
        "class Node:".to_owned(),
        "    results: list[int] = []".to_owned(),
        String::new(),
        String::new(),
        "def h0(x):".to_owned(),
        "    x.results = []".to_owned(),
        "    return x.results".to_owned(),
    ];
    for k in 1..n {
        lines.extend([
            String::new(),
            String::new(),
            format!("def h{k}(x):"),
            "    x.results = []".to_owned(),
            format!("    return h{}(x), x.results", k - 1),
        ]);
    }
    lines.extend([
        String::new(),
        String::new(),
        "def typed(node: Node):".to_owned(),
        format!("    return h{}(node)", n - 1),
        String::new(),
        String::new(),
        "def loose(x):".to_owned(),
        format!("    return h{}(x)", n - 1),
    ]);
    p.write("m.py", &(lines.join("\n") + "\n"));
    p
}

/// The classes a scope's calls pass down a long chain of helpers that read and write their
/// parameter are decided once per helper and route.
#[test]
fn a_class_passed_down_a_long_chain_of_helpers_is_decided_in_linear_time() {
    let found = check_linear(4000, passed_class_chain);
    let messages = |scope: &str| -> Vec<String> {
        let mut out: Vec<String> = (found.iter())
            .filter(|d| d["rule_code"] == "EFF201" && d["qualname"] == scope)
            .map(|d| d["message"].as_str().unwrap().to_owned())
            .collect();
        out.sort();
        out
    };
    let forbids = |does: &str, how: &str| {
        format!(
            "`typed` {does} `m.Node.results` ({how} via `m.h3999`), which effect boundary `top` forbids"
        )
    };
    assert_eq!(
        messages("typed"),
        [
            forbids("reads", "by attribute"),
            forbids("writes", "through a helper")
        ]
    );
    let unknown = |does: &str| {
        format!(
            "`loose` {does} `results` on an object of unknown class (by attribute via `m.h3999`), so effect boundary `top` cannot tell what it does there"
        )
    };
    assert_eq!(messages("loose"), [unknown("reads"), unknown("writes")]);
}

/// The method at the end of a chain is reached once on the route passing an instance.
/// The same helper called without a known receiver remains unresolved.
#[test]
fn a_method_of_a_parameter_passed_through_helpers_is_resolved_in_linear_time() {
    let reports = check_linear(1500, |n| {
        let p = Project::new(&format!("bounds_helper_method_{n}"));
        p.write(
            "pyproject.toml",
            r#"[tool.heki.lint]
select = ["EFF201"]

[[tool.heki.effect-boundaries]]
name = "top"
scopes = ["m.gate"]
forbid-writes = ["m.Node.value"]
unresolved = "report"
"#,
        );
        let mut code = "class Node:\n    value = 0\n\n    def set(self):\n        self.value = 1\n\n\ndef h0(x):\n    x.set()\n".to_owned();
        for k in 1..n {
            code.push_str(&format!("\n\ndef h{k}(x):\n    h{}(x)\n", k - 1));
        }
        let end = n - 1;
        code.push_str(&format!(
            "\n\ndef gate(node: Node, other):\n    h{end}(node)\n    h{end}(other)\n"
        ));
        p.write("m.py", &code);
        p
    });
    let reports: Vec<_> = reports
        .iter()
        .filter(|d| d["rule_code"] == "EFF201")
        .collect();
    assert_eq!(reports.len(), 2);
    assert_eq!(reports[0]["target"], "top:m.Node.value");
    assert_eq!(reports[1]["target"], "top:unresolved-calls");
    assert_eq!(reports[0]["related"].as_array().unwrap().len(), 1501);
}

/// Past the budget a parameter's remaining calls stay unresolved, even when an earlier
/// one on that receiver names every target.
#[test]
fn repeated_calls_of_a_passed_receiver_keep_unknown_sites_past_the_budget() {
    let reports = check_past_budgets(4200, &["eff_rules::Reach::parameter_methods"], |n| {
        let p = Project::new(&format!("bounds_repeated_helper_method_{n}"));
        p.write(
            "pyproject.toml",
            r#"[tool.heki.lint]
select = ["EFF201"]

[[tool.heki.effect-boundaries]]
name = "top"
scopes = ["m.gate"]
forbid-writes = ["m.Node.value"]
unresolved = "report"
"#,
        );
        let calls = "    x.set()\n".repeat(n);
        let code = format!(
            "class Node:\n    value = 0\n\n    def set(self):\n        self.value = 1\n\n\ndef use(x):\n{calls}\n\ndef gate(node: Node):\n    use(node)\n"
        );
        p.write("m.py", &code);
        p
    });
    let targets: BTreeSet<_> = reports
        .iter()
        .filter(|d| d["rule_code"] == "EFF201")
        .map(|d| d["target"].as_str().unwrap())
        .collect();
    assert_eq!(
        targets,
        BTreeSet::from(["top:m.Node.value", "top:unresolved-calls"])
    );
}

/// `n / 8` scopes each passing an instance of every one of a few classes into a chain of helpers
/// that call a method on their parameter: each scope's search makes a node of each helper per
/// class and asks for the method each of them calls, so its steps stay the same as scopes are
/// added. The methods themselves are resolved once per helper and class for all the scopes.
#[test]
fn classes_passed_into_shared_helpers_by_many_scopes_stay_linear() {
    const CLASSES: usize = 4;
    const HELPERS: usize = 8;
    let reports = check_linear(800, |n| {
        let p = Project::new(&format!("bounds_receiver_classes_{n}"));
        p.write(
            "pyproject.toml",
            r#"[tool.heki.lint]
select = ["EFF201"]

[[tool.heki.effect-boundaries]]
name = "top"
scopes = ["m.gate*"]
forbid = ["blocking"]
"#,
        );
        let mut code = "import time\n\n\n".to_owned();
        for c in 0..CLASSES {
            let body = if c == 0 {
                "time.sleep(1)"
            } else {
                "return self"
            };
            code.push_str(&format!(
                "class A{c}:\n    def step(self):\n        {body}\n\n\n"
            ));
        }
        code.push_str("def h0(x):\n    x.step()\n");
        for k in 1..HELPERS {
            code.push_str(&format!(
                "\n\ndef h{k}(x):\n    x.step()\n    h{}(x)\n",
                k - 1
            ));
        }
        for s in 0..n / 8 {
            code.push_str(&format!("\n\ndef gate{s}():\n"));
            for c in 0..CLASSES {
                code.push_str(&format!("    h{}(A{c}())\n", HELPERS - 1));
            }
        }
        p.write("m.py", &code);
        p
    });
    let targets: Vec<_> = reports
        .iter()
        .filter(|d| d["rule_code"] == "EFF201")
        .map(|d| d["target"].as_str().unwrap())
        .collect();
    assert_eq!(targets, ["top:sleep"; 100]);
}

/// A binary tree of `helpers` helpers that call `method` on their parameter and hand it to
/// both children.
fn helper_tree(helpers: usize, method: &str) -> String {
    let mut code = String::new();
    for k in 0..helpers {
        code.push_str(&format!("\n\ndef h{k}(x):\n    x.{method}()\n"));
        for child in [2 * k + 1, 2 * k + 2].into_iter().filter(|&c| c < helpers) {
            code.push_str(&format!("    h{child}(x)\n"));
        }
    }
    code
}

/// A project whose boundary over `scopes` forbids writing `value` of the class `M0`.
fn class_tree_project(name: &str, scopes: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!(
            r#"[tool.heki.lint]
select = ["EFF201"]

[[tool.heki.effect-boundaries]]
name = "top"
scopes = ["{scopes}"]
forbid-writes = ["m.M0.value"]
"#
        ),
    );
    p
}

/// Classes `M0`, `M1`, ... whose `check` runs `body` of the class's number.
fn class_definitions(classes: usize, body: impl Fn(usize) -> &'static str) -> String {
    (0..classes)
        .map(|c| {
            format!(
                "class M{c}:\n    value = 0\n\n    def check(self):\n        {}\n\n\n",
                body(c)
            )
        })
        .collect()
}

/// `n / 8` scopes each handing new objects of three classes of sixty and a parameter of a fourth
/// into a tree of fifteen helpers: each scope's search makes a state of each helper per class it
/// hands in, so its states stay the same as scopes are added.
#[test]
fn scopes_sharing_classes_through_a_helper_tree_stay_linear() {
    const CLASSES: usize = 60;
    let reports = check_linear(800, |n| {
        let p = class_tree_project(&format!("bounds_class_tree_{n}"), "m.view*");
        let mut code = class_definitions(CLASSES, |_| "return self.value");
        code.push_str(&helper_tree(15, "check"));
        for s in 0..n / 8 {
            code.push_str(&format!("\n\ndef view{s}(arg: M0):\n"));
            for t in 0..3 {
                code.push_str(&format!("    h0(M{}())\n", (s * 3 + t) % CLASSES));
            }
            code.push_str("    h0(arg)\n");
        }
        p.write("m.py", &code);
        p
    });
    assert!(reports.iter().all(|d| d["rule_code"] != "EFF201"));
}

/// One scope handing new objects of `n / 8` classes into a tree of fifteen helpers: a state of
/// each helper per class.
#[test]
fn classes_from_one_scope_through_a_helper_tree_stay_linear() {
    let reports = check_linear(800, |n| {
        let p = class_tree_project(&format!("bounds_one_scope_class_tree_{n}"), "m.view");
        let mut code = class_definitions(n / 8, |_| "return self.value");
        code.push_str(&helper_tree(15, "check"));
        code.push_str("\n\ndef view():\n");
        for c in 0..n / 8 {
            code.push_str(&format!("    h0(M{c}())\n"));
        }
        p.write("m.py", &code);
        p
    });
    assert!(reports.iter().all(|d| d["rule_code"] != "EFF201"));
}

/// `n / 8` scopes each handing parameters of three classes into a tree of fifteen helpers, where
/// the method of the first class writes the attribute the boundary forbids: every scope reports
/// the write through its own chain of helpers.
#[test]
fn reported_writes_through_shared_class_helpers_stay_linear() {
    let reports = check_linear(800, |n| {
        let p = class_tree_project(&format!("bounds_reported_class_tree_{n}"), "m.view*");
        let mut code = class_definitions(3, |c| {
            if c == 0 {
                "self.value = 1"
            } else {
                "return self.value"
            }
        });
        code.push_str(&helper_tree(15, "check"));
        for s in 0..n / 8 {
            code.push_str(&format!(
                "\n\ndef view{s}(a: M0, b: M1, c: M2):\n    h0(a)\n    h0(b)\n    h0(c)\n"
            ));
        }
        p.write("m.py", &code);
        p
    });
    let reports: Vec<_> = reports
        .iter()
        .filter(|d| d["rule_code"] == "EFF201")
        .collect();
    assert_eq!(reports.len(), 100);
    for d in reports {
        assert_eq!(d["target"], "top:m.M0.value");
    }
}

/// `n / 16` scopes each handing new objects of three of six classes into a tree of `n / 16`
/// helpers that only read: the state of a helper a scope hands a class to holds nothing for the
/// boundary, nor does any state it reaches, so a later scope handing the same class does not walk
/// the tree again.
#[test]
fn scopes_sharing_a_growing_helper_tree_stay_linear() {
    const CLASSES: usize = 6;
    let reports = check_linear(1600, |n| {
        let p = class_tree_project(&format!("bounds_growing_class_tree_{n}"), "m.view*");
        let mut code = class_definitions(CLASSES, |_| "return self.value");
        code.push_str(&helper_tree(n / 16, "check"));
        for s in 0..n / 16 {
            code.push_str(&format!("\n\ndef view{s}():\n"));
            for t in 0..3 {
                code.push_str(&format!("    h0(M{}())\n", (s + t) % CLASSES));
            }
        }
        p.write("m.py", &code);
        p
    });
    assert!(reports.iter().all(|d| d["rule_code"] != "EFF201"));
}

/// A tree of `n / 8` helpers that read, a first scope handing it sixteen classes, and a second
/// handing it the same sixteen and twenty-four more, then writing a global its boundary allows:
/// the second scope's search, which does not walk the tree again for the first sixteen, could run
/// out of the budget for the classes it binds where the search walking them would not, so it
/// runs again walking every state, and that search spends the budget. The allowance the second
/// scope uses is marked once, by the search that counts.
fn receiver_budget_tree(n: usize) -> Project {
    let p = Project::new(&format!("bounds_receiver_budget_tree_{n}"));
    p.write(
        "pyproject.toml",
        r#"[tool.heki.lint]
select = ["EFF201"]

[[tool.heki.effect-boundaries]]
name = "top"
scopes = ["m.view*"]
forbid-writes = ["m.M0.value", "m.LIMIT"]
allow-writes = ["m.LIMIT"]
unused-allowances = "warning"
"#,
    );
    let mut code = String::from("LIMIT = 0\n\n\n");
    code.push_str(&class_definitions(40, |_| "return self.value"));
    code.push_str(&helper_tree(n / 8, "check"));
    code.push_str("\n\ndef view0():\n");
    for c in 0..16 {
        code.push_str(&format!("    h0(M{c}())\n"));
    }
    code.push_str("\n\ndef view1():\n    global LIMIT\n");
    for c in 0..40 {
        code.push_str(&format!("    h0(M{c}())\n"));
    }
    code.push_str("    LIMIT = 2\n");
    p.write("m.py", &code);
    p
}

#[test]
fn a_search_past_the_receiver_budget_with_states_it_did_not_walk_runs_again() {
    let owners = ["eff_rules::Reach::parameter_methods"];
    let reports = check_past_budgets(4000, &owners, receiver_budget_tree);
    assert!(reports.iter().all(|d| d["rule_code"] != "EFF201"));
    let (_, _, stderr) = receiver_budget_tree(4000).check(&[]);
    assert!(!stderr.contains("m.LIMIT"), "{stderr}");
}

/// A private class whose method stores its parameter, called at the end of a chain of `n`
/// private functions each handing its own parameter on, the first passed a function that waits,
/// and `n` attributes the method stores the same parameter in.
fn stored_parameter_chain(n: usize) -> Project {
    let p = Project::new(&format!("bounds_stored_parameter_chain_{n}"));
    let attrs: Vec<String> = (0..n).map(|i| format!("a{i}")).collect();
    let mut lines = vec![
        "import time".to_owned(),
        String::new(),
        String::new(),
        "def blocking():".to_owned(),
        "    time.sleep(1)".to_owned(),
        String::new(),
        String::new(),
        "def quiet():".to_owned(),
        "    pass".to_owned(),
        String::new(),
        String::new(),
        "class _Store:".to_owned(),
        format!("    def __init__(self, {}):", attrs.join(", ")),
    ];
    lines.extend(attrs.iter().map(|a| format!("        self.{a} = {a}")));
    lines.extend([String::new(), "    def use(self, fn):".to_owned()]);
    lines.extend(attrs.iter().map(|a| format!("        self.{a} = fn")));
    lines.extend([
        String::new(),
        String::new(),
        format!("QUIET = _Store({})", vec!["quiet"; n].join(", ")),
        String::new(),
        String::new(),
        "def _h0(store: _Store, fn):".to_owned(),
        "    store.use(fn)".to_owned(),
    ]);
    for k in 1..n {
        lines.extend([
            String::new(),
            String::new(),
            format!("def _h{k}(store: _Store, fn):"),
            format!("    _h{}(store, fn)", k - 1),
        ]);
    }
    lines.extend([
        String::new(),
        String::new(),
        "def wire(store: _Store):".to_owned(),
        format!("    _h{}(store, blocking)", n - 1),
        String::new(),
        String::new(),
        "async def run(store: _Store):".to_owned(),
        "    store.a0()".to_owned(),
    ]);
    p.write("m.py", &(lines.join("\n") + "\n"));
    p
}

/// Resolving a stored parameter through the calls handing it down a long chain reads each
/// function once, and the attributes the same parameter binds share the answer.
#[test]
fn a_parameter_stored_at_the_end_of_a_long_chain_is_resolved_in_linear_time() {
    let found = check_linear(2000, stored_parameter_chain);
    assert_eq!(blocking_callers(&found), ["run"]);
}

/// A private class storing its method's parameter, `n` subclasses deriving one from another,
/// each overriding the method with `super().put(fn)`, and a call of the last one's method passing
/// a function that waits.
fn super_chain(n: usize) -> Project {
    let p = Project::new(&format!("bounds_super_chain_{n}"));
    let mut lines = vec![
        "import time".to_owned(),
        String::new(),
        String::new(),
        "def blocking():".to_owned(),
        "    time.sleep(1)".to_owned(),
        String::new(),
        String::new(),
        "def quiet():".to_owned(),
        "    pass".to_owned(),
        String::new(),
        String::new(),
        "class _C0:".to_owned(),
        "    def __init__(self, hook):".to_owned(),
        "        self.hook = hook".to_owned(),
        String::new(),
        "    def put(self, fn):".to_owned(),
        "        self.hook = fn".to_owned(),
    ];
    for k in 1..n {
        lines.extend([
            String::new(),
            String::new(),
            format!("class _C{k}(_C{}):", k - 1),
            "    def put(self, fn):".to_owned(),
            "        super().put(fn)".to_owned(),
        ]);
    }
    let last = format!("_C{}", n - 1);
    lines.extend([
        String::new(),
        String::new(),
        format!("QUIET = {last}(quiet)"),
        String::new(),
        String::new(),
        format!("def wire(c: {last}):"),
        "    c.put(blocking)".to_owned(),
        String::new(),
        String::new(),
        format!("async def run(c: {last}):"),
        "    c.hook()".to_owned(),
    ]);
    p.write("m.py", &(lines.join("\n") + "\n"));
    p
}

/// The methods `super()` may run are looked up along the MRO of the class it is written in and
/// of each subclass with more than one base only: a chain of single-base subclasses is read in
/// time linear in each call site's subclasses.
#[test]
fn a_parameter_stored_through_a_long_chain_of_super_calls_is_resolved() {
    let found = check_linear(400, super_chain);
    assert_eq!(blocking_callers(&found), ["run"]);
}

/// A private class storing its method's parameter, `n` subclasses of it, and `n` functions each
/// calling the method on an instance typed with the base, one of them passing a function that
/// waits.
fn wide_subclass_sites(n: usize) -> Project {
    let p = Project::new(&format!("bounds_wide_subclass_sites_{n}"));
    let mut lines = vec![
        "import time".to_owned(),
        String::new(),
        String::new(),
        "def blocking():".to_owned(),
        "    time.sleep(1)".to_owned(),
        String::new(),
        String::new(),
        "def quiet():".to_owned(),
        "    pass".to_owned(),
        String::new(),
        String::new(),
        "class _C0:".to_owned(),
        "    def __init__(self, hook):".to_owned(),
        "        self.hook = hook".to_owned(),
        String::new(),
        "    def put(self, fn):".to_owned(),
        "        self.hook = fn".to_owned(),
    ];
    for k in 1..n {
        lines.extend([
            String::new(),
            String::new(),
            format!("class _C{k}(_C0):"),
            "    pass".to_owned(),
        ]);
    }
    lines.extend([
        String::new(),
        String::new(),
        "QUIET = _C0(quiet)".to_owned(),
    ]);
    for k in 0..n {
        let passed = if k == 0 { "blocking" } else { "quiet" };
        lines.extend([
            String::new(),
            String::new(),
            format!("def _site{k}(c: _C0):"),
            format!("    c.put({passed})"),
        ]);
    }
    lines.extend([
        String::new(),
        String::new(),
        "async def run(c: _C0):".to_owned(),
        "    c.hook()".to_owned(),
    ]);
    p.write("m.py", &(lines.join("\n") + "\n"));
    p
}

/// The overrides a call on an instance may run are looked up once per receiver class and method
/// name: `n` call sites over `n` subclasses walk the subclasses once.
#[test]
fn calls_of_a_method_of_a_wide_class_graph_look_up_its_overrides_once() {
    let found = check_linear(400, wide_subclass_sites);
    assert_eq!(blocking_callers(&found), ["run"]);
}

/// A private class storing its method's parameter, a chain of `n` public classes each deriving
/// the previous one, the first defining a method of the same name, and `n` functions each
/// calling the method on an instance of the last class.
fn deep_class_sites(n: usize) -> Project {
    let p = Project::new(&format!("bounds_deep_class_sites_{n}"));
    let mut lines = vec![
        "import time".to_owned(),
        String::new(),
        String::new(),
        "def blocking():".to_owned(),
        "    time.sleep(1)".to_owned(),
        String::new(),
        String::new(),
        "def quiet():".to_owned(),
        "    pass".to_owned(),
        String::new(),
        String::new(),
        "class _Store:".to_owned(),
        "    def __init__(self, hook):".to_owned(),
        "        self.hook = hook".to_owned(),
        String::new(),
        "    def put(self, fn):".to_owned(),
        "        self.hook = fn".to_owned(),
        String::new(),
        String::new(),
        "STORE = _Store(quiet)".to_owned(),
        String::new(),
        String::new(),
        "class P0:".to_owned(),
        "    def put(self, fn):".to_owned(),
        "        pass".to_owned(),
    ];
    for k in 1..n {
        lines.extend([
            String::new(),
            String::new(),
            format!("class P{k}(P{}):", k - 1),
            "    pass".to_owned(),
        ]);
    }
    let last = format!("P{}", n - 1);
    for k in 0..n {
        lines.extend([
            String::new(),
            String::new(),
            format!("def site{k}(c: {last}, s: _Store):"),
            "    c.put(quiet)".to_owned(),
        ]);
        if k == 0 {
            lines.push("    s.put(blocking)".to_owned());
        }
    }
    lines.extend([
        String::new(),
        String::new(),
        "async def run(s: _Store):".to_owned(),
        "    s.hook()".to_owned(),
    ]);
    p.write("m.py", &(lines.join("\n") + "\n"));
    p
}

/// The definition a method call finds along the MRO is looked up once per receiver class and
/// name: `n` call sites on a class at the end of a chain of `n` bases walk the chain once.
#[test]
fn calls_on_a_class_deep_in_a_chain_of_bases_look_up_its_definitions_once() {
    let found = check_linear(400, deep_class_sites);
    assert_eq!(blocking_callers(&found), ["run"]);
}

/// A class binding `flush` to a `classmethod` of another class of its module, `n` subclasses of
/// it, and `n` call sites of the name on its instances, each past a test ruling out the first
/// subclass.
fn class_body_member_sites(n: usize) -> Project {
    let p = Project::new(&format!("bounds_class_body_member_sites_{n}"));
    let mut lines = vec![
        "import time".to_owned(),
        String::new(),
        String::new(),
        "class Backend:".to_owned(),
        "    @classmethod".to_owned(),
        "    def flush(cls):".to_owned(),
        "        time.sleep(1)".to_owned(),
        String::new(),
        String::new(),
        "class Client:".to_owned(),
        "    flush = Backend.flush".to_owned(),
    ];
    for k in 0..n {
        lines.extend([
            String::new(),
            String::new(),
            format!("class C{k}(Client):"),
            "    pass".to_owned(),
            String::new(),
            String::new(),
            format!("def site{k}(c: Client):"),
            "    if isinstance(c, C0):".to_owned(),
            "        return".to_owned(),
            "    c.flush()".to_owned(),
        ]);
    }
    lines.extend([
        String::new(),
        String::new(),
        "async def run(c: Client):".to_owned(),
        "    c.flush()".to_owned(),
    ]);
    p.write("m.py", &(lines.join("\n") + "\n"));
    p
}

/// Which classes of a family find a name a class body binds to named objects is decided once
/// per class and name: `n` call sites on instances of a class with `n` subclasses list them
/// once, past the dispatch limit as below it, whatever classes they rule out. Past the limit
/// the call names no target.
#[test]
fn calls_of_a_name_a_class_body_binds_list_the_subclasses_once() {
    let found = check_linear(400, class_body_member_sites);
    assert!(blocking_callers(&found).is_empty());
}

/// A private class whose constructor stores each of its `n` parameters, constructed with a
/// function that waits for the last one.
fn stored_constructor_parameters(n: usize) -> Project {
    let p = Project::new(&format!("bounds_stored_constructor_parameters_{n}"));
    let params: Vec<String> = (0..n).map(|i| format!("a{i}")).collect();
    let mut lines = vec![
        "import time".to_owned(),
        String::new(),
        String::new(),
        "def blocking():".to_owned(),
        "    time.sleep(1)".to_owned(),
        String::new(),
        String::new(),
        "def quiet():".to_owned(),
        "    pass".to_owned(),
        String::new(),
        String::new(),
        "class _Store:".to_owned(),
        format!("    def __init__(self, {}):", params.join(", ")),
    ];
    lines.extend(params.iter().map(|a| format!("        self.{a} = {a}")));
    let mut passed = vec!["quiet"; n - 1];
    passed.push("blocking");
    lines.extend([
        String::new(),
        String::new(),
        format!("STORE = _Store({})", passed.join(", ")),
        String::new(),
        String::new(),
        "async def run(store: _Store):".to_owned(),
        format!("    store.a{}()", n - 1),
    ]);
    p.write("m.py", &(lines.join("\n") + "\n"));
    p
}

/// Each store of a parameter is read in constant time, whatever the number of parameters.
#[test]
fn a_constructor_storing_hundreds_of_parameters_reads_each_store_once() {
    let found = check_linear(200, stored_constructor_parameters);
    assert_eq!(blocking_callers(&found), ["run"]);
}

/// Each helper calls its parameter directly. The caller can see that on its first
/// visit, even when its name puts it before all the helpers in the worklist.
#[test]
fn handing_a_function_to_many_direct_callers_reads_each_once() {
    let found = check_linear(512, |n| {
        let p = Project::new(&format!("bounds_handing_leaves_{n}"));
        let mut source =
            String::from("import time\n\ndef fetch():\n    time.sleep(1)\n\ndef a(fn):\n");
        for i in 0..n {
            source.push_str(&format!("    g{i}(fn)\n"));
        }
        for i in 0..n {
            source.push_str(&format!("\ndef g{i}(fn):\n    fn()\n"));
        }
        source.push_str("\nasync def run():\n    a(fetch)\n");
        p.write("m.py", &source);
        p
    });
    assert_eq!(
        eff101_callers(&found),
        [("run".to_owned(), "exact".to_owned())]
    );
}

/// `a(fn)` handing `fn` to `branches` functions `g{i}`, each handing it to `h`, which calls it:
/// `a` is read again each time one of them grows.
fn handing_fan_out(branches: usize) -> Project {
    let p = Project::new(&format!("bounds_handing_fan_out_{branches}"));
    let mut lines = vec!["def h(fn):".to_owned(), "    fn()".to_owned()];
    lines.extend([String::new(), String::new(), "def a(fn):".to_owned()]);
    lines.extend((0..branches).map(|i| format!("    g{i}(fn)")));
    for i in 0..branches {
        lines.extend([
            String::new(),
            String::new(),
            format!("def g{i}(fn):"),
            "    h(fn)".to_owned(),
        ]);
    }
    p.write("m.py", &(lines.join("\n") + "\n"));
    p
}

/// Every visit of a function is charged its calls, so a fan-out of handing calls past the
/// module's budget leaves the facts open instead of reading the calls once per callee that grows.
#[test]
fn a_fan_out_of_handing_calls_is_charged_for_each_visit() {
    check_past_budgets(3000, &["heki_effect::resolver::handed"], handing_fan_out);
}

/// `h0(c)` calling `n / 2` members of its parameter (`c.m0()`, `c.m1()`, ...), and `h{k}(c)`
/// handing `c` on to `h{k-1}` down a chain of `n / 2` functions: each function of the chain calls
/// every member, `n * n / 4` facts in all.
fn member_handing_chain(n: usize) -> Project {
    let p = Project::new(&format!("bounds_member_handing_chain_{n}"));
    let half = n / 2;
    let mut lines = vec!["def h0(c):".to_owned()];
    lines.extend((0..half).map(|i| format!("    c.m{i}()")));
    for k in 1..half {
        lines.extend([
            String::new(),
            String::new(),
            format!("def h{k}(c):"),
            format!("    h{}(c)", k - 1),
        ]);
    }
    p.write("m.py", &(lines.join("\n") + "\n"));
    p
}

/// Every member a function of the chain calls is charged where it is read and where it is
/// joined, so the members of a parameter handed down a long chain leave the facts open past the
/// module's budget instead of growing with the square of the source.
#[test]
fn many_members_of_a_parameter_handed_down_a_long_chain_are_charged_for_each_fact() {
    check_past_budgets(
        3000,
        &["heki_effect::resolver::handed"],
        member_handing_chain,
    );
}

/// `h(fn)` copying its parameter down a chain (`f1 = f0`, `f2 = f1`, ...) and calling the last
/// copy once per copy, and `use` handing it a function that sleeps.
fn handing_copy_chain(n: usize) -> Project {
    let p = Project::new(&format!("bounds_handing_copy_chain_{n}"));
    let mut lines = vec![
        "import time".to_owned(),
        String::new(),
        String::new(),
        "def blocking():".to_owned(),
        "    time.sleep(1)".to_owned(),
        String::new(),
        String::new(),
        "def h(fn):".to_owned(),
        "    f0 = fn".to_owned(),
    ];
    lines.extend((1..n).map(|i| format!("    f{i} = f{}", i - 1)));
    lines.extend((0..n).map(|_| format!("    f{}()", n - 1)));
    lines.extend([
        String::new(),
        String::new(),
        "async def use():".to_owned(),
        "    h(blocking)".to_owned(),
    ]);
    p.write("m.py", &(lines.join("\n") + "\n"));
    p
}

/// Recording which parameters a function calls finds each value's copy root once, so calls
/// through the last of a long chain of copies take time linear in the function, and the call
/// handing the helper a function runs it.
#[test]
fn calls_through_a_long_copy_chain_of_a_parameter_find_its_root_once() {
    let found = check_linear(4000, handing_copy_chain);
    assert_eq!(blocking_callers(&found), ["use"]);
}

/// `a1` and `a2`, each returning one of `branches` calls of functions returning their
/// parameter, and in another module `use` handing a read-only parameter to `change` through
/// `b`, which returns what `a1` or `a2` returns.
fn forwarding_fan_outs(branches: usize) -> Project {
    let p = Project::new(&format!("bounds_forwarding_fan_outs_{branches}"));
    let mut lines = Vec::new();
    for a in ["a1", "a2"] {
        lines.push(format!("def {a}(x, flag):"));
        lines.extend((0..branches).map(|i| format!("    if flag == {i}:\n        return g{i}(x)")));
        lines.extend(["    return x".to_owned(), String::new(), String::new()]);
    }
    for i in 0..branches {
        lines.extend([
            format!("def g{i}(x):"),
            "    return x".to_owned(),
            String::new(),
            String::new(),
        ]);
    }
    p.write("m.py", &(lines.join("\n") + "\n")).write(
        "n.py",
        "from collections.abc import Sequence\n\nfrom m import a1, a2\n\n\ndef b(x, flag):\n    if flag:\n        return a1(x, flag)\n    return a2(x, flag)\n\n\ndef change(x):\n    if isinstance(x, list):\n        x.reverse()\n\n\ndef use(xs: Sequence[int]) -> None:\n    change(b(xs, 0))\n",
    );
    p
}

/// A function's calls are charged before they are read: the module calling two fan-outs of
/// another module, whose calls together exceed its budget, reads none of the second's calls and
/// decides nothing (`b` returns no parameter). A shape a size smaller is decided.
#[test]
fn a_module_reading_calls_past_its_budget_stops_reading_them() {
    let found = check_past_budgets(
        3000,
        &[
            "heki_effect::resolver::forwarded",
            "heki_effect::resolver::handed",
        ],
        forwarding_fan_outs,
    );
    assert_eq!(mut110_callers(&found), []);
    assert_eq!(
        mut110_callers(&check(&forwarding_fan_outs(3000 / SCALE))),
        [("use".to_owned(), "exact".to_owned())]
    );
}

/// `n` returns of one attribute read, past a call on a path to none of them
/// (`if flag < 0: log(flag); raise ...`): the returns share one walk back to the read.
fn returns_of_one_read(n: usize) -> String {
    let mut lines = vec![
        "def log(flag):".to_owned(),
        "    print(flag)".to_owned(),
        String::new(),
        String::new(),
        "def pick(s, flag):".to_owned(),
        "    items = s.items".to_owned(),
        "    if flag < 0:".to_owned(),
        "        log(flag)".to_owned(),
        "        raise ValueError".to_owned(),
    ];
    lines.extend((0..n).map(|i| format!("    if flag == {i}:\n        return items")));
    lines.push("    return items".to_owned());
    lines.join("\n") + "\n"
}

/// Whether a call may rebind the attribute between its read and each return is one walk of the
/// blocks between them, whatever the number of returns.
#[test]
fn many_returns_of_one_attribute_read_share_one_walk() {
    check_linear(3000, |n| {
        let p = Project::new(&format!("bounds_returns_of_one_read_{n}"));
        p.write("m.py", &returns_of_one_read(n));
        p
    });
}

/// A chain of modules, each function returning what the one of the module before returns, and
/// so handing its parameter on: each module's completion of both facts walks the rest of the
/// chain, within a budget proportional to the module, past which it decides nothing. A chain a
/// size smaller is decided.
fn forwarding_modules(n: usize) -> Project {
    let p = Project::new(&format!("bounds_forwarding_modules_{n}"));
    p.write("c/__init__.py", "")
        .write("c/m0.py", "def f0(x):\n    return x\n");
    for k in 1..n {
        p.write(
            &format!("c/m{k}.py"),
            &format!(
                "from c.m{j} import f{j}\n\n\ndef f{k}(x):\n    return f{j}(x)\n",
                j = k - 1
            ),
        );
    }
    p.write(
        "c/use.py",
        &format!(
            "from collections.abc import Sequence\n\nfrom c.m{last} import f{last}\n\n\ndef change(x):\n    if isinstance(x, list):\n        x.reverse()\n\n\ndef use(xs: Sequence[int]) -> None:\n    change(f{last}(xs))\n",
            last = n - 1
        ),
    );
    p
}

#[test]
fn a_parameter_returned_across_a_long_chain_of_modules_stays_within_the_budgets() {
    let owners = [
        "heki_effect::resolver::forwarded",
        "heki_effect::resolver::handed",
    ];
    let n = 2000;
    let found = check_past_budgets(n, &owners, forwarding_modules);
    assert_eq!(mut110_callers(&found), []);
    assert_eq!(
        mut110_callers(&check(&forwarding_modules(n / SCALE))),
        [("use".to_owned(), "exact".to_owned())]
    );
}

/// A module of `n` helpers, each handing the module it gets on to the one before, the first
/// storing into the module's import name through its parameter, and `n` modules, each handed to
/// its helper by a call: what the store binds is filed on every module through one walk of the
/// handovers back from the store, a step per helper. (Helpers spread over a chain of modules
/// also take the walks of `handed`, which grow with the chain from each module, see
/// `a_parameter_returned_across_a_long_chain_of_modules_stays_within_the_budgets`.)
fn modules_handed_down_a_chain_of_helpers(n: usize) -> Project {
    let p = Project::new(&format!("bounds_modules_handed_down_helpers_{n}"));
    let mut helpers =
        "from pkg import remote\n\n\ndef install0(module):\n    module.backend = remote\n"
            .to_owned();
    for k in 1..n {
        helpers += &format!(
            "\n\ndef install{k}(module):\n    install{j}(module)\n",
            j = k - 1
        );
    }
    p.write("pkg/__init__.py", "")
        .write(
            "pkg/backend.py",
            "import time\n\n\nclass Backend:\n    def get(self, url):\n        time.sleep(1)\n",
        )
        .write(
            "pkg/remote.py",
            "class Backend:\n    def get(self, url):\n        return None\n",
        )
        .write("pkg/helpers.py", &helpers);
    for k in 0..n {
        p.write(
            &format!("pkg/app{k}.py"),
            "import pkg.backend as backend\n\n\nasync def run(url):\n    backend.Backend().get(url)\n",
        )
        .write(
            &format!("pkg/use{k}.py"),
            &format!(
                "from pkg import app{k}\nfrom pkg.helpers import install{k}\n\ninstall{k}(app{k})\n"
            ),
        );
    }
    p
}

#[test]
fn modules_handed_down_a_chain_of_helpers_are_joined_once() {
    let n = 200;
    let found = check_linear(n, modules_handed_down_a_chain_of_helpers);
    // One report for the calls of every module, each through a name the store may bind.
    assert_eq!(
        eff101_callers(&found),
        [("run".to_owned(), "heuristic".to_owned())]
    );
}

/// `(qualname, certainty)` of each `EFF101` report in `found`.
fn eff101_callers(found: &[Value]) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = (found.iter())
        .filter(|d| d["rule_code"] == "EFF101")
        .map(|d| {
            let text = |key: &str| d[key].as_str().unwrap().to_owned();
            (text("qualname"), text("certainty"))
        })
        .collect();
    out.sort();
    out
}

/// A class with as many blocking overrides in subclasses as a call follows, and helpers calling
/// the method on two parameters and handing them on: down a short chain each helper keeps the
/// (parameter, subclass) ways of the effect, and a caller passing exact instances of the base runs
/// no override; down a long chain, past `PROVIDED_CHAIN_LIMIT` calls, and on three parameters,
/// past `PROVIDED_LIMIT` ways, the effect is taken to run whatever the arguments are, so what a
/// helper keeps stays bounded and the propagation linear in the chain. A caller passing its own
/// parameter may run the overrides.
#[test]
fn subclass_effects_kept_per_parameter_stay_bounded_down_a_long_chain() {
    let chain = |lines: &mut Vec<String>, name: &str, depth: usize| {
        lines.extend([
            String::new(),
            String::new(),
            format!("def {name}0(a: Base, b: Base):"),
            "    a.m()".to_owned(),
            "    b.m()".to_owned(),
        ]);
        for k in 1..depth {
            lines.extend([
                String::new(),
                String::new(),
                format!("def {name}{k}(a: Base, b: Base):"),
                format!("    {name}{}(b, a)", k - 1),
            ]);
        }
    };
    let shape = |n: usize| {
        let mut lines = vec![
            "import time".to_owned(),
            String::new(),
            String::new(),
            "class Base:".to_owned(),
            "    def m(self):".to_owned(),
            "        return 1".to_owned(),
        ];
        for s in 0..7 {
            lines.extend([
                String::new(),
                String::new(),
                format!("class Sub{s}(Base):"),
                "    def m(self):".to_owned(),
                "        time.sleep(1)".to_owned(),
            ]);
        }
        chain(&mut lines, "short", 10);
        chain(&mut lines, "long", n);
        lines.extend([
            String::new(),
            String::new(),
            "def wide(a: Base, b: Base, c: Base):".to_owned(),
            "    a.m()".to_owned(),
            "    b.m()".to_owned(),
            "    c.m()".to_owned(),
            String::new(),
            String::new(),
            "async def exact_short():".to_owned(),
            "    short9(Base(), Base())".to_owned(),
            String::new(),
            String::new(),
            "async def open_short(x: Base):".to_owned(),
            "    short9(x, Base())".to_owned(),
            String::new(),
            String::new(),
            "async def exact_long():".to_owned(),
            format!("    long{}(Base(), Base())", n - 1),
            String::new(),
            String::new(),
            "async def exact_wide():".to_owned(),
            "    wide(Base(), Base(), Base())".to_owned(),
        ]);
        let p = Project::new(&format!("bounds_provided_effects_{n}"));
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF101\"]\n",
        )
        .write("m.py", &(lines.join("\n") + "\n"));
        p
    };
    let found = check_linear(2000, shape);
    let heuristic = |name: &str| (name.to_owned(), "heuristic".to_owned());
    assert_eq!(
        eff101_callers(&found),
        [
            heuristic("exact_long"),
            heuristic("exact_wide"),
            heuristic("open_short"),
        ]
    );
}

/// Overrides that each call a method on a second parameter and hand their own receiver on
/// (`D{k}.go(self, x)` calling `x.go(self)`): a way through them needs one more parameter and
/// subclass at each call, until past `PROVIDED_CHAIN_LIMIT` calls the effect is taken to run
/// whatever the arguments are, so what each override keeps stays bounded and the propagation
/// linear in the chain. A caller passing its parameters may run the overrides; one calling an
/// exact instance runs none.
#[test]
fn subclass_needs_on_two_parameters_stay_bounded_down_a_long_chain() {
    let class = |lines: &mut Vec<String>, head: String, param: String, body: &str| {
        lines.extend([
            String::new(),
            String::new(),
            head,
            format!("    def go(self, {param}):"),
            format!("        {body}"),
        ]);
    };
    let shape = |n: usize| {
        let mut lines = vec!["import time".to_owned()];
        class(&mut lines, "class C0:".into(), "x".into(), "return 1");
        class(
            &mut lines,
            "class D0(C0):".into(),
            "x".into(),
            "time.sleep(1)",
        );
        for k in 1..n {
            class(&mut lines, format!("class C{k}:"), "x".into(), "return 1");
            let typed = format!("x: C{}", k - 1);
            class(
                &mut lines,
                format!("class D{k}(C{k}):"),
                typed,
                "return x.go(self)",
            );
        }
        let (top, below) = (n - 1, n - 2);
        lines.extend([
            String::new(),
            String::new(),
            format!("async def open_top(a: C{top}, b: C{below}):"),
            "    a.go(b)".to_owned(),
            String::new(),
            String::new(),
            "async def exact_top():".to_owned(),
            format!("    C{top}().go(C{below}())"),
        ]);
        let p = Project::new(&format!("bounds_provided_needs_{n}"));
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF101\"]\n",
        )
        .write("m.py", &(lines.join("\n") + "\n"));
        p
    };
    let found = check_linear(2000, shape);
    assert_eq!(
        eff101_callers(&found),
        [("open_top".to_owned(), "heuristic".to_owned())]
    );
}

/// The overrides of the shape above, each closing a call cycle and changing its argument in
/// place instead of blocking: a way to the cycle or the change keeps no chain, and needs one more
/// parameter and subclass at each call, until past `PROVIDED_CHAIN_LIMIT` needs the fact is taken
/// to arrive whatever the arguments are, so what each override keeps stays bounded and the
/// propagation linear in the chain. A caller passing its parameters may reach the cycle and the
/// change; one calling an exact instance with an argument no needed subclass can be reaches
/// neither, unless the override it runs is past the limit.
#[test]
fn subclass_cycles_and_changes_on_two_parameters_stay_bounded_down_a_long_chain() {
    let class = |lines: &mut Vec<String>, head: String, param: String, body: &[&str]| {
        lines.extend([
            String::new(),
            String::new(),
            head,
            format!("    def go(self, {param}):"),
        ]);
        lines.extend(body.iter().map(|line| format!("        {line}")));
    };
    let shape = |n: usize| {
        let mut lines = Vec::new();
        class(&mut lines, "class C0:".into(), "x".into(), &["return 1"]);
        class(
            &mut lines,
            "class D0(C0):".into(),
            "x".into(),
            &["x.append(1)", "return self.go(x)"],
        );
        for k in 1..n {
            class(
                &mut lines,
                format!("class C{k}:"),
                "x".into(),
                &["return 1"],
            );
            let typed = format!("x: C{}", k - 1);
            class(
                &mut lines,
                format!("class D{k}(C{k}):"),
                typed,
                &["return x.go(self)"],
            );
        }
        let (top, below) = (n - 1, n - 2);
        for (name, params, call) in [
            (
                "open_top",
                format!("a: C{top}, b: C{below}"),
                "a.go(b)".to_owned(),
            ),
            (
                "exact_top",
                String::new(),
                format!("C{top}().go(C{below}())"),
            ),
            // `D{k}.go` needs `k` subclasses: within the limit at 32, past it at 33.
            ("exact_within", String::new(), "D32().go(C31())".to_owned()),
            ("exact_past", String::new(), "D33().go(C32())".to_owned()),
        ] {
            lines.extend([
                String::new(),
                String::new(),
                format!("def {name}({params}):"),
                "    try:".to_owned(),
                format!("        {call}"),
                "    except Exception:".to_owned(),
                "        return None".to_owned(),
            ]);
        }
        let p = Project::new(&format!("bounds_provided_plain_needs_{n}"));
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF114\"]\n",
        )
        .write("m.py", &(lines.join("\n") + "\n"));
        p
    };
    let found = check_linear(2000, shape);
    let reported: Vec<&str> = (found.iter())
        .filter(|d| d["rule_code"] == "EFF114")
        .map(|d| d["qualname"].as_str().unwrap())
        .collect();
    assert_eq!(reported, ["open_top", "exact_past"]);
}

/// A receiver a constructor injects (`self.client = client`), called through a long chain of
/// helpers each handing the holder on (`h{k}(holder)` calling `h{k-1}(holder)`): each helper keeps
/// the ways the client's subclasses provide as needs on its parameter's attribute, until past
/// `PROVIDED_CHAIN_LIMIT` calls the effect is taken to run whatever the arguments are, so what
/// each helper keeps stays bounded and the propagation linear in the chain. A holder of a
/// hundred injected attributes keeps one held class per attribute at each call; a holder built
/// near the bottom with a sibling of the blocking class runs no blocking way.
#[test]
fn injected_receivers_handed_down_a_long_chain_stay_bounded() {
    let shape = |n: usize| {
        let attrs = 100;
        let params: Vec<String> = (0..attrs).map(|k| format!("c{k}: Client")).collect();
        let mut lines = vec![
            "import time".to_owned(),
            String::new(),
            String::new(),
            "class Client:".to_owned(),
            "    def send(self):".to_owned(),
            "        return 1".to_owned(),
            String::new(),
            String::new(),
            "class Blocking(Client):".to_owned(),
            "    def send(self):".to_owned(),
            "        time.sleep(1)".to_owned(),
            String::new(),
            String::new(),
            "class Quiet(Client):".to_owned(),
            "    def send(self):".to_owned(),
            "        return 2".to_owned(),
            String::new(),
            String::new(),
            "class Holder:".to_owned(),
            format!("    def __init__(self, {}):", params.join(", ")),
        ];
        lines.extend((0..attrs).map(|k| format!("        self.c{k} = c{k}")));
        lines.extend([
            String::new(),
            "    def send(self):".to_owned(),
            format!("        return self.c{}.send()", attrs - 1),
            String::new(),
            String::new(),
            "def h0(holder: Holder):".to_owned(),
            "    return holder.send()".to_owned(),
        ]);
        for k in 1..n {
            lines.extend([
                String::new(),
                String::new(),
                format!("def h{k}(holder: Holder):"),
                format!("    return h{}(holder)", k - 1),
            ]);
        }
        let args = |last: &str| {
            let mut a = vec!["Client()"; attrs - 1];
            a.push(last);
            a.join(", ")
        };
        lines.extend([
            String::new(),
            String::new(),
            "async def blocking_top():".to_owned(),
            format!("    h{}(Holder({}))", n - 1, args("Blocking()")),
            String::new(),
            String::new(),
            "async def plain_near():".to_owned(),
            format!("    h0(Holder({}))", args("Quiet()")),
        ]);
        let p = Project::new(&format!("bounds_injected_receivers_{n}"));
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF101\"]\n",
        )
        .write("m.py", &(lines.join("\n") + "\n"));
        p
    };
    let found = check_linear(2000, shape);
    let callers: Vec<String> = eff101_callers(&found).into_iter().map(|(q, _)| q).collect();
    assert_eq!(callers, ["blocking_top"]);
}

/// The ways a witness is chosen among (`EffectSummary::witness_ways`): `n` helpers, each
/// dispatching on `isinstance` of the parameter it hands on to the one below (four classes in
/// turn), so the sets of tests the ways are behind grow past `WITNESS_LIMIT`, the most kept per
/// effect, and a chain past the per-way length drops its tests.
#[test]
fn witness_ways_behind_isinstance_tests_stay_bounded_down_a_long_chain() {
    let shape = |n: usize| {
        let mut lines = vec![
            "import time".to_owned(),
            String::new(),
            String::new(),
            "class A:".to_owned(),
            "    pass".to_owned(),
            String::new(),
            String::new(),
            "class B:".to_owned(),
            "    pass".to_owned(),
            String::new(),
            String::new(),
            "class C:".to_owned(),
            "    pass".to_owned(),
            String::new(),
            String::new(),
            "class D:".to_owned(),
            "    pass".to_owned(),
            String::new(),
            String::new(),
            "def h0(x):".to_owned(),
            "    time.sleep(1)".to_owned(),
        ];
        for k in 1..n {
            let class = ["A", "B", "C", "D"][k % 4];
            lines.extend([
                String::new(),
                String::new(),
                format!("def h{k}(x):"),
                format!("    if isinstance(x, {class}):"),
                format!("        return h{}(x)", k - 1),
                format!("    return h{}(x)", k - 1),
            ]);
        }
        lines.extend([
            String::new(),
            String::new(),
            "async def top():".to_owned(),
            format!("    h{}(A())", n - 1),
        ]);
        let p = Project::new(&format!("bounds_witness_ways_{n}"));
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF101\"]\n",
        )
        .write("m.py", &(lines.join("\n") + "\n"));
        p
    };
    let found = check_linear(2000, shape);
    assert_eq!(
        eff101_callers(&found),
        [("top".to_owned(), "heuristic".to_owned())]
    );
}

/// A chain of helpers forwards two references to the same new object. The store at the
/// bottom reaches the allocation through the second parameter and the write through the first.
#[test]
fn earlier_stores_follow_parameter_aliases_through_calls() {
    let reports = check_linear(1000, |n| {
        let p = Project::new(&format!("bounds_sibling_alias_{n}"));
        p.write("pyproject.toml", SIBLING_CONFIG);
        let mut code = "kept = []\nclass Node:\n    pass\n\ndef step0(a: Node, b: Node):\n    kept.append(b)\n    a.flag = True\n".to_owned();
        for i in 1..n {
            code.push_str(&format!(
                "\ndef step{i}(a: Node, b: Node):\n    step{}(a, b)\n",
                i - 1
            ));
        }
        code.push_str(&format!(
            "\ndef run():\n    n = Node()\n    step{}(n, n)\n",
            n - 1
        ));
        p.write("m.py", &code);
        p
    });
    let found = reports.iter().find(|d| d["rule_code"] == "EFF201").unwrap();
    assert_eq!(found["target"], "scope:Node.flag");
    assert_eq!(found["related"].as_array().unwrap().len(), 1000);
}

const SIBLING_CONFIG: &str = r#"[tool.heki.lint]
select = ["EFF201"]
[[tool.heki.effect-boundaries]]
name = "scope"
scopes = ["m.run"]
forbid-writes = ["Node.flag"]
"#;

/// Each group of writes follows a different store. The calls keep one object and write
/// another. Only the optional final call writes the object it keeps.
#[test]
fn earlier_stores_past_the_budget_report_only_a_witnessed_write() {
    let calls = 350;
    let shape = |n: usize, publish_written: bool| {
        let p = Project::new(&format!("bounds_stored_siblings_{n}"));
        p.write("pyproject.toml", SIBLING_CONFIG);
        let params = (0..29)
            .map(|i| format!("p{i}: Node"))
            .collect::<Vec<_>>()
            .join(", ");
        let mut code = format!("kept = []\nclass Node:\n    pass\n\ndef apply({params}):\n");
        for kept in 0..5 {
            code.push_str(&format!("    kept.append(p{kept})\n"));
            for written in 5..29 {
                code.push_str(&format!("    p{written}.flag = True\n"));
            }
        }
        code.push_str("\ndef run():\n    held = Node()\n    n = Node()\n");
        let call = format!(
            "    apply({}, {})\n",
            ["held"; 5].join(", "),
            ["n"; 24].join(", ")
        );
        code.push_str(&call.repeat(n));
        if publish_written {
            code.push_str(&format!("    apply({})\n", ["held"; 29].join(", ")));
        }
        p.write("m.py", &code);
        p
    };
    let reported_lines = |publish_written| {
        let reports = check_past_budgets(calls, &["eff_rules::Reach::earlier_stores"], |n| {
            shape(n, publish_written)
        });
        reports
            .iter()
            .filter(|d| d["target"] == "scope:Node.flag")
            .map(|d| d["line"].as_u64().unwrap())
            .collect::<Vec<_>>()
    };
    assert!(reported_lines(false).is_empty());
    assert_eq!(reported_lines(true), [calls as u64 + 135]);
}

/// The values constructions bind to the read-only container fields of a frozen class
/// (`ModuleDecls::field_values`): `n` functions, each making an instance of a frozen dataclass of
/// eight fields with a read-only view in each, and replacing one; a function in another module
/// changes a field in place, which every value rejects.
#[test]
fn values_constructions_bind_to_frozen_fields_are_read_once_per_call() {
    let shape = |n: usize| {
        let p = Project::new(&format!("bounds_field_values_{n}"));
        let fields: Vec<String> = (0..8)
            .map(|k| format!("    f{k}: Mapping[str, int]"))
            .collect();
        let mut model = vec![
            "from collections.abc import Mapping".to_owned(),
            "from dataclasses import dataclass, replace".to_owned(),
            "from types import MappingProxyType".to_owned(),
            String::new(),
            String::new(),
            "@dataclass(frozen=True)".to_owned(),
            "class Held:".to_owned(),
        ];
        model.extend(fields);
        let views = ["MappingProxyType({})"; 8].join(", ");
        for i in 0..n {
            model.extend([
                String::new(),
                String::new(),
                format!("def make{i}() -> Held:"),
                format!("    held = Held({views})"),
                "    return replace(held, f0=MappingProxyType({}))".to_owned(),
            ]);
        }
        p.write("heki.toml", "[lint]\nextend-select = [\"MUT108\"]\n")
            .write("pkg/__init__.py", "")
            .write("pkg/model.py", &(model.join("\n") + "\n"))
            .write(
                "pkg/write.py",
                "from typing import Any, cast\n\nfrom pkg.model import Held\n\n\ndef write(held: Held) -> None:\n    cast(\"Any\", held.f3)[\"n\"] = 1\n",
            );
        p
    };
    let changed = |found: Vec<Value>| found.iter().filter(|d| d["rule_code"] == "MUT108").count();
    assert_eq!(changed(check_linear(2000, shape)), 0);
}

/// The objects constructions and other stores bind to an attribute of a private class
/// (`FieldValues::held`, `ProjectDecls::constructed_value`): `n` functions, each passed to one
/// construction of a private frozen dataclass, of one that is not frozen, of a class a
/// `dataclass_transform` builds, and of a private class whose `__init__` stores it, and stored
/// into the last two by a function of its own, and a call through each attribute in another
/// module, which past the candidate limit runs too many functions to name.
#[test]
fn objects_constructions_bind_to_private_attributes_are_joined_once() {
    let shape = |n: usize| {
        let p = Project::new(&format!("bounds_constructed_values_{n}"));
        let mut model = vec![
            "from dataclasses import dataclass".to_owned(),
            "from typing import dataclass_transform".to_owned(),
            String::new(),
            String::new(),
            "@dataclass_transform()".to_owned(),
            "def model(cls):".to_owned(),
            "    return cls".to_owned(),
            String::new(),
            String::new(),
            "@dataclass(frozen=True)".to_owned(),
            "class _Spec:".to_owned(),
            "    run: object".to_owned(),
            String::new(),
            String::new(),
            "@dataclass".to_owned(),
            "class _Loose:".to_owned(),
            "    run: object".to_owned(),
            String::new(),
            String::new(),
            "@model".to_owned(),
            "class _Modeled:".to_owned(),
            "    run: object".to_owned(),
            String::new(),
            String::new(),
            "class _Store:".to_owned(),
            "    def __init__(self, hook):".to_owned(),
            "        self.hook = hook".to_owned(),
        ];
        for i in 0..n {
            model.extend([
                String::new(),
                String::new(),
                format!("def step{i}(x):"),
                "    return x".to_owned(),
                String::new(),
                String::new(),
                format!("SPEC{i} = _Spec(step{i})"),
                format!("LOOSE{i} = _Loose(step{i})"),
                format!("MODELED{i} = _Modeled(step{i})"),
                format!("STORE{i} = _Store(step{i})"),
                String::new(),
                String::new(),
                format!("def set{i}(store: _Store, loose: _Loose):"),
                format!("    store.hook = step{i}"),
                format!("    loose.run = step{i}"),
            ]);
        }
        p.write("pkg/__init__.py", "")
            .write("pkg/model.py", &(model.join("\n") + "\n"))
            .write(
                "pkg/run.py",
                "from pkg.model import _Loose, _Modeled, _Spec, _Store\n\n\ndef run(spec: _Spec, store: _Store, loose: _Loose, modeled: _Modeled) -> None:\n    step = spec.run\n    step(1)\n    store.hook(2)\n    loose.run(3)\n    modeled.run(4)\n",
            );
        p
    };
    let errors = |found: Vec<Value>| found.iter().filter(|d| d["severity"] == "error").count();
    assert_eq!(errors(check_linear(2000, shape)), 0);
}

/// A handler of a recursion with `returns` clauses, each reporting the error and returning an exit
/// status through a chain of `links` copies of a module constant.
fn status_through_copies(returns: usize, links: usize) -> String {
    let mut out = vec![
        "import sys".to_owned(),
        String::new(),
        "FAILED = 4".to_owned(),
        String::new(),
        String::new(),
        "def visit(node):".to_owned(),
        "    return sum(visit(child) for child in node)".to_owned(),
        String::new(),
        String::new(),
        "def main(node, flag):".to_owned(),
        "    s0 = FAILED".to_owned(),
    ];
    for k in 1..=links {
        out.push(format!("    s{k} = s{}", k - 1));
    }
    out.push("    try:".to_owned());
    out.push("        visit(node)".to_owned());
    out.push("    except Exception as error:".to_owned());
    out.push("        print(error, file=sys.stderr)".to_owned());
    for _ in 0..returns {
        out.push("        if flag:".to_owned());
        out.push(format!("            return s{links}"));
    }
    out.push(format!("        return s{links}"));
    out.push("    return 0".to_owned());
    out.join("\n") + "\n"
}

/// The exit status of a handler's clause is read through the shape's table of copy roots: returns of
/// a value behind a long chain of copies take steps linear in the function, and the
/// clause stays a process boundary.
#[test]
fn exit_statuses_behind_copy_chains_are_read_from_a_table() {
    let shape = |n: usize| {
        let p = Project::new(&format!("bounds_status_{n}"));
        p.write("m.py", &status_through_copies(8, n));
        p
    };
    let counted = |p: &Project| {
        let path = p.dir.join(".walk-steps.json");
        let args = [
            "check",
            "--extend-select",
            "EFF114",
            "--output-format",
            "json",
            "--walk-steps",
            path.to_str().unwrap(),
            ".",
        ];
        let out = run(p, &args, &[0, 1]);
        (
            serde_json::from_slice::<Vec<Value>>(&out).unwrap(),
            walk_steps(&path),
        )
    };
    assert!(past_budgets(800, &[], shape, counted).is_empty());
}

/// `c.a` and `c.b` importing each other while they load and reading what the import binds:
/// `c.a` in its body, `c.b` at the end of a chain of `names` functions its body calls. `c.b`
/// also imports `names` names of `os.path`, all listed in its `__all__`.
fn module_read_while_loading(names: usize) -> Project {
    let p = Project::new("bounds_read_while_loading");
    p.write("c/__init__.py", "");
    p.write(
        "c/a.py",
        "import c.b

OWNER = c.b
",
    );
    let imports: String = (0..names)
        .map(|i| format!("from os.path import join as j{i}\n"))
        .collect();
    let all: String = (0..names).map(|i| format!("\"j{i}\", ")).collect();
    let chain: String = (0..names)
        .map(|i| format!("def g{i}():\n    return g{}()\n\n\n", i + 1))
        .collect();
    p.write(
        "c/b.py",
        &format!(
            "import c.a\n{imports}\n__all__ = [{all}]\n\n\n{chain}def g{names}():\n    return \
             c.a\n\n\nSTART = g0()\n"
        ),
    );
    selecting_import_cycles(p)
}

/// What a module reads while it loads (its `__all__`, the functions it calls) is collected once
/// for all its imports: the end of the chain reads the import of the cycle, so no import of the
/// cycle is named.
#[test]
fn the_names_a_module_reads_while_it_loads_are_collected_once() {
    let diags = check_linear(4_000, module_read_while_loading);
    let reports: Vec<&Value> = (diags.iter())
        .filter(|d| d["rule_code"] == "IMP101")
        .collect();
    assert_eq!(reports.len(), 1, "{reports:#?}");
    assert_eq!(
        reports[0]["help"],
        "break the cycle at one of its imports: move what the modules share into a module none \
         of them imports, or import the name only where it is used"
    );
}

/// `c.a` importing `Base` from `c.b`, which imports `c.a` back, and `c.d`, which binds `m` to
/// `names` modules one after another and reads `names` attributes off it in a function: each
/// read may be of every one of them.
fn attributes_off_many_imports(names: usize) -> Project {
    let p = Project::new("bounds_attributes_off_imports");
    p.write("c/__init__.py", "");
    p.write(
        "c/a.py",
        "from c.b import Base\n\n\ndef make() -> object:\n    return Base()\n",
    );
    p.write(
        "c/b.py",
        "import c.a\n\n\nclass Base:\n    pass\n\n\nOWNER = c.a\n",
    );
    let imports: String = (0..names).map(|i| format!("import m{i} as m\n")).collect();
    let reads: String = (0..names).map(|i| format!("    m.y{i}\n")).collect();
    p.write("c/d.py", &format!("{imports}\n\ndef reads():\n{reads}"));
    selecting_import_cycles(p)
}

/// The attributes a module reads off what its imports bind are followed within the budget of
/// the module; past it, the module may read any name of any module, so no import whose name
/// another module may read is named.
#[test]
fn the_attributes_a_module_reads_off_its_imports_are_followed_within_a_budget() {
    let diags = check_past_budgets(4_000, &["import_names_read"], attributes_off_many_imports);
    let reports: Vec<&Value> = (diags.iter())
        .filter(|d| d["rule_code"] == "IMP101")
        .collect();
    assert_eq!(reports.len(), 1, "{reports:#?}");
    assert_eq!(
        reports[0]["help"],
        "break the cycle at one of its imports: move what the modules share into a module none \
         of them imports, or import the name only where it is used"
    );
    let small = check_linear(10, attributes_off_many_imports);
    let small: Vec<&Value> = (small.iter())
        .filter(|d| d["rule_code"] == "IMP101")
        .collect();
    assert_eq!(
        small[0]["help"],
        "every import cycle of these modules goes through the import of `c.b` in `c.a`: move it \
         into the functions of `c.a` that use it"
    );
}

/// `c.a` importing `Base` from `c.b`, which imports `c.a` back, and `c.d`, whose function reads
/// a chain of `names` attributes off `c.a`, one assignment after another.
fn attribute_chain_off_an_import(names: usize) -> Project {
    let p = Project::new("bounds_attribute_chain_off_an_import");
    p.write("c/__init__.py", "");
    p.write(
        "c/a.py",
        "from c.b import Base\n\n\ndef make() -> object:\n    return Base()\n",
    );
    p.write(
        "c/b.py",
        "import c.a\n\n\nclass Base:\n    pass\n\n\nOWNER = c.a\n",
    );
    let chain: String = (1..=names)
        .map(|i| format!("    v{i} = v{}.x{i}\n", i - 1))
        .collect();
    p.write(
        "c/d.py",
        &format!("import c.a\n\n\ndef chain():\n    v0 = c.a\n{chain}    return v{names}\n"),
    );
    selecting_import_cycles(p)
}

/// Each step of a chain of attributes makes a name as long as the chain so far: past the budget
/// of the module the walk stops, and the module may read any name of any module.
#[test]
fn the_names_a_chain_of_attributes_off_an_import_makes_stop_at_the_budget() {
    let diags = check_past_budgets(400, &["import_names_read"], attribute_chain_off_an_import);
    let reports: Vec<&Value> = (diags.iter())
        .filter(|d| d["rule_code"] == "IMP101")
        .collect();
    assert_eq!(reports.len(), 1, "{reports:#?}");
    assert_eq!(
        reports[0]["help"],
        "break the cycle at one of its imports: move what the modules share into a module none \
         of them imports, or import the name only where it is used"
    );
    let small = check_linear(10, attribute_chain_off_an_import);
    let small: Vec<&Value> = (small.iter())
        .filter(|d| d["rule_code"] == "IMP101")
        .collect();
    assert_eq!(
        small[0]["help"],
        "every import cycle of these modules goes through the import of `c.b` in `c.a`: move it \
         into the functions of `c.a` that use it"
    );
}

/// `c.a` importing the private `_Base` from `c.b`, which imports `c.a` back, and `c.d`, whose
/// body reads a chain of `names` attributes off `c.a`, one assignment after another, and then
/// `c.a._Base`.
fn attribute_chain_then_a_private_read(names: usize) -> Project {
    let p = Project::new("bounds_attribute_chain_then_a_private_read");
    p.write("c/__init__.py", "");
    p.write(
        "c/a.py",
        "from c.b import _Base\n\n\ndef make() -> object:\n    return _Base()\n",
    );
    p.write(
        "c/b.py",
        "import c.a\n\n\nclass _Base:\n    pass\n\n\nOWNER = c.a\n",
    );
    let chain: String = (1..=names)
        .map(|i| format!("v{i} = v{}.x{i}\n", i - 1))
        .collect();
    p.write(
        "c/d.py",
        &format!("import c.a\n\nv0 = c.a\n{chain}BASE = c.a._Base\n"),
    );
    selecting_import_cycles(p)
}

/// Past the budget the module may read any name of any module, a private one too: the read of
/// `c.a._Base` after the chain is not followed, so the import binding `_Base` is not named.
#[test]
fn past_the_budget_a_module_may_read_any_private_name() {
    let diags = check_past_budgets(
        400,
        &["import_names_read"],
        attribute_chain_then_a_private_read,
    );
    let reports: Vec<&Value> = (diags.iter())
        .filter(|d| d["rule_code"] == "IMP101")
        .collect();
    assert_eq!(reports.len(), 1, "{reports:#?}");
    assert_eq!(
        reports[0]["help"],
        "break the cycle at one of its imports: move what the modules share into a module none \
         of them imports, or import the name only where it is used"
    );
}

/// `c.a` importing `Base` from `c.b`, which imports `c.a` back, and `c.d`, which merges `c.a`
/// with an attribute of each of `names` modules, one conditional after another, and reads
/// `attr` off the result in a function.
fn merged_imports_read(attr: &'static str) -> impl Fn(usize) -> Project {
    move |names| {
        let p = Project::new("bounds_merged_imports_read");
        p.write("c/__init__.py", "");
        p.write(
            "c/a.py",
            "from c.b import Base\n\n\ndef make() -> object:\n    return Base()\n",
        );
        p.write(
            "c/b.py",
            "import c.a\n\n\nclass Base:\n    pass\n\n\nOWNER = c.a\n",
        );
        let imports: String = (0..names).map(|i| format!("import m{i}\n")).collect();
        let merges: String = (0..names)
            .map(|i| format!("    v{} = v{i} if flag else m{i}.p\n", i + 1))
            .collect();
        p.write(
            "c/d.py",
            &format!(
                "import c.a\n{imports}\n\ndef merged(flag):\n    v0 = c.a\n{merges}    \
                 return v{names}.{attr}\n"
            ),
        );
        selecting_import_cycles(p)
    }
}

/// A value joining what the imports bind holds one node per join, not every module joined: a
/// read at the end of a chain of merges reaches `c.a` at its start once, so the import that
/// binds the name read is not named, and it is where another name is read.
#[test]
fn a_read_through_a_chain_of_merged_imports_reaches_each_module_once() {
    let general = "break the cycle at one of its imports: move what the modules share into a \
                   module none of them imports, or import the name only where it is used";
    let named = "every import cycle of these modules goes through the import of `c.b` in `c.a`: \
                 move it into the functions of `c.a` that use it";
    for (attr, help) in [("Base", general), ("Other", named)] {
        let diags = check_linear(2_000, merged_imports_read(attr));
        let reports: Vec<&Value> = (diags.iter())
            .filter(|d| d["rule_code"] == "IMP101")
            .collect();
        assert_eq!(reports.len(), 1, "{reports:#?}");
        assert_eq!(reports[0]["help"], help, "reading {attr}");
    }
}

/// A Django model whose `save` hands `super(Chained, v0)` an instance passed back through `links`
/// copies a loop carries, one loop phi per link, and a function creating models in a loop.
fn save_through_loop_copies(links: usize) -> String {
    let mut out = vec![
        "from django.db import models".to_owned(),
        String::new(),
        String::new(),
        "class Chained(models.Model):".to_owned(),
        "    def save(self, *args, **kwargs):".to_owned(),
    ];
    for k in 0..=links {
        out.push(format!("        v{k} = self"));
    }
    out.push("        for _ in args:".to_owned());
    for k in 0..links {
        out.push(format!("            v{k} = v{}", k + 1));
    }
    out.push(format!("            v{links} = self"));
    out.push("        return super(Chained, v0).save(*args, **kwargs)".to_owned());
    out.extend(
        [
            "",
            "",
            "def create_all(groups):",
            "    for g in groups:",
            "        Chained.objects.create(group=g)",
        ]
        .map(str::to_owned),
    );
    out.join("\n") + "\n"
}

/// Whether the instance a `save` override hands `super(Model, v)` is its own is a walk back
/// through the copies and phis of `v`, in steps linear in the chain: the override still saves
/// the row, so `create` in a loop stays an exact `EFF103`.
#[test]
fn a_save_handing_super_an_instance_through_loop_copies_takes_linear_steps() {
    let shape = |links: usize| {
        let p = Project::new(&format!("bounds_save_copies_{links}"));
        p.write("app/models.py", &save_through_loop_copies(links));
        p
    };
    let exact_creates = |found: Vec<Value>| {
        (found.iter())
            .filter(|d| d["rule_code"] == "EFF103" && d["certainty"] != "heuristic")
            .count()
    };
    assert_eq!(exact_creates(check(&shape(4))), 1);
    assert_eq!(exact_creates(check_linear(1600, shape)), 1);
}

/// An `async def` passing `__import__` an empty list as the names to take through `copies` copies
/// of it.
fn names_through_copies(copies: usize) -> String {
    let mut out = vec!["async def load():".to_owned(), "    c0 = []".to_owned()];
    for k in 1..=copies {
        out.push(format!("    c{k} = c{}", k - 1));
    }
    out.push(format!(
        "    __import__(\"pkg.slow\", fromlist=c{copies}).slow.wait()"
    ));
    out.join("\n") + "\n"
}

/// Whether nothing but the import call reads the list it takes names from is a walk over the
/// copies of the list, in steps linear in them: the call still gives the package, and the call
/// on it stays an exact `EFF101`.
#[test]
fn names_to_take_through_many_copies_take_linear_steps() {
    let shape = |copies: usize| {
        let p = Project::new(&format!("bounds_import_names_copies_{copies}"));
        p.write("pkg/__init__.py", "");
        p.write(
            "pkg/slow.py",
            "import time\n\n\ndef wait():\n    time.sleep(1)\n",
        );
        p.write("app/run.py", &names_through_copies(copies));
        p
    };
    let exact_blocking = |found: Vec<Value>| {
        (found.iter())
            .filter(|d| d["rule_code"] == "EFF101" && d["certainty"] != "heuristic")
            .count()
    };
    assert_eq!(exact_blocking(check(&shape(4))), 1);
    assert_eq!(exact_blocking(check_linear(1600, shape)), 1);
}

/// The positions of the tuples functions return, with a change of the cached value at each
/// position the caller reads (`MUT114`): a tuple of 8 items, nested 3 deep, and 28 positions are
/// followed; one of 9 items, nested 4 deep, or past 32 positions holds no known position, so a
/// read there reports nothing of the tuple (a subscript still reaches the items of what another
/// exit the argument does not rule out returns, `forward_nine`). A function returning its own
/// value inside a tuple converges, and both positions keep the cached value.
const RETURNED_POSITIONS: &str = r#"from functools import cache


@cache
def table(key):
    return {key: []}


def eight(key, flag):
    if flag:
        return table(key)
    return 1, 2, 3, 4, 5, 6, 7, table(key)


def nine(key, flag):
    if flag:
        return table(key)
    return 1, 2, 3, 4, 5, 6, 7, 8, table(key)


def three_deep(key, flag):
    if flag:
        return table(key)
    return (((table(key),),),)


def four_deep(key, flag):
    if flag:
        return table(key)
    return ((((table(key),),),),)


def positions_28(key):
    t = table(key)
    return (t, t, t, t, t, t, t, t), (t, t, t, t, t, t, t, t), (t, t, t, t, t, t, t, t)


def positions_37(key):
    t = table(key)
    return (
        (t, t, t, t, t, t, t, t),
        (t, t, t, t, t, t, t, t),
        (t, t, t, t, t, t, t, t),
        (t, t, t, t, t, t, t, t),
    )


def forward_nine(key):
    return nine(key, key is None)[8]


def forward_37(key):
    return positions_37(key)[3]


def forward_all_37(key):
    return positions_37(key)


def nested(key, n):
    if n:
        return nested(key, n - 1), table(key)
    return table(key)


def change(key):
    _, _, _, _, _, _, _, a = eight(key, False)
    a.pop(key)  # reported
    _, _, _, _, _, _, _, _, b = nine(key, False)
    b.pop(key)
    (((c,),),) = three_deep(key, False)
    c.pop(key)  # reported
    ((((d,),),),) = four_deep(key, False)
    d.pop(key)
    positions_28(key)[2][7].pop(key)  # reported
    positions_37(key)[3][7].pop(key)
    forward_nine(key).pop(key)  # reported
    forward_37(key)[7].pop(key)
    forward_all_37(key)[0][0].pop(key)
    inner, last = nested(key, 3)
    last.pop(key)  # reported
    inner.pop(key)  # reported
"#;

#[test]
fn positions_of_returned_tuples_stay_within_their_bounds() {
    let p = Project::new("bounds_returned_positions");
    p.write("m.py", RETURNED_POSITIONS);
    let reported: Vec<u64> = (check(&p).iter())
        .filter(|d| d["rule_code"] == "MUT114")
        .map(|d| d["line"].as_u64().unwrap())
        .collect();
    let expected: Vec<u64> = (RETURNED_POSITIONS.lines().zip(1..))
        .filter(|(line, _)| line.ends_with("# reported"))
        .map(|(_, n)| n)
        .collect();
    assert_eq!(reported, expected);
}

/// A returned tuple handed along `n` variables by a loop whose copies run against the order of
/// the blocks, one more each time round, then read at a position. Each variable starts as a tuple
/// of the same kind holding nothing shared, so the variables' types are known at once.
fn rotated_tuples(n: usize) -> String {
    let start: String = (1..=n)
        .map(|k| format!("    v{k} = fresh(key)\n"))
        .collect();
    let rotate: String = (1..=n)
        .rev()
        .map(|k| format!("        v{k} = v{}\n", k - 1))
        .collect();
    format!(
        "from functools import cache\n\n\n@cache\ndef table(key):\n    return {{key: []}}\n\n\ndef pair(key):\n    return table(key), None\n\n\ndef fresh(key):\n    return [], None\n\n\ndef rotate(key, flag):\n    v0 = pair(key)\n{start}    while flag:\n{rotate}    v{n}[0].pop(key)\n"
    )
}

/// The tuples a function's values may be go to their fixpoint in visits per value, not in passes
/// over the function per variable a loop hands them along: the read at the end reaches the cached
/// value.
#[test]
fn tuples_handed_along_a_loop_take_visits_per_value() {
    let shape = |n: usize| {
        let p = Project::new(&format!("bounds_rotated_tuples_{n}"));
        p.write("m.py", &rotated_tuples(n));
        p
    };
    let reported = |found: Vec<Value>| -> usize {
        (found.iter())
            .filter(|d| d["rule_code"] == "MUT114")
            .count()
    };
    assert_eq!(reported(check(&shape(4))), 1);
    assert_eq!(reported(check_linear(400, shape)), 1);
}

/// A returned tuple of a call made once for each of `n` variables, handed around a ring by a loop
/// (the first variable's tuple goes to the last, every other goes to the one before it), then
/// read at a position, and a cached list unpacked.
fn tuple_ring(n: usize) -> String {
    let start: String = (1..=n).map(|k| format!("    v{k} = pair(key)\n")).collect();
    let rotate: String = (1..n)
        .map(|k| format!("        v{k} = v{}\n", k + 1))
        .collect();
    format!(
        "from functools import cache\n\n\n@cache\ndef table(key):\n    return {{key: []}}\n\n\ndef pair(key):\n    return table(key), None\n\n\n@cache\ndef items(key):\n    return [[]]\n\n\ndef ring(key, flag):\n{start}    while flag:\n        first = v1\n{rotate}        v{n} = first\n    v1[0].pop(key)\n    head, _ = items(key)\n    head.pop(key)\n"
    )
}

/// A tuple display of `n` cached values returned on one exit and read by a computed index on the
/// other (`MUT114`): the walk back from the returns follows each element once, whichever exit it
/// meets first, and the element read is the cached value. The second call may take either exit.
#[test]
fn a_wide_tuple_read_by_a_computed_index_takes_a_step_per_element() {
    let found = check_linear(3_000, |n| {
        let elems = vec!["table(0)"; n].join(", ");
        let p = Project::new(&format!("bounds_wide_tuple_index_{n}"));
        p.write(
            "m.py",
            &format!(
                "from functools import cache\n\n\n@cache\ndef table(key):\n    return {{key: []}}\n\n\n\
                 def wide(i, flag):\n    t = ({elems},)\n    if flag:\n        return t[i]\n    return t\n\n\n\
                 def change(i):\n    wide(i, True).pop(0)\n    wide(i, i == 0)[-1].pop(0)\n"
            ),
        );
        p
    });
    let reported: Vec<u64> = (found.iter())
        .filter(|d| d["rule_code"] == "MUT114")
        .map(|d| d["line"].as_u64().unwrap())
        .collect();
    assert_eq!(reported, [17, 18], "{found:#?}");
}

/// A function with `n` exits returning a cached value, each behind a test of a parameter after a
/// chain of branches, called `n` times with constant arguments (`MUT114`): the tests at each exit
/// are read once per function, and a call decides at most `ExitTests::MAX_EXITS` exits. Every
/// call through `True` is reported. `pick(key, False, i)` and `few(key, False)` are not: each
/// call of the cached function is behind `flag`.
#[test]
fn the_tests_at_many_exits_are_read_once_per_function() {
    let found = check_linear(1_000, |n| {
        let exits: String = (0..n)
            .map(|i| format!("    if i == {i}:\n        if flag:\n            return table(key)\n"))
            .collect();
        let callers: String = (0..n)
            .map(|i| {
                format!(
                    "\n\ndef change{i}(key):\n    pick(key, True, {i}).clear()\n    \
                     pick(key, False, {i}).clear()\n    few(key, False).clear()\n"
                )
            })
            .collect();
        let p = Project::new(&format!("bounds_exit_tests_{n}"));
        p.write(
            "m.py",
            &format!(
                "from functools import cache\n\n\n@cache\ndef table(key):\n    return {{key: []}}\n\n\n\
                 def pick(key, flag, i):\n{exits}    return {{}}\n\n\n\
                 def few(key, flag):\n    if flag:\n        return table(key)\n    return {{}}\n{callers}"
            ),
        );
        p
    });
    let mut reported: Vec<&str> = (found.iter())
        .filter(|d| d["rule_code"] == "MUT114")
        .map(|d| d["qualname"].as_str().unwrap())
        .collect();
    reported.sort_unstable();
    reported.dedup();
    let lines = |name: &str| found.iter().filter(|d| d["qualname"] == name).count();
    assert_eq!((reported.len(), lines("change0")), (1_000, 1), "{found:#?}");
}

/// Each variable of a ring may be the tuple of every call, one more each time round: past the
/// budget of the function the tuples are unknown: no position of a value is read, and unpacking
/// reads nothing.
#[test]
fn tuples_handed_around_a_ring_are_unknown_past_the_budget() {
    let reported = |found: Vec<Value>| -> usize {
        (found.iter())
            .filter(|d| d["rule_code"] == "MUT114")
            .count()
    };
    let shape = |n: usize| {
        let p = Project::new(&format!("bounds_tuple_ring_{n}"));
        p.write("m.py", &tuple_ring(n));
        p
    };
    assert_eq!(reported(check(&shape(12))), 2);
    let owners = ["heki_rules::mut_rules::Mut202Fn::tuple_facts"];
    assert_eq!(reported(check_past_budgets(64, &owners, shape)), 0);
}

/// A scope calling `helpers` allowed helpers, each calling the next, the last one sleeping. A
/// boundary judging its `allow-calls` entries searches on past each of them to see whether
/// the entry held a report back: the searches share one budget, not one search per helper over
/// everything below it.
fn allowed_helpers_calling_each_other(helpers: usize) -> Project {
    let p = Project::new(&format!("bounds_allowed_helpers_{helpers}"));
    let imports: Vec<String> = (0..helpers).map(|i| format!("h{i}")).collect();
    let mut chain = vec!["import time\n".to_owned()];
    for i in 0..helpers {
        let call = if i + 1 < helpers {
            format!("h{}()", i + 1)
        } else {
            "time.sleep(1)".to_owned()
        };
        chain.push(format!("\ndef h{i}() -> None:\n    {call}\n"));
    }
    let calls: String = imports.iter().map(|h| format!("    {h}()\n")).collect();
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF201\"]\n\n[[tool.heki.effect-boundaries]]\nname = \"quiet\"\nscopes = [\"pkg.scope\"]\nforbid = [\"sleep\"]\nallow-calls = [\"pkg.helpers\"]\nunused-allowances = \"warning\"\n",
    )
    .write("pkg/__init__.py", "")
    .write("pkg/helpers.py", &chain.join(""))
    .write(
        "pkg/scope.py",
        &format!(
            "from pkg.helpers import {}\n\n\ndef entry() -> None:\n{calls}",
            imports.join(", ")
        ),
    );
    p
}

#[test]
fn allowed_helpers_calling_each_other_share_one_budget_for_the_searches_past_them() {
    let found = check_past_budgets(
        2_000,
        &["effect_boundaries_unused_allowances"],
        allowed_helpers_calling_each_other,
    );
    assert!(
        found.iter().all(|d| d["rule_code"] != "EFF201"),
        "{found:?}"
    );
}

/// `helpers` scope functions, each calling an allowed helper of its own, each helper calling
/// `shared`, which calls every scope function back. The search past each helper checks every
/// callee of `shared` and follows none (each is a scope function): the checks count against the
/// budget the searches share, not only the nodes and edges they keep.
fn allowed_helpers_calling_every_scope_back(helpers: usize) -> Project {
    let p = Project::new(&format!("bounds_allowed_helpers_back_{helpers}"));
    let names: Vec<String> = (0..helpers).map(|i| format!("h{i}")).collect();
    let back: String = (0..helpers)
        .map(|i| format!("    scope.e{i}()\n"))
        .collect();
    let helpers_py: String = (names.iter())
        .map(|h| format!("\n\ndef {h}() -> None:\n    shared()\n"))
        .collect();
    let scopes: String = (names.iter().enumerate())
        .map(|(i, h)| format!("\n\ndef e{i}() -> None:\n    {h}()\n"))
        .collect();
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF201\"]\n\n[[tool.heki.effect-boundaries]]\nname = \"quiet\"\nscopes = [\"pkg.scope\"]\nforbid = [\"sleep\"]\nallow-calls = [\"pkg.helpers.h*\"]\nunused-allowances = \"warning\"\n",
    )
    .write("pkg/__init__.py", "")
    .write(
        "pkg/helpers.py",
        &format!("from pkg import scope\n\n\ndef shared() -> None:\n{back}{helpers_py}"),
    )
    .write(
        "pkg/scope.py",
        &format!("from pkg.helpers import {}\n{scopes}", names.join(", ")),
    );
    p
}

#[test]
fn searches_past_allowed_helpers_pay_for_the_callees_they_check() {
    let found = check_past_budgets(
        2_000,
        &["effect_boundaries_unused_allowances"],
        allowed_helpers_calling_every_scope_back,
    );
    assert!(
        found.iter().all(|d| d["rule_code"] != "EFF201"),
        "{found:?}"
    );
}

/// `classes` classes `Model{i}` with the fields `id` and `f{i}`, as many classes `Record{i}`
/// with the field `id`, and a scope function per model reading `id` and its own field off a
/// parameter of unknown class, under a boundary forbidding the reads of every field of the
/// models, allowing `id` and `f*` of every model and `id` of every record, and judging its
/// allowances.
fn reads_on_unknown_objects(classes: usize) -> Project {
    let p = Project::new(&format!("bounds_unknown_reads_{classes}"));
    let models: String = (0..classes)
        .map(|i| {
            format!(
                "class Model{i}:\n    id: int\n    f{i}: str\n\n\nclass Record{i}:\n    id: int\n\n\ndef read{i}(row):\n    return row.id, row.f{i}\n\n\n"
            )
        })
        .collect();
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF201\"]\n\n[[tool.heki.effect-boundaries]]\nname = \"export\"\nscopes = [\"m.read*\"]\nforbid-reads = [\"Model*.*\"]\nallow-reads = [\"Model*.id\", \"Model*.f*\", \"Record*.id\"]\nunresolved = \"report\"\nunused-allowances = \"warning\"\n",
    )
    .write("m.py", &models);
    p
}

/// Each read on an object of unknown class is one the allowances cover for every class of the
/// models: the allowances naming its name for one of the models are found once per name, not
/// once per read, an allowance naming another name asks no class, and the records' allowance
/// asks the classes of one of the two families.
#[test]
fn reads_on_unknown_objects_find_the_allowances_they_use_once_per_name() {
    let found = check_linear(2_000, reads_on_unknown_objects);
    assert!(found.is_empty(), "{found:?}");
}

/// A standard-library stub tree of `builtins` and `modules`, and the rows the declaration
/// reader gives for it (`heki dump-library-types --stdlib`).
fn library_rows(name: &str, modules: &[(String, String)]) -> Vec<String> {
    let p = Project::new(name);
    let mut versions = String::from("builtins: 3.0-\n");
    p.write(
        "stdlib/builtins.pyi",
        "class object: ...\nclass int: ...\nclass tuple: ...\n",
    );
    for (module, source) in modules {
        versions.push_str(&format!("{module}: 3.0-\n"));
        p.write(&format!("stdlib/{module}.pyi"), source);
    }
    p.write("stdlib/VERSIONS", &versions);
    let (code, out, err) = p.heki(&["dump-library-types", "stdlib", "--stdlib"]);
    assert_eq!((code, err.as_str()), (0, ""));
    out.lines().map(str::to_owned).collect()
}

/// `a` re-exports `b.X` and `b` re-exports `a.X`: the walk ends, and `X` names no class.
#[test]
fn a_re_export_cycle_across_two_stubs_gives_no_row() {
    let rows = library_rows(
        "reader_reexport_cycle",
        &[
            (
                "a".to_owned(),
                "from b import X as X\ndef make() -> X: ...\n".to_owned(),
            ),
            ("b".to_owned(), "from a import X as X\n".to_owned()),
        ],
    );
    assert!(rows.iter().all(|r| !r.contains(".X")), "{rows:?}");
    assert!(rows.contains(&"P\ta.make\tf".to_owned()), "{rows:?}");
}

/// A class re-exported down a chain of 64 modules: the spellings within
/// `MAX_REEXPORT_DEPTH` (32) re-exports name it, the ones past it name nothing, whichever
/// module is read first.
#[test]
fn a_re_export_chain_past_the_limit_gives_no_row() {
    let mut modules = vec![("m0".to_owned(), "class X: ...\n".to_owned())];
    for i in 1..=64 {
        modules.push((
            format!("m{i}"),
            format!("from m{} import X as X\ndef make() -> X: ...\n", i - 1),
        ));
    }
    let rows = library_rows("reader_reexport_chain", &modules);
    for i in [1, 20, 32] {
        assert!(rows.contains(&format!("A\tm{i}.X\tm0.X")), "m{i}: {rows:?}");
        assert!(
            rows.contains(&format!("F\tm{i}.make\tf\tm0.X")),
            "m{i}: {rows:?}"
        );
    }
    for i in [33, 40, 64] {
        assert!(
            !rows.iter().any(|r| r.starts_with(&format!("A\tm{i}.X\t"))),
            "m{i}"
        );
        assert!(
            !rows
                .iter()
                .any(|r| r.starts_with(&format!("F\tm{i}.make\t"))),
            "m{i}"
        );
    }
}

/// A chain of 80 classes each the base of the next: a class with at most `MAX_MRO_ENTRIES`
/// (64) classes past it in its MRO has its `C` row, one with more none, and its members keep
/// their rows.
#[test]
fn a_base_chain_past_the_limit_gives_no_mro_row() {
    let mut source = String::from("class C0: ...\n");
    for i in 1..=80 {
        source.push_str(&format!(
            "class C{i}(C{}):\n    def f{i}(self) -> int: ...\n",
            i - 1
        ));
    }
    let rows = library_rows("reader_base_chain", &[("m".to_owned(), source)]);
    let mro = |i: usize| rows.iter().find(|r| r.starts_with(&format!("C\tm.C{i}\t")));
    assert_eq!(mro(2).map(String::as_str), Some("C\tm.C2\tm.C1\tm.C0"));
    assert_eq!(mro(64).map(|r| r.split('\t').count()), Some(66));
    assert!(mro(65).is_none() && mro(80).is_none());
    assert!(rows.contains(&"F\tm.C80.f80\tm\tbuiltins.int".to_owned()));
}

/// Each class of a chain of 30 passes its parameter twice to the next (`C{n}(C{n-1}[tuple[T, T]])`),
/// which doubles the arguments per class: the read ends at once, the classes whose arguments stay
/// within `MAX_MRO_ARGUMENT_NODES` (256) keep their `C` row and the deeper ones have none.
#[test]
fn doubling_base_arguments_past_the_limit_give_no_mro_row() {
    let mut source = String::from(
        "from typing import Generic, TypeVar\nT = TypeVar('T')\nclass C0(Generic[T]): ...\n",
    );
    for i in 1..=30 {
        source.push_str(&format!(
            "class C{i}(C{}[tuple[T, T]]):\n    def f{i}(self) -> int: ...\n",
            i - 1
        ));
    }
    let typing =
        "class _SpecialForm: ...\nGeneric: _SpecialForm\ndef TypeVar(name: str) -> object: ...\n";
    let modules = [
        ("typing".to_owned(), typing.to_owned()),
        ("m".to_owned(), source),
    ];
    let limit = std::time::Duration::from_secs(10);
    let (rows, took) = common::least_time_below(limit, || {
        common::timed(|| library_rows("reader_doubling_bases", &modules))
    });
    assert!(took < limit, "{took:?}");
    let mro = |i: usize| rows.iter().any(|r| r.starts_with(&format!("C\tm.C{i}\t")));
    assert!(mro(2));
    assert!(!mro(12) && !mro(30), "{rows:?}");
    assert!(rows.contains(&"F\tm.C30.f30\tm\tbuiltins.int".to_owned()));
}

/// Six aliases, each a tuple of 32 of the one before, which expanded where they are used would
/// be 32^6 nodes: an annotation past `MAX_TYPE_STEPS` (16,384) steps has no type and a class
/// with such a base no `C` row, the read ends at once, and the small alias keeps its rows.
#[test]
fn aliases_each_repeating_the_one_before_give_no_type_past_the_limit() {
    let mut source = String::from(
        "from typing import Generic, TypeVar\nT = TypeVar('T')\nclass Base(Generic[T]): ...\n",
    );
    for i in 1..=6 {
        let item = if i == 1 {
            "int".to_owned()
        } else {
            format!("A{}", i - 1)
        };
        source.push_str(&format!("A{i} = tuple[{}]\n", vec![item; 32].join(", ")));
    }
    source.push_str("class Small(Base[A1]): ...\nclass Huge(Base[A6]): ...\n");
    source.push_str("def small() -> A1: ...\ndef huge() -> A6: ...\n");
    let typing =
        "class _SpecialForm: ...\nGeneric: _SpecialForm\ndef TypeVar(name: str) -> object: ...\n";
    let modules = [
        ("typing".to_owned(), typing.to_owned()),
        ("m".to_owned(), source),
    ];
    let limit = std::time::Duration::from_secs(10);
    let (rows, took) = common::least_time_below(limit, || {
        common::timed(|| library_rows("reader_alias_products", &modules))
    });
    assert!(took < limit, "{took:?}");
    let small = format!("builtins.tuple[{}]", vec!["builtins.int"; 32].join(", "));
    assert!(
        rows.contains(&format!("F\tm.small\tf\t{small}")),
        "{rows:?}"
    );
    assert!(
        rows.contains(&format!("C\tm.Small\tm.Base[{small}]")),
        "{rows:?}"
    );
    assert!(
        !(rows.iter()).any(|r| r.starts_with("F\tm.huge\t") || r.starts_with("C\tm.Huge\t")),
        "{rows:?}"
    );
}

/// `Both(Left, Right[X])` with `Left(Base[int])`, `Right(Base[tuple[T, T]])` and `X` of 150
/// nodes: `Right` would place 301 nodes in `Base`, past `MAX_MRO_ARGUMENT_NODES` (256), but the
/// walk keeps `Base` from `Left` (without arguments, as `Left` is written without them), so
/// `Both` keeps its `C` row; `Only(Right[X])`, which keeps that entry, has none.
#[test]
fn an_entry_past_the_limit_the_walk_does_not_keep_leaves_the_mro() {
    let x = format!("tuple[{}]", vec!["int"; 149].join(", "));
    let source = format!(
        "from typing import Generic, TypeVar\nT = TypeVar('T')\nclass Base(Generic[T]): ...\n\
         class Left(Base[int]): ...\nclass Right(Base[tuple[T, T]]): ...\n\
         class Both(Left, Right[{x}]): ...\nclass Only(Right[{x}]): ...\n"
    );
    let typing =
        "class _SpecialForm: ...\nGeneric: _SpecialForm\ndef TypeVar(name: str) -> object: ...\n";
    let rows = library_rows(
        "reader_mro_entry_again",
        &[
            ("typing".to_owned(), typing.to_owned()),
            ("m".to_owned(), source),
        ],
    );
    let placed_x = format!("builtins.tuple[{}]", vec!["builtins.int"; 149].join(", "));
    let both = format!("C\tm.Both\tm.Left\tm.Base\tm.Right[{placed_x}]");
    assert!(rows.contains(&both), "{rows:?}");
    assert!(
        !rows.iter().any(|r| r.starts_with("C\tm.Only\t")),
        "{rows:?}"
    );
}

/// A stub module of 10,000 classes, each with a method and an attribute: the rows grow
/// linearly, and the read stays within a linear bound of the same module `SCALE` times smaller.
#[test]
fn a_ten_thousand_class_stub_module_is_read_linearly() {
    let module = |n: usize| {
        let mut source = String::from("class Base:\n    def get(self) -> int: ...\n");
        for i in 0..n {
            source.push_str(&format!(
                "class K{i}(Base):\n    size: int\n    def f(self) -> K{i}: ...\n"
            ));
        }
        vec![("m".to_owned(), source)]
    };
    let (small_rows, big_rows) = timed_linear(1_000, 10_000, |n| {
        let modules = module(n);
        let (rows, took) = common::timed(|| library_rows(&format!("reader_classes_{n}"), &modules));
        (rows.len(), took)
    });
    assert_eq!(big_rows - 2, 10 * (small_rows - 2));
}

/// A hierarchy `depth` classes deep under `OrderedDict`, each class defining a method of its
/// own, and a function calling members the deepest class inherits from `OrderedDict`.
fn ordered_dict_hierarchy(depth: usize) -> String {
    let mut lines = vec![
        "from collections import OrderedDict".to_owned(),
        String::new(),
        String::new(),
        "class C0(OrderedDict[str, int]):".to_owned(),
        "    def m0(self) -> int:".to_owned(),
        "        return 0".to_owned(),
    ];
    for i in 1..depth {
        lines.push(String::new());
        lines.push(String::new());
        lines.push(format!("class C{i}(C{}):", i - 1));
        lines.push(format!("    def m{i}(self) -> int:"));
        lines.push(format!("        return {i}"));
    }
    lines.push(String::new());
    lines.push(String::new());
    lines.push(format!("def use(c: C{}) -> None:", depth - 1));
    lines.push("    c.move_to_end(\"a\")".to_owned());
    lines.push("    c.popitem()".to_owned());
    lines.join("\n") + "\n"
}

/// Whether a class an instance may be overrides a member the library base declares is read
/// along the hierarchy once per call: the members inherited from a standard-library container
/// resolve at any depth, in time linear in it.
#[test]
fn members_inherited_from_a_stdlib_container_through_a_deep_hierarchy() {
    let found = check_linear(200, |depth| {
        let p = Project::new(&format!("bounds_stdlib_members_{depth}"));
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF201\"]\n\n[[tool.heki.effect-boundaries]]\nname = \"b\"\nscopes = [\"m.use\"]\nforbid-writes = [\"C0.flag\"]\nallow-writes = []\nunresolved = \"report\"\n",
        );
        p.write("m.py", &ordered_dict_hierarchy(depth));
        p
    });
    assert!(
        found.iter().all(|d| d["rule_code"] != "EFF201"),
        "{found:?}"
    );
}

/// One function making `lambdas` lambdas, each passed to `sorted` and given a default, and
/// calling a value joined from `lambdas` conditionals.
fn many_lambdas(lambdas: usize) -> String {
    let mut text =
        String::from("class Node:\n    def poke(self) -> bool:\n        return True\n\n\n");
    text.push_str("def keep(node: Node) -> None:\n    return None\n\n\n");
    text.push_str("def many(nodes: list[Node], c: bool) -> None:\n    step = keep\n");
    for _ in 0..lambdas {
        text.push_str(
            "    nodes = sorted(nodes, key=lambda n, d=Node(): n.poke())\n    step = keep if c else step\n",
        );
    }
    text.push_str("    step(nodes[0])\n");
    text
}

/// The context of a lambda is found from the function making it, which is walked once for each
/// lambda it makes: a function with thousands of them finishes.
#[test]
fn many_lambdas_in_one_function_are_typed_from_their_context() {
    check_linear(2000, |lambdas| {
        let p = Project::new(&format!("bounds_lambdas_{lambdas}"));
        p.write("m.py", &many_lambdas(lambdas));
        p
    });
}

/// The lambdas of [`the_uses_of_many_lambdas_in_one_function_are_found_in_one_pass`]: well
/// below the size past which the function's budgets leave it unanalyzed.
const LAMBDA_USES: usize = 6000;

/// A coroutine making `lambdas` lambdas, each passed to `sorted` with a default, whose key
/// blocks.
fn many_lambdas_in_a_coroutine(lambdas: usize) -> String {
    let mut text = String::from(
        "import time\n\n\nclass Node:\n    def poke(self) -> bool:\n        time.sleep(1)\n        return True\n\n\n",
    );
    text.push_str("async def many(nodes: list[Node]) -> None:\n");
    for _ in 0..lambdas {
        text.push_str("    nodes = sorted(nodes, key=lambda n, d=Node(): n.poke())\n");
    }
    text
}

fn many_lambdas_passed_to_a_field(lambdas: usize) -> String {
    let mut text = String::from(
        "import time\nfrom collections.abc import Callable\nfrom dataclasses import dataclass\n\n\nclass Node:\n    def poke(self) -> bool:\n        time.sleep(1)\n        return True\n\n\n@dataclass\nclass Spec:\n    name: str\n    when: Callable[[Node, Node], bool]\n\n\n",
    );
    text.push_str("def many() -> list[Spec]:\n    specs = []\n");
    for _ in 0..lambdas {
        text.push_str("    specs.append(Spec(\"x\", lambda a, b: b.poke()))\n");
    }
    text.push_str("    return specs\n");
    text
}

/// The parameter each lambda of a module is passed to is found in one pass over each function
/// and each parameter typed once: a search of the calls for each lambda, or of the lambdas for
/// each call, grows faster than the function.
#[test]
fn the_parameters_many_lambdas_are_passed_to_are_found_in_one_pass() {
    check_linear(LAMBDA_USES, |lambdas| {
        let p = Project::new(&format!("bounds_lambda_parameters_{lambdas}"));
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF201\"]\n\n[[tool.heki.effect-boundaries]]\nname = \"gate\"\nscopes = [{ passed-to = \"m.Spec\", parameter = \"when\" }]\nforbid = [\"sleep\"]\n",
        );
        p.write("m.py", &many_lambdas_passed_to_a_field(lambdas));
        p
    });
}

/// A module body passing `rows` functions to a field, a third each through an identity-typed
/// wrapper, through `functools.partial`, and through a lambda calling the function.
fn many_functions_passed_to_a_field(rows: usize) -> String {
    let mut text = String::from(
        "import functools\nimport time\nfrom collections.abc import Callable\nfrom dataclasses import dataclass\nfrom typing import ParamSpec, TypeVar\n\nQ = ParamSpec(\"Q\")\nR = TypeVar(\"R\")\n\n\n@dataclass\nclass Spec:\n    name: str\n    run: Callable[[int], None]\n\n\ndef late(function: Callable[Q, R]) -> Callable[Q, R]:\n    return function\n\n\ndef step(value: int, other: int = 0) -> None:\n    time.sleep(1)\n\n\nROWS = (\n",
    );
    for i in 0..rows {
        text.push_str(match i % 3 {
            0 => "    Spec(\"x\", run=late(step)),\n",
            1 => "    Spec(\"x\", run=functools.partial(step, other=1)),\n",
            _ => "    Spec(\"x\", run=lambda value: step(value)),\n",
        });
    }
    text.push_str(")\n");
    text
}

/// The functions the rows of a table pass to a parameter are found in one pass over the module
/// and resolved where its body is summarized, and what each lambda forwards to where the lambda
/// is: a search of the calls for each row, or of the wrappers for each argument, grows faster
/// than the table.
#[test]
fn the_functions_many_rows_pass_are_found_in_one_pass() {
    let diags = check_linear(LAMBDA_USES, |rows| {
        let p = Project::new(&format!("bounds_call_arguments_{rows}"));
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF201\"]\n\n[[tool.heki.effect-boundaries]]\nname = \"run\"\nscopes = [{ passed-to = \"m.Spec\", parameter = \"run\" }]\nforbid = [\"sleep\"]\n",
        );
        p.write("m.py", &many_functions_passed_to_a_field(rows));
        p
    });
    assert!(
        (diags.iter()).any(|d| d["rule_code"] == "EFF201" && d["qualname"] == "step"),
        "{diags:?}"
    );
}

/// `classes` registries, each with its own `register` method and a passed-to table naming it,
/// one function calling each registry's method with a function that sleeps, and a function for
/// each registry calling it on a union of the registry and another class with the method: the
/// configuration and the module.
fn many_registries(classes: usize) -> (String, String) {
    let scopes: Vec<String> = (0..classes)
        .map(|i| format!("{{ passed-to = \"m.R{i}.register\", parameter = \"on\" }}"))
        .collect();
    let config = format!(
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF201\"]\n\n[[tool.heki.effect-boundaries]]\nname = \"registries\"\nscopes = [{}]\nforbid = [\"sleep\"]\n",
        scopes.join(", ")
    );
    let mut text = String::from(
        "import time\n\n\ndef step(event) -> None:\n    time.sleep(1)\n\n\nclass Other:\n    def register(self, callback) -> None:\n        pass\n\n\n",
    );
    for i in 0..classes {
        text.push_str(&format!(
            "class R{i}:\n    def register(self, on) -> None:\n        pass\n\n\n"
        ));
    }
    text.push_str("def wire() -> None:\n");
    for i in 0..classes {
        text.push_str(&format!("    R{i}().register(step)\n"));
    }
    for i in 0..classes {
        text.push_str(&format!(
            "\n\ndef either{i}(r: R{i} | Other) -> None:\n    r.register(step)\n"
        ));
    }
    (config, text)
}

/// The tables naming a method through its class are looked up by the method's name and the
/// class of each call's receiver, once per receiver class, and a call on a union resolves each
/// member once: trying every table at every call grows with the calls times the tables. The walk
/// budgets do not count the lookup, so it is timed ([`timed_linear`]).
#[test]
fn many_method_tables_are_looked_up_by_the_receivers_class() {
    const N: usize = 2000;
    let (small_found, found) = timed_linear(N / 10, N, |n| {
        let (config, source) = many_registries(n);
        let p = module_project(&format!("bounds_method_tables_{n}"), &config, &source);
        let ((_, stdout, _), took) = common::timed(|| p.check(&["--output-format", "json"]));
        let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
        let found = (diags.iter()).any(|d| d["rule_code"] == "EFF201" && d["qualname"] == "step");
        (found, took)
    });
    assert!(small_found && found);
}

/// One call passing a function and `fields` string keyword arguments.
fn one_call_with_many_string_arguments(fields: usize) -> String {
    let mut text = String::from(
        "import time\nfrom collections.abc import Callable\n\n\nclass Spec:\n    def __init__(self, run: Callable[[int], None], **fields: str) -> None:\n        self.run = run\n\n\ndef step(value: int) -> None:\n    time.sleep(1)\n\n\nROW = Spec(\n    run=step,\n",
    );
    for i in 0..fields {
        text.push_str(&format!("    field{i}=\"value-{i}\",\n"));
    }
    text.push_str(")\n");
    text
}

/// The arguments of one call with many string arguments are read once for the call: a copy of
/// what the call passes for each argument holds arguments times arguments entries until the
/// module is done. No step counter meters the copies, so the shape only checks that the
/// arguments are still found.
#[test]
fn the_arguments_of_one_call_are_read_once_for_all_its_parameters() {
    let diags = check_linear(LAMBDA_USES, |fields| {
        let p = Project::new(&format!("bounds_call_constants_{fields}"));
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF201\"]\n\n[[tool.heki.effect-boundaries]]\nname = \"run\"\nscopes = [{ passed-to = \"m.Spec\", parameter = \"run\" }]\nforbid = [\"sleep\"]\n",
        );
        p.write("m.py", &one_call_with_many_string_arguments(fields));
        p
    });
    assert!(
        (diags.iter()).any(|d| d["rule_code"] == "EFF201" && d["qualname"] == "step"),
        "{diags:?}"
    );
}

/// A callee read through a chain of attribute aliases, called once per lambda: the callee's name
/// is read within a bounded number of steps for each call, so a function with many calls through
/// the end of a chain does not walk the chain for each of them.
#[test]
fn a_callee_behind_an_alias_chain_is_named_in_bounded_steps_per_call() {
    check_linear(LAMBDA_USES, |lambdas| {
        let p = Project::new(&format!("bounds_lambda_callee_chain_{lambdas}"));
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF201\"]\n\n[[tool.heki.effect-boundaries]]\nname = \"gate\"\nscopes = [{ passed-to = \"m.Spec\", parameter = \"when\" }]\nforbid = [\"sleep\"]\n",
        );
        let mut text = String::from(
            "import time\n\n\nclass Spec:\n    def __init__(self, when):\n        self.when = when\n\n\ndef chain():\n    a0 = Spec\n",
        );
        for i in 1..=12 {
            text.push_str(&format!("    a{i} = a{}.x\n", i - 1));
        }
        for _ in 0..lambdas {
            text.push_str("    a12(lambda: time.sleep(1))\n");
        }
        p.write("m.py", &text);
        p
    });
}

/// The uses of the lambdas a function makes are found in one pass over the function and kept
/// for each lambda: a pass over the function for each lambda it makes, or a lookup of the
/// called function among the module's for each call of it, grows faster than the function.
#[test]
fn the_uses_of_many_lambdas_in_one_function_are_found_in_one_pass() {
    check_linear(LAMBDA_USES, |lambdas| {
        let p = Project::new(&format!("bounds_lambda_uses_{lambdas}"));
        p.write("m.py", &many_lambdas_in_a_coroutine(lambdas));
        p
    });
}

/// A base with `n` subclasses, and `n` functions each reading a name the base lacks from a typed
/// parameter.
fn reads_of_an_absent_name_on_a_wide_family(n: usize) -> String {
    let mut text =
        String::from("class Base:\n    def poke(self) -> bool:\n        return True\n\n\n");
    for i in 0..n {
        text.push_str(&format!("class Sub{i}(Base):\n    pass\n\n\n"));
    }
    for i in 0..n {
        text.push_str(&format!(
            "def read{i}(b: Base) -> None:\n    b.absent\n\n\n"
        ));
    }
    text
}

/// Whether a class family can have a name is decided once for the class and the name: a typed
/// read of a name the class lacks does not walk the family again for each read site.
#[test]
fn many_reads_of_an_absent_name_on_a_wide_class_family_walk_the_family_once() {
    check_linear(2000, |n| {
        let p = Project::new(&format!("bounds_absent_reads_{n}"));
        p.write("m.py", &reads_of_an_absent_name_on_a_wide_family(n));
        p
    });
}

/// A chain of `n` classes, each the base of the next, and one typed read of a name none has.
fn read_of_an_absent_name_on_a_deep_chain(n: usize) -> String {
    let mut text = String::from("class C0:\n    pass\n\n\n");
    for i in 1..=n {
        text.push_str(&format!("class C{i}(C{}):\n    pass\n\n\n", i - 1));
    }
    text.push_str("def read(x: C0) -> None:\n    x.absent\n");
    text
}

/// A read of a name on the root of a long chain of subclasses visits each class of the chain
/// once, not each class's whole MRO.
#[test]
fn a_read_of_an_absent_name_on_a_deep_class_chain_visits_each_class_once() {
    check_linear(2000, |n| {
        let p = Project::new(&format!("bounds_absent_chain_{n}"));
        p.write("m.py", &read_of_an_absent_name_on_a_deep_chain(n));
        p
    });
}

/// A thread writer holding a module lock that calls a chain of `n` helpers, started by `n`
/// functions nested in one function, which clears the state first.
fn threads_started_in_nested_scopes(n: usize) -> Project {
    let mut lines: Vec<String> = [
        "import threading",
        "",
        "_lock = threading.Lock()",
        "seen: list[int] = []",
        "",
        "",
        "def _work():",
        "    with _lock:",
        "        seen.append(1)",
        "    _step_0()",
    ]
    .map(str::to_owned)
    .to_vec();
    for i in 0..n {
        lines.extend([
            String::new(),
            String::new(),
            format!("def _step_{i}():"),
            format!("    _step_{}()", i + 1),
        ]);
    }
    lines.extend(
        [
            "",
            "",
            &format!("def _step_{n}():"),
            "    pass",
            "",
            "",
            "def outer():",
        ]
        .map(str::to_owned),
    );
    lines.push("    seen.clear()".to_owned());
    for i in 0..n {
        lines.extend([
            format!("    def start_{i}():"),
            "        threading.Thread(target=_work).start()".to_owned(),
            format!("    start_{i}()"),
        ]);
    }
    let p = Project::new(&format!("bounds_threads_started_in_nested_scopes_{n}"));
    p.write("m.py", &(lines.join("\n") + "\n"));
    p
}

/// The scope holding the starts of the threads that reach each function only moves outward,
/// so each helper of the chain is walked once per scope it takes, not once per start; the
/// instructions holding the starts are found in one pass over the function's instructions, which
/// at this size takes more steps than the smallest the comparison checks; the clear made before
/// every start is not reported.
#[test]
fn threads_started_in_many_nested_scopes_walk_their_callees_once_per_scope() {
    let found = check_linear(2_000, threads_started_in_nested_scopes);
    let reported: Vec<&Value> = found
        .iter()
        .filter(|d| d["rule_code"] == "EFF117")
        .collect();
    assert!(reported.is_empty(), "{reported:#?}");
}

/// `n` thread entries, each started after a test that the thread a global holds is not alive,
/// all reaching one chain of `n` helpers, the last writing a list holding a lock, which a root
/// clears holding none.
fn tested_starts_reaching_a_chain(n: usize) -> Project {
    let mut lines: Vec<String> = [
        "import threading",
        "",
        "_lock = threading.Lock()",
        "_t = None",
        "seen: list[int] = []",
        "",
        "",
        "def running():",
        "    return _t is not None and _t.is_alive()",
        "",
        "",
        "def clear():",
        "    seen.clear()",
    ]
    .map(str::to_owned)
    .to_vec();
    for i in 0..n {
        lines.extend([
            String::new(),
            String::new(),
            format!("def start_{i}():"),
            "    global _t".to_owned(),
            "    if running():".to_owned(),
            "        return".to_owned(),
            format!("    _t = threading.Thread(target=_entry_{i})"),
            "    _t.start()".to_owned(),
            String::new(),
            String::new(),
            format!("def _entry_{i}():"),
            "    _step_0()".to_owned(),
            String::new(),
            String::new(),
            format!("def _step_{i}():"),
            format!("    _step_{}()", i + 1),
        ]);
    }
    lines.extend(
        [
            "",
            "",
            &format!("def _step_{n}():"),
            "    with _lock:",
            "        seen.append(1)",
        ]
        .map(str::to_owned),
    );
    let p = Project::new(&format!("bounds_tested_starts_reaching_a_chain_{n}"));
    p.write("m.py", &(lines.join("\n") + "\n"));
    p
}

/// The threads that run each function only grow from no entry to one to many, so each helper
/// of the chain is walked a bounded number of times however many entries reach it; each start
/// reads its test once. The clear on the main thread meets the writer on the threads.
#[test]
fn tested_starts_reaching_a_chain_walk_each_helper_a_bounded_number_of_times() {
    let found = check_linear(2_000, tested_starts_reaching_a_chain);
    let reported: Vec<&str> = (found.iter())
        .filter(|d| d["rule_code"] == "EFF117")
        .map(|d| d["qualname"].as_str().unwrap())
        .collect();
    assert_eq!(reported, ["clear"]);
}

/// One function making `n` threads each in a branch nested in the previous one, each stored in
/// a global after a test that the thread there is not alive.
fn tested_starts_in_nested_branches(n: usize) -> Project {
    let mut lines: Vec<String> = [
        "import threading",
        "",
        "_lock = threading.Lock()",
        "_t = None",
        "seen: list[int] = []",
        "",
        "",
        "def _work():",
        "    with _lock:",
        "        seen.append(1)",
        "",
        "",
        "def start(flags):",
        "    global _t",
    ]
    .map(str::to_owned)
    .to_vec();
    for i in 0..n {
        let indent = "    ".repeat(i + 1);
        lines.extend([
            format!("{indent}if _t is None or not _t.is_alive():"),
            format!("{indent}    _t = threading.Thread(target=_work)"),
            format!("{indent}    _t.start()"),
            format!("{indent}if flags[{i}]:"),
        ]);
    }
    lines.push(format!("{}seen.clear()", "    ".repeat(n + 1)));
    let p = Project::new(&format!("bounds_tested_starts_in_nested_branches_{n}"));
    p.write("m.py", &(lines.join("\n") + "\n"));
    p
}

/// Each start reads the branches above it for its test, within one budget for the function,
/// so the reads stay proportional to the function however deep the branches nest.
#[test]
fn tested_starts_in_nested_branches_read_their_tests_within_the_function_budget() {
    let found = check_linear(200, tested_starts_in_nested_branches);
    let reported: Vec<&str> = (found.iter())
        .filter(|d| d["rule_code"] == "EFF117")
        .map(|d| d["qualname"].as_str().unwrap())
        .collect();
    assert_eq!(reported, ["start"]);
}

/// A constructor making `n` branches between a call on `self` that starts a thread through a
/// chain of `n` helpers and a call of a helper writing a dict holding no lock, which the
/// thread clears holding one, and a method calling that helper `n` times.
fn constructor_starts_through_a_chain(n: usize) -> Project {
    let mut lines: Vec<String> = [
        "import threading",
        "",
        "",
        "class Cache:",
        "    def __init__(self, flags):",
        "        self.lock = threading.Lock()",
        "        self.items = {}",
        "        self._start_0()",
    ]
    .map(str::to_owned)
    .to_vec();
    for i in 0..n {
        lines.extend([
            format!("        if flags[{i}]:"),
            format!("            self.items[{i}] = {i}"),
        ]);
    }
    lines.extend(
        [
            "        self._fill()",
            "",
            "    def _loop(self):",
            "        with self.lock:",
            "            self.items.clear()",
            "",
            "    def _fill(self):",
            "        self.items[\"x\"] = 1",
            "",
            "    def rebuild(self):",
        ]
        .map(str::to_owned),
    );
    lines.extend((0..n).map(|_| "        self._fill()".to_owned()));
    for i in 0..n {
        lines.push(String::new());
        lines.push(format!("    def _start_{i}(self):"));
        lines.push(if i + 1 == n {
            "        threading.Thread(target=self._loop).start()".to_owned()
        } else {
            format!("        self._start_{}()", i + 1)
        });
    }
    let p = Project::new(&format!("bounds_constructor_starts_through_a_chain_{n}"));
    p.write("m.py", &(lines.join("\n") + "\n"));
    p
}

/// Whether a thread start can run before a call walks the blocks once from each call and
/// start of the constructor, and none from a function with more calls than it orders; whether
/// a helper starts a thread walks each helper of the chain once. The writes after the start, the
/// constructor's own and the helper's, run on the constructing thread beside the thread.
#[test]
fn constructor_starts_through_a_chain_order_its_calls_in_linear_steps() {
    let found = check_linear(2_000, constructor_starts_through_a_chain);
    let reported: Vec<&str> = (found.iter())
        .filter(|d| d["rule_code"] == "EFF117")
        .map(|d| d["qualname"].as_str().unwrap())
        .collect();
    assert_eq!(reported, ["Cache.__init__", "Cache._fill"]);
}

/// A project whose Python environment holds `n` packages, each declaring a function whose result
/// is a blocking connection: the project imports all of them and calls into the first ten.
fn environment_packages(p: &Project, n: usize) {
    let site = ".venv/lib/python3.12/site-packages";
    p.write(
        "pyproject.toml",
        "[project]\nname = \"app\"\n\n[tool.heki.library-types]\npython = \".venv\"\n",
    )
    .write(
        ".venv/pyvenv.cfg",
        "home = /nonexistent/bin\nversion_info = 3.12.4\n",
    );
    let mut app = String::new();
    for i in 0..n {
        p.write(
            &format!("{site}/ns{i}/__init__.pyi"),
            "import sqlite3\n\ndef connect() -> sqlite3.Connection: ...\n",
        );
        app.push_str(&format!("import ns{i}\n"));
    }
    app.push_str("\n\nasync def rows() -> None:\n");
    for i in 0..10 {
        app.push_str(&format!("    ns{i}.connect().execute(\"select 1\")\n"));
    }
    p.write("app.py", &app);
}

/// A namespace of the environment is read on the first lookup of a name under it, never for an
/// import alone: of three hundred packages the project imports, the ten it calls into are read,
/// and the stored result depends on their files alone.
#[test]
fn only_the_environment_namespaces_a_lookup_asks_for_are_read() {
    let p = Project::new("bounds_environment_namespaces");
    environment_packages(&p, 300);
    let mut command = common::heki_command();
    for var in [
        "VIRTUAL_ENV",
        "CONDA_PREFIX",
        "CONDA_DEFAULT_ENV",
        "_CONDA_ROOT",
    ] {
        command.env_remove(var);
    }
    command
        .args(["check", "--select", "EFF101", "--output-format", "concise"])
        .current_dir(&p.dir)
        .env_remove("HEKI_NO_CACHE");
    let (code, out, err) = common::output(&mut command);
    // Heuristic reports, which do not fail the run.
    assert_eq!(code, 0, "{out}{err}");
    let reports = out.lines().filter(|line| line.starts_with("app.py:"));
    assert_eq!(reports.count(), 10, "{out}");
    let packs = common::packs(&p.dir.join(".heki_cache"));
    assert_eq!(packs.len(), 1, "{packs:?}");
    // The pack names the entry that holds the result, with the files of the environment it read.
    let version = packs[0].parent().unwrap();
    let entries = (std::fs::read_dir(version.join("entries"))
        .unwrap()
        .flatten())
    .flat_map(|shard| std::fs::read_dir(shard.path()).unwrap().flatten());
    let stored = (entries.map(|entry| std::fs::read(entry.path()).unwrap()))
        .map(|bytes| String::from_utf8_lossy(&bytes).replace("\\\\", "/"))
        .collect::<String>();
    let read: Vec<usize> = (0..300)
        .filter(|i| stored.contains(&format!("/ns{i}/__init__.pyi")))
        .collect();
    assert_eq!(read, (0..10).collect::<Vec<_>>());
}

/// The analysis of calls into many packages of the environment grows with the calls.
#[test]
fn calls_into_many_environment_packages_cost_linear_steps() {
    check_linear(300, |n| {
        let p = Project::new(&format!("bounds_environment_calls_{n}"));
        environment_packages(&p, n.max(10));
        p
    });
}

/// A project selecting `EFF119`, whose task-scope facts run only while the rule does.
fn eff119_project(name: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nextend-select = [\"EFF119\"]\n",
    );
    p
}

/// One generator with `n` task scopes one after another and `n / 16` nests of 8, a `yield` in
/// each: one must-held dataflow with a bit per scope.
fn scoped_yields(n: usize) -> Project {
    let mut lines = vec![
        "import asyncio".to_owned(),
        String::new(),
        String::new(),
        "async def gen():".to_owned(),
    ];
    for i in 0..n {
        lines.push("    async with asyncio.timeout(1):".to_owned());
        lines.push(format!("        yield {i}"));
    }
    for _ in 0..n / 16 {
        for depth in 0..8 {
            let pad = "    ".repeat(depth + 1);
            lines.push(format!("{pad}async with asyncio.timeout(1):"));
            lines.push(format!("{pad}    yield {depth}"));
        }
    }
    let p = eff119_project(&format!("bounds_scoped_yields_{n}"));
    p.write("m.py", &(lines.join("\n") + "\n"));
    p
}

#[test]
fn scoped_yields_take_linear_steps() {
    let n = 800;
    let found = check_linear(n, scoped_yields);
    let reported = found.iter().filter(|d| d["rule_code"] == "EFF119").count();
    assert_eq!(reported, n + n / 16 * 8);
}

/// `n` project context managers, each entering the next, the last a task group, and a
/// generator yielding inside the first: the scope is joined down the chain once per manager.
fn cm_chain(n: usize) -> Project {
    let mut lines = vec![
        "import asyncio".to_owned(),
        "from contextlib import asynccontextmanager".to_owned(),
    ];
    for i in 0..n {
        let inner = if i + 1 == n {
            "asyncio.TaskGroup()".to_owned()
        } else {
            format!("cm{}()", i + 1)
        };
        lines.extend([
            String::new(),
            String::new(),
            "@asynccontextmanager".to_owned(),
            format!("async def cm{i}():"),
            format!("    async with {inner}:"),
            "        yield".to_owned(),
        ]);
    }
    lines.extend(
        [
            "",
            "",
            "async def stream():",
            "    async with cm0():",
            "        yield 1",
        ]
        .map(str::to_owned),
    );
    let p = eff119_project(&format!("bounds_cm_chain_{n}"));
    p.write("m.py", &(lines.join("\n") + "\n"));
    p
}

#[test]
fn cm_chain_takes_linear_steps() {
    let found = check_linear(800, cm_chain);
    let reports: Vec<&Value> = found
        .iter()
        .filter(|d| d["rule_code"] == "EFF119")
        .collect();
    assert_eq!(reports.len(), 1);
    // The `with` here, then at most seven managers down the chain.
    assert_eq!(reports[0]["related"].as_array().unwrap().len(), 8);
}

/// A coroutine entering a manager `n` times, through a copy of a name it rebinds on some paths
/// to the result of a `contextmanager` generator before each `with` (`if flags[i]: cm =
/// opened(i)`): the results it enters are found in one walk over the merges, not one per `with`.
fn entered_managers(n: usize) -> Project {
    let mut lines = [
        "import time",
        "from contextlib import contextmanager",
        "",
        "",
        "@contextmanager",
        "def opened(i):",
        "    time.sleep(i)",
        "    yield i",
        "",
        "",
        "async def run(flags):",
        "    cm = opened(0)",
    ]
    .map(str::to_owned)
    .to_vec();
    for i in 1..n {
        lines.extend([
            format!("    if flags[{i}]:"),
            format!("        cm = opened({i})"),
            format!("    alias{i} = cm"),
            format!("    with alias{i}:"),
            "        pass".to_owned(),
        ]);
    }
    let p = Project::new(&format!("bounds_entered_managers_{n}"));
    p.write("m.py", &(lines.join("\n") + "\n"));
    p
}

#[test]
fn managers_a_coroutine_enters_through_merges_are_found_in_one_walk() {
    let found = check_linear(400, entered_managers);
    let reports: Vec<&Value> = found
        .iter()
        .filter(|d| d["rule_code"] == "EFF101")
        .collect();
    assert_eq!(reports.len(), 1, "{found:#?}");
}

/// `n` project context managers entering each other in a ring with no task scope, and a
/// generator yielding inside one: the least fixpoint holds none, so no report.
fn cm_cycle(n: usize) -> Project {
    let mut lines = vec!["from contextlib import asynccontextmanager".to_owned()];
    for i in 0..n {
        lines.extend([
            String::new(),
            String::new(),
            "@asynccontextmanager".to_owned(),
            format!("async def cm{i}():"),
            format!("    async with cm{}():", (i + 1) % n),
            "        yield".to_owned(),
        ]);
    }
    lines.extend(
        [
            "",
            "",
            "async def stream():",
            "    async with cm0():",
            "        yield 1",
        ]
        .map(str::to_owned),
    );
    let p = eff119_project(&format!("bounds_cm_cycle_{n}"));
    p.write("m.py", &(lines.join("\n") + "\n"));
    p
}

#[test]
fn cm_cycle_ends_in_linear_steps() {
    let found = check_linear(800, cm_cycle);
    assert!(found.iter().all(|d| d["rule_code"] != "EFF119"));
}

/// `n` generators holding a task scope, each listed in a registry of one of `n / 10` modules:
/// the references handing them on are indexed once per check, not scanned per generator.
fn handed_generators(n: usize) -> Project {
    let mut gens = vec!["import asyncio".to_owned()];
    for i in 0..n {
        gens.extend([
            String::new(),
            String::new(),
            format!("async def gen{i}():"),
            "    async with asyncio.timeout(1):".to_owned(),
            "        yield 1".to_owned(),
        ]);
    }
    let p = eff119_project(&format!("bounds_handed_generators_{n}"));
    p.write("pkg/__init__.py", "")
        .write("pkg/gens.py", &(gens.join("\n") + "\n"));
    let modules = (n / 10).max(1);
    for m in 0..modules {
        let names: Vec<String> = (0..n)
            .filter(|i| i % modules == m)
            .map(|i| format!("gens.gen{i}"))
            .collect();
        p.write(
            &format!("pkg/reg{m}.py"),
            &format!(
                "from pkg import gens\n\nREGISTRY = [{}]\n",
                names.join(", ")
            ),
        );
    }
    p
}

#[test]
fn handed_generators_take_linear_steps() {
    let n = 400;
    let found = check_linear(n, handed_generators);
    let reported = found.iter().filter(|d| d["rule_code"] == "EFF119").count();
    assert_eq!(reported, n);
}

/// A module whose references passed their budget may hand any generator on: the Plain generator
/// premise of every report stays open (`handed-on`), established within the budget.
#[test]
fn a_module_past_its_reference_budget_leaves_every_generator_handed_on() {
    let lint = "extend-select = [\"EFF119\"]\n";
    let shape = |n| references_past_their_budget(n, "eff119", lint);
    let n = 400;
    let owners = ["summary::reference_sites"];
    check_past_budgets(n, &owners, shape);
    let open = |p: &Project| -> Vec<String> {
        let out = heki_json(p, &["dump-open-premises", "--select", "EFF119", "."]);
        (out["reports"].as_array().unwrap().iter())
            .map(|r| {
                let causes: Vec<&str> = (r["open_premises"].as_array().unwrap().iter())
                    .map(|o| o["cause"].as_str().unwrap())
                    .collect();
                format!("{}:{} {causes:?}", r["path"].as_str().unwrap(), r["line"])
            })
            .collect()
    };
    assert_eq!(open(&shape(n / SCALE)), ["pkg/m.py:6 []"]);
    assert_eq!(open(&shape(n)), ["pkg/m.py:6 [\"handed-on\"]"]);
}

/// `DATA102` selected on top of the default rules.
const DATA102_CONFIG: &str =
    "[project]\nname = \"t\"\n\n[tool.heki.lint]\nextend-select = [\"DATA102\"]\n";

/// The `DATA102` reports of `heki check` with [`DATA102_CONFIG`] on the module `m.py` of
/// `source(n)`, after checking that its cost grows about linearly from `source(n / SCALE)`
/// ([`check_linear`]).
fn json_reports(name: &str, n: usize, source: impl Fn(usize) -> String) -> usize {
    let found = check_linear(n, |n| {
        module_project(&format!("{name}_{n}"), DATA102_CONFIG, &source(n))
    });
    found.iter().filter(|d| d["rule_code"] == "DATA102").count()
}

/// `json_chain(n)`: four thousand functions each returning what the one below returns, the
/// last a loaded JSON value, made a set at the top: each function's data value facts come from
/// its callee's summary once.
#[test]
fn a_json_value_returned_up_thousands_of_functions_is_decided_once_each() {
    let found = json_reports("bounds_json_chain", 4_000, |n| {
        let mut lines = vec!["import json\n\n".to_owned()];
        lines.push("def f0(text):".to_owned());
        lines.push("    return json.loads(text)".to_owned());
        for i in 1..n {
            lines.extend([
                String::new(),
                String::new(),
                format!("def f{i}(text):"),
                format!("    return f{}(text)", i - 1),
            ]);
        }
        lines.extend([
            String::new(),
            String::new(),
            "def top(text):".to_owned(),
            format!("    return set(f{}(text))", n - 1),
        ]);
        lines.join("\n") + "\n"
    });
    assert_eq!(found, 1);
}

/// `json_fanout(n)`: one loaded value made a member of four hundred sets in one function: the
/// flow visits each use once and keeps one end per site.
#[test]
fn one_json_value_into_hundreds_of_sets_is_one_flow() {
    let n = 400;
    let found = json_reports("bounds_json_fanout", n, |n| {
        let mut lines = vec![
            "import json\n\n".to_owned(),
            "def fan(text):".to_owned(),
            "    v = json.loads(text)".to_owned(),
            "    out = []".to_owned(),
        ];
        lines.extend((0..n).map(|i| format!("    out.append({{v, {i}}})")));
        lines.push("    return out".to_owned());
        lines.join("\n") + "\n"
    });
    assert_eq!(found, n);
}

/// `json_cycle(n)`: a JSON value handed around a cycle of four hundred functions, one of which
/// makes a set of it: the cycle's parameter facts join within the call graph's pass limit, and
/// the caller handing the value in is reported once.
#[test]
fn a_json_value_handed_around_a_cycle_is_decided_within_the_pass_limit() {
    let found = json_reports("bounds_json_cycle", 400, |n| {
        let mut lines = vec!["import json\n\n".to_owned()];
        for i in 0..n {
            lines.extend([
                format!("def c{i}(v, k):"),
                "    if k:".to_owned(),
                format!("        return c{}(v, k - 1)", (i + 1) % n),
                if i == n - 1 {
                    "    return {v}".to_owned()
                } else {
                    "    return None".to_owned()
                },
                String::new(),
                String::new(),
            ]);
        }
        lines.extend([
            "def top(text):".to_owned(),
            "    return c0(json.loads(text), 3)".to_owned(),
        ]);
        lines.join("\n") + "\n"
    });
    assert_eq!(found, 1);
}

/// The `DATA105` reports of `heki check` with the default rules on the module `m.py` of
/// `source(n)`, after checking that its cost grows about linearly from `source(n / SCALE)`
/// ([`check_linear`]).
fn git_listing_reports(name: &str, n: usize, source: impl Fn(usize) -> String) -> usize {
    let found = check_linear(n, |n| {
        module_project(
            &format!("{name}_{n}"),
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"DATA105\"]\n",
            &source(n),
        )
    });
    found.iter().filter(|d| d["rule_code"] == "DATA105").count()
}

/// Four thousand wrappers each handing their words to the one below, the last running git with
/// them, and a caller naming `ls-files` at the top and making a path of each line: each wrapper's
/// returned command comes from its callee's summary once.
#[test]
fn a_git_command_handed_down_thousands_of_wrappers_is_decided_once_each() {
    let found = git_listing_reports("bounds_git_chain", 4_000, |n| {
        let mut lines = vec!["import subprocess\nfrom pathlib import Path\n\n".to_owned()];
        lines.push("def g0(root, *args):".to_owned());
        lines.push(
            "    return subprocess.run([\"git\", *args], cwd=root, capture_output=True, text=True).stdout"
                .to_owned(),
        );
        for i in 1..n {
            lines.extend([
                String::new(),
                String::new(),
                format!("def g{i}(root, *args):"),
                format!("    return g{}(root, *args)", i - 1),
            ]);
        }
        lines.extend([
            String::new(),
            String::new(),
            "def top(root):".to_owned(),
            format!(
                "    return [Path(line) for line in g{}(root, \"ls-files\").splitlines()]",
                n - 1
            ),
        ]);
        lines.join("\n") + "\n"
    });
    assert_eq!(found, 1);
}

/// One listing's lines made paths at four hundred places of one function, and each line handed
/// around a cycle of four hundred functions, one of which makes a path of it: the flow visits
/// each use once, the cycle's parameter facts join within the call graph's pass limit, and each
/// command is reported once, at its first use.
#[test]
fn a_git_listing_into_hundreds_of_uses_and_around_a_cycle_is_one_flow() {
    let found = git_listing_reports("bounds_git_fanout", 400, |n| {
        let mut lines = vec!["import subprocess\nfrom pathlib import Path\n\n".to_owned()];
        for i in 0..n {
            lines.extend([
                format!("def c{i}(line, k):"),
                "    if k:".to_owned(),
                format!("        return c{}(line, k - 1)", (i + 1) % n),
                if i == n - 1 {
                    "    return Path(line)".to_owned()
                } else {
                    "    return None".to_owned()
                },
                String::new(),
                String::new(),
            ]);
        }
        lines.extend([
            "def fan(root):".to_owned(),
            "    out = subprocess.check_output([\"git\", \"ls-files\"], cwd=root, text=True)"
                .to_owned(),
            "    first = out.splitlines()[0]".to_owned(),
            "    kept = [c0(first, 3)]".to_owned(),
        ]);
        lines.extend((0..n).map(|i| format!("    kept.append(Path(first + \"{i}\"))")));
        lines.extend([
            "    return kept".to_owned(),
            String::new(),
            String::new(),
            "def cycle(root):".to_owned(),
            "    out = subprocess.check_output([\"git\", \"diff\", \"--name-only\"], cwd=root, text=True)".to_owned(),
            "    return [c0(line, 3) for line in out.splitlines()]".to_owned(),
        ]);
        lines.join("\n") + "\n"
    });
    assert_eq!(found, 2);
}

/// A JSON value handed down a chain of `links` calls of a function returning its parameter, the
/// last result hashed, and as many copies of another JSON value, each with a test of its kind.
fn data_value_chains(links: usize) -> String {
    let mut out = vec![
        "import json".to_owned(),
        String::new(),
        "def ident(v):".to_owned(),
        "    return v".to_owned(),
        String::new(),
        "def chain(text):".to_owned(),
        "    v0 = json.loads(text)".to_owned(),
    ];
    out.extend((1..=links).map(|i| format!("    v{i} = ident(v{})", i - 1)));
    out.push(format!("    return {{v{links}: 1}}"));
    out.extend([
        String::new(),
        "def aliases(text):".to_owned(),
        "    c0 = json.loads(text)".to_owned(),
    ]);
    for i in 1..=links {
        out.push(format!("    c{i} = c{}", i - 1));
        out.push(format!("    tested{i} = isinstance(c{i}, bool)"));
    }
    out.push(format!("    return {{c{links}: 1}}"));
    out.join("\n") + "\n"
}

/// The results of project calls holding a JSON value are reached once per flow and end, and the
/// copies a kind test reads are resolved from one table of the function, so the chain's end is
/// reported in steps linear in its length.
#[test]
fn a_long_chain_of_data_value_calls_is_resolved_in_linear_steps() {
    let shape = |links: usize| {
        let p = Project::new(&format!("bounds_data_value_chain_{links}"));
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nextend-select = [\"DATA102\", \"DATA103\"]\n",
        )
        .write("m.py", &data_value_chains(links));
        p
    };
    let links = 2000;
    let found = check_linear(links, shape);
    let merged: Vec<u64> = (found.iter())
        .filter(|d| d["rule_code"] == "DATA102")
        .map(|d| d["line"].as_u64().unwrap())
        .collect();
    assert_eq!(merged, [8 + links as u64], "{found:?}");
}

/// A class whose `__init__` stores `n` attributes and whose class method makes an instance with
/// `cls.__new__(cls)`, hands it through `n` copies and stores the `n` attributes: the forward
/// walk of the construction site follows each copy once. Beside it, sites whose object reaches
/// a branch, a phi, a call and another object, and stores through `self` in other methods,
/// through a receiver of the class, under names heki cannot read, and through an untyped
/// receiver (`stores::record_construction_facts`).
fn construction_sites(n: usize) -> Project {
    let mut lines = vec![
        "class Box:".to_owned(),
        "    def __init__(self):".to_owned(),
    ];
    lines.extend((0..n).map(|i| format!("        self.a{i} = {i}")));
    lines.extend(
        [
            "        for name in (\"p\", \"q\"):",
            "            setattr(self, name, 0)",
            "",
            "    def later(self, other: \"Box\", name: str) -> None:",
            "        self.b = 1",
            "        other.c = 1",
            "        setattr(self, name, 1)",
            "",
            "    def __setstate__(self, state):",
            "        self.d = state",
            "",
            "    @classmethod",
            "    def make(cls):",
            "        box = cls.__new__(cls)",
            "        copy0 = box",
        ]
        .map(str::to_owned),
    );
    lines.extend((1..n).map(|i| format!("        copy{i} = copy{}", i - 1)));
    lines.extend((0..n).map(|i| format!("        copy{}.a{i} = {i}", n - 1)));
    lines.extend(
        [
            &format!("        return copy{}", n - 1) as &str,
            "",
            "    @classmethod",
            "    def branched(cls):",
            "        box = cls.__new__(cls)",
            "        if box:",
            "            return None",
            "        return box",
            "",
            "    @classmethod",
            "    def joined(cls, flag):",
            "        box = cls.__new__(cls)",
            "        if flag:",
            "            box = None",
            "        return box",
            "",
            "    @classmethod",
            "    def handed(cls):",
            "        box = cls.__new__(cls)",
            "        box.me = box",
            "        print(box)",
            "        return box",
            "",
            "",
            "def untyped(obj):",
            "    obj.e = 1",
            "",
            "",
            "def plain():",
            "    return object.__new__(Box)",
        ]
        .map(str::to_owned),
    );
    let p = Project::new(&format!("bounds_construction_sites_{n}"));
    p.write("pyproject.toml", "[project]\nname = \"t\"\n");
    p.write("m.py", &(lines.join("\n") + "\n"));
    p
}

#[test]
fn construction_sites_walk_in_linear_steps() {
    check_linear(800, construction_sites);
}

/// What a function may raise keeps at most four ways per class and kind of origin (a `raise`, a
/// call given a value that is no constant, a call given only constants), the shortest of each
/// origin, and says it left ways out, in its callers too; a call cycle ends with every member
/// raising what the cycle raises (`heki_effect::raises`).
#[test]
fn raises_keep_four_ways_and_cycles_end() {
    let p = Project::new("bounds_raises");
    let mut many = String::from("def many(n: int) -> None:\n");
    for i in 0..5 {
        many.push_str(&format!(
            "    if n == {i}:\n        raise ValueError(\"{i}\")\n"
        ));
    }
    many.push_str("\n\ndef calls_many() -> None:\n    many(1)\n");
    many.push_str("\n\ndef mixed(xs: list[str]) -> None:\n");
    // The calls of constants come first: the way kept of a kind is the first by place.
    let first_constant_call = many.lines().count() + 1;
    for i in 0..5 {
        many.push_str(&format!("    open(\"c{i}\")\n"));
    }
    for i in 0..5 {
        many.push_str(&format!("    open(xs[{i}])\n"));
    }
    for i in 0..5 {
        many.push_str(&format!(
            "    if xs[{i}]:\n        raise FileNotFoundError(\"{i}\")\n"
        ));
    }
    many.push_str("\n\ndef calls_mixed(xs: list[str]) -> None:\n    mixed(xs)\n");
    many.push_str("\n\ndef ping(n: int) -> int:\n    if n < 0:\n        raise KeyError(n)\n    return pong(n - 1)\n");
    many.push_str("\n\ndef pong(n: int) -> int:\n    if n > 100:\n        raise IndexError(n)\n    return ping(n + 1)\n");
    many.push_str("\n\ndef leaf() -> None:\n    raise LookupError(\"x\")\n\n\ndef mid() -> None:\n    leaf()\n\n\ndef both() -> None:\n    mid()\n    leaf()\n");
    p.write("pkg/__init__.py", "").write("pkg/m.py", &many);
    let inspect = |symbol: &str| {
        let (code, out, err) = p.heki(&["inspect", symbol, "--output-format", "json"]);
        assert_eq!(code, 0, "{err}");
        serde_json::from_str::<Value>(&out).unwrap()["raises"].clone()
    };
    for symbol in ["pkg.m.many", "pkg.m.calls_many"] {
        let r = inspect(symbol);
        let class = &r["classes"][0];
        assert_eq!(class["class"], json!("builtins.ValueError"), "{symbol}");
        assert_eq!(class["ways"].as_array().unwrap().len(), 4, "{symbol}");
        assert_eq!(class["more"], json!(true), "{symbol}");
    }
    for symbol in ["pkg.m.mixed", "pkg.m.calls_mixed"] {
        let r = inspect(symbol);
        let class = (r["classes"].as_array().unwrap().iter())
            .find(|c| c["class"] == json!("builtins.FileNotFoundError"))
            .unwrap();
        let kept = |origin: &str, lines: std::ops::Range<usize>| {
            (class["ways"].as_array().unwrap().iter())
                .filter(|w| w["origin"] == json!(origin))
                .filter(|w| lines.contains(&(w["at"]["line"].as_u64().unwrap() as usize)))
                .count()
        };
        // Five of each: the calls of constants, the calls given a value, the project's raises.
        let given = first_constant_call + 5;
        assert_eq!(kept("call", first_constant_call..given), 4, "{symbol}");
        assert_eq!(kept("call", given..given + 5), 4, "{symbol}");
        assert_eq!(kept("raise", 0..usize::MAX), 4, "{symbol}");
        assert_eq!(class["ways"].as_array().unwrap().len(), 12, "{symbol}");
        assert_eq!(class["more"], json!(true), "{symbol}");
    }
    for symbol in ["pkg.m.ping", "pkg.m.pong"] {
        let r = inspect(symbol);
        let classes: Vec<&str> = (r["classes"].as_array().unwrap().iter())
            .map(|c| c["class"].as_str().unwrap())
            .collect();
        assert_eq!(
            classes,
            ["builtins.IndexError", "builtins.KeyError"],
            "{symbol}"
        );
        assert_eq!(r["open"], json!(false), "{symbol}");
    }
    let both = inspect("pkg.m.both");
    assert_eq!(both["classes"][0]["ways"].as_array().unwrap().len(), 1);
    assert_eq!(
        both["classes"][0]["ways"][0]["chain"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

/// Calls under one `try`: what its clauses do is built once for its handler, and which clauses
/// raise again is decided in one sweep, whatever number of calls the handler guards
/// (`heki_effect::raises`).
fn calls_under_one_handler(n: usize) -> Project {
    let mut src = String::from(
        "def leaf(n: int) -> None:\n    raise ValueError(n)\n\n\ndef f0(n: int) -> None:\n    try:\n",
    );
    for i in 0..n {
        src.push_str(&format!("        if n == {i}:\n            leaf({i})\n"));
    }
    src.push_str("    except ValueError:\n        print(n)\n");
    let p = Project::new(&format!("bounds_calls_under_one_handler_{n}"));
    p.write("pyproject.toml", "[project]\nname = \"t\"\n");
    p.write("m.py", &src);
    p
}

#[test]
fn calls_under_one_handler_take_linear_steps() {
    let f0 = past_budgets(4_000, &[], calls_under_one_handler, |p| {
        inspect_counted(p, "m.f0")
    });
    assert_eq!(f0["raises"]["classes"], json!([]), "{f0}");
}

/// The tests that leave an integer at 0 or more (`FnIndex::sign_tests`) are read once for the
/// function, each test once for each outcome, on one budget: hundreds of tests each the `not` of
/// a name bound to a chain of thousands of `not`s take a step per link each. Past the budget no
/// test counts, so the `if c0:` above the loop no longer makes `n` 0 or more, the slice stop
/// `min(n, 3)` may count from the end, and the loop stays data-sized (a heuristic report). One test per 12.5 links
/// spends the budget at both sizes (from 80 tests over 1,000 links): fewer tests leave the small
/// shape decided, and a chain this long with as many tests as links is past the units the IR
/// lowers a function in.
#[test]
fn hundreds_of_tests_through_a_chain_of_nots_stay_within_the_budget() {
    let shape = |k: usize| {
        let mut body = String::from("    c0 = n > 0\n");
        for i in 1..=k {
            body.push_str(&format!("    c{i} = not c{}\n", i - 1));
        }
        for j in 0..k * 2 / 25 {
            body.push_str(&format!(
                "    d{j} = not c{k}\n    if d{j}:\n        conn.commit()\n"
            ));
        }
        let p = Project::new(&format!("bounds_sign_tests_{k}"));
        p.write(
            "m.py",
            &format!(
                "import sqlite3\n\n\ndef capped(conn: sqlite3.Connection, rows, n):\n{body}    if c0:\n        for r in rows[:min(n, 3)]:\n            conn.execute(\"SELECT ?\", (r,))\n"
            ),
        );
        p
    };
    let owner = "heki_ir::facts::FnIndex::implies_non_negative";
    let found = check_past_budgets(8_000, &[owner], shape);
    let codes: Vec<&str> = (found.iter()).map(common::tiered_code).collect();
    assert!(codes.contains(&"EFF103 [heuristic]"), "{codes:?}");
}

/// Many first calls of one function in a `try` body, as many second calls of it over another
/// input in the clause, and as many redos over another input (`EFF124`): each second call is
/// tried against at most eight first calls, so the steps grow with the function.
#[test]
fn retry_attempts_take_steps_linear_in_the_function() {
    let shape = |n: usize| {
        let mut lines: Vec<String> = [
            "class Bad(Exception):",
            "    pass",
            "",
            "",
            "def parse(xs, strict=True):",
            "    print(xs)",
            "    if strict:",
            "        raise Bad",
            "    return xs",
            "",
            "",
            "def load(xs, ys):",
            "    try:",
        ]
        .iter()
        .map(|l| (*l).to_owned())
        .collect();
        lines.extend((0..n).map(|_| "        parse(ys)".to_owned()));
        lines.push("    except Bad:".to_owned());
        lines.extend((0..n).map(|_| "        parse(xs, strict=False)".to_owned()));
        lines.push("        parse(ys, strict=False)".to_owned());
        lines.extend(["    r = parse(xs)".to_owned(), "    if not r:".to_owned()]);
        lines.extend((0..n).map(|_| "        r = parse(ys)".to_owned()));
        let p = Project::new(&format!("bounds_retry_attempts_{n}"));
        p.write("m.py", &(lines.join("\n") + "\n"));
        p
    };
    let diags = past_budgets(2_000, &[], shape, eff124_counted);
    let lines: Vec<&Value> = diags.iter().map(|d| &d["line"]).collect();
    assert_eq!(lines, [&json!(13 + 2_000 + 2_000 + 2)], "{diags:#?}");
}

/// A thousand `try` statements in a method, each storing `self.rows` in its body and passing
/// it to `parse` there and in its clause, and a last one passing the method's argument
/// (`EFF124`): whether a store of the attribute may run between two reads is one walk from the
/// first read, which visits each block at most twice however many stores there are. The walks
/// share a budget of their own: past it two reads of the attribute share no object and give no
/// report, the first retries are still decided, and the rest of the rule goes on.
#[test]
fn attribute_stores_between_retries_take_bounded_steps() {
    let shape = |n: usize| {
        let mut src = "class Bad(Exception):\n    pass\n\n\ndef parse(xs, strict=True):\n    xs.append(1)\n    if strict:\n        raise Bad\n    return xs\n\n\nclass Loader:\n    def load(self, xs):\n".to_owned();
        for _ in 0..n {
            src.push_str("        try:\n            self.rows = xs\n            parse(self.rows)\n        except Bad:\n            parse(self.rows, strict=False)\n");
        }
        src.push_str("        try:\n            parse(xs)\n        except Bad:\n            parse(xs, strict=False)\n");
        let p = Project::new(&format!("bounds_retry_attribute_stores_{n}"));
        p.write("m.py", &src);
        p
    };
    let owners = ["attempts::attr_stored_between"];
    let diags = past_budgets(1_000, &owners, shape, eff124_counted);
    let lines: Vec<&Value> = diags.iter().map(|d| &d["line"]).collect();
    assert!(lines.contains(&&json!(18)), "{diags:#?}");
    assert_eq!(
        lines.last(),
        Some(&&json!(13 + 5 * 1_000 + 4)),
        "{diags:#?}"
    );
}

/// Thousands of handler retries, each running `parse` again only after another class than the
/// one it raises, then one after its class (`EFF124`): whether a clause runs the call again for
/// a class is one walk through the clause body, so the steps grow with the function and the
/// last retry is reported.
#[test]
fn retries_checking_the_class_take_steps_linear_in_the_function() {
    let shape = |n: usize| {
        let retry = |class: &str| {
            format!(
                "    try:\n        parse(xs)\n    except Exception as error:\n        if not isinstance(error, {class}):\n            raise\n        parse(xs, strict=False)\n"
            )
        };
        let mut src =
            format!("{RETRIED_PARSE}class Other(Exception):\n    pass\n\n\ndef load(xs):\n");
        for _ in 0..n {
            src.push_str(&retry("Other"));
        }
        src.push_str(&retry("Bad"));
        let p = Project::new(&format!("bounds_retry_by_class_{n}"));
        p.write("m.py", &src);
        p
    };
    let diags = past_budgets(1_000, &[], shape, eff124_counted);
    let lines: Vec<&Value> = diags.iter().map(|d| &d["line"]).collect();
    assert_eq!(lines, [&json!(16 + 6 * 1_000 + 6)], "{diags:#?}");
}

/// `heki check --select EFF124` of `p`, with the steps of its walks.
fn eff124_counted(p: &Project) -> (Vec<Value>, StepsByOwner) {
    let path = p.dir.join(".walk-steps.json");
    let args = [
        "check",
        "--select",
        "EFF124",
        "--output-format",
        "json",
        "--walk-steps",
        path.to_str().unwrap(),
        ".",
    ];
    let out = run(p, &args, &[0, 1]);
    let diags: Vec<Value> = serde_json::from_slice(&out).unwrap();
    (diags, walk_steps(&path))
}

/// A `with` holding a file open, a thousand tests of `sys.platform` against other names, each
/// joined to a read by `and`, then a deletion of the file (`EFF125`): the sweep of the blocks a
/// run on Windows reaches takes each block once, and the value each `and` merges from the edges
/// into it, so its steps grow with the function. The deletion is reported.
#[test]
fn platform_tests_before_a_change_take_linear_steps() {
    let shape = |n: usize| {
        let mut src = String::from(
            "import os\nimport sys\n\n\ndef clean(path):\n    with open(path) as handle:\n        handle.read()\n",
        );
        for i in 0..n {
            src.push_str(&format!(
                "        if sys.platform == \"p{i}\" and handle.read():\n            handle.read()\n"
            ));
        }
        src.push_str("        os.remove(path)\n");
        let p = Project::new(&format!("bounds_path_held_platform_{n}"));
        p.write("m.py", &src);
        p
    };
    let n = 1_000;
    let diags = past_budgets(n, &[], shape, |p| counted_for(p, "EFF125"));
    let lines: Vec<&Value> = diags.iter().map(|d| &d["line"]).collect();
    assert_eq!(lines, [&json!(8 + 2 * n)], "{diags:#?}");
}

/// A `with` holding a file open, six hundred loops each testing two conditions joined by `and`,
/// then a deletion of the file (`EFF125`): each loop leaves phis merging the path only with each
/// other, which the IR builder replaces in one fixpoint over the phis, so its steps grow with the
/// function (a thousand loops make it larger than heki analyzes). The deletion is reported.
#[test]
fn loops_joining_tests_before_a_change_take_linear_steps() {
    let shape = |n: usize| {
        let mut src = String::from(
            "import os\n\n\ndef drain(path, attempts):\n    with open(path) as handle:\n",
        );
        for _ in 0..n {
            src.push_str(
                "        while attempts > 0 and handle.read():\n            attempts -= 1\n",
            );
        }
        src.push_str("        os.remove(path)\n");
        let p = Project::new(&format!("bounds_path_held_loops_{n}"));
        p.write("m.py", &src);
        p
    };
    let n = 600;
    let diags = past_budgets(n, &[], shape, |p| counted_for(p, "EFF125"));
    let lines: Vec<&Value> = diags.iter().map(|d| &d["line"]).collect();
    assert_eq!(lines, [&json!(6 + 2 * n)], "{diags:#?}");
}

/// A helper testing a thousand platforms by name, each before a call, then returning a test of
/// `sys.platform`, called by a function deleting a file it holds open behind the call and again
/// after it (`EFF125`): what the helper returns on Windows is decided in one sweep of its blocks,
/// so its steps grow with the helper. Only the deletion after the call is reported.
#[test]
fn a_helper_testing_many_platforms_takes_linear_steps() {
    let shape = |n: usize| {
        let mut src = String::from("import os\nimport sys\n\n\ndef posix():\n");
        for i in 0..n {
            src.push_str(&format!(
                "    if sys.platform == \"p{i}\":\n        print({i})\n"
            ));
        }
        src.push_str(
            "    return sys.platform != \"win32\"\n\n\ndef clean(path):\n    with open(path) as handle:\n        handle.read()\n        if posix():\n            os.remove(path)\n        os.unlink(path)\n",
        );
        let p = Project::new(&format!("bounds_path_held_helper_{n}"));
        p.write("m.py", &src);
        p
    };
    let n = 1_000;
    let diags = past_budgets(n, &[], shape, |p| counted_for(p, "EFF125"));
    let lines: Vec<&Value> = diags.iter().map(|d| &d["line"]).collect();
    assert_eq!(lines, [&json!(14 + 2 * n)], "{diags:#?}");
}

/// A chain of thousands of helpers, each deleting a file of its own below the directory it is
/// given and then calling the next, under a function holding the first file open (`EFF125`):
/// each helper keeps a bounded number of the paths changed below it, so the facts grow with the
/// chain. The call into the chain is reported.
#[test]
fn a_chain_of_cleanup_helpers_keeps_bounded_path_facts() {
    let shape = |n: usize| {
        let mut src = String::from(
            "import os\n\n\ndef hold(root):\n    with open(os.path.join(root, \"0.tmp\")) as handle:\n        handle.read()\n        clean0(root)\n",
        );
        for i in 0..n {
            src.push_str(&format!(
                "\n\ndef clean{i}(root):\n    os.unlink(os.path.join(root, \"{i}.tmp\"))\n"
            ));
            if i + 1 < n {
                src.push_str(&format!("    clean{}(root)\n", i + 1));
            }
        }
        let p = Project::new(&format!("bounds_path_held_chain_{n}"));
        p.write("m.py", &src);
        p
    };
    let diags = past_budgets(2_000, &[], shape, |p| counted_for(p, "EFF125"));
    let lines: Vec<&Value> = diags.iter().map(|d| &d["line"]).collect();
    assert_eq!(lines, [&json!(7)], "{diags:#?}");
}

/// `heki check --select <code>` of `p`, with the steps of its walks.
fn counted_for(p: &Project, code: &str) -> (Vec<Value>, StepsByOwner) {
    let path = p.dir.join(".walk-steps.json");
    let args = [
        "check",
        "--select",
        code,
        "--output-format",
        "json",
        "--walk-steps",
        path.to_str().unwrap(),
        ".",
    ];
    let out = run(p, &args, &[0, 1]);
    let diags: Vec<Value> = serde_json::from_slice(&out).unwrap();
    (diags, walk_steps(&path))
}

/// The head of a module whose `parse` prints and then may raise `Bad` (`EFF124`).
const RETRIED_PARSE: &str = "class Bad(Exception):
    pass


def parse(xs, strict=True):
    print(xs)
    if strict:
        raise Bad
    return xs


";

/// A handler retry, then thousands of redos one after another (`EFF124`): whether a test of a
/// first result selects its redo is one walk back from the second call, which stops at the
/// first, so it never visits the redos after it. The handler retry and every redo are reported.
#[test]
fn consecutive_redos_take_steps_linear_in_the_function() {
    let shape = |n: usize| {
        let mut src = format!(
            "{RETRIED_PARSE}def load(xs):\n    try:\n        parse(xs)\n    except Bad:\n        parse(xs, strict=False)\n"
        );
        for i in 0..n {
            src.push_str(&format!(
                "    r{i} = parse(xs)\n    if not r{i}:\n        r{i} = parse(xs)\n"
            ));
        }
        let p = Project::new(&format!("bounds_retry_redos_{n}"));
        p.write("m.py", &src);
        p
    };
    let n = 2_000;
    let diags = past_budgets(n, &[], shape, eff124_counted);
    let lines: Vec<&Value> = diags.iter().map(|d| &d["line"]).collect();
    let expected: Vec<Value> = std::iter::once(json!(16))
        .chain((0..n).map(|i| json!(19 + 3 * i)))
        .collect();
    assert_eq!(lines, expected.iter().collect::<Vec<_>>(), "{diags:#?}");
}

/// A chain of thousands of copies of the input before a handler retry (`EFF124`): each value's
/// copy is resolved once, so the steps grow with the chain.
#[test]
fn a_long_copy_chain_before_a_retry_takes_linear_steps() {
    let shape = |n: usize| {
        let mut src = format!("{RETRIED_PARSE}def load(xs):\n    x0 = xs\n");
        for i in 1..n {
            src.push_str(&format!("    x{i} = x{}\n", i - 1));
        }
        src.push_str(&format!(
            "    try:\n        return parse(xs)\n    except Bad:\n        return parse(x{}, strict=False)\n",
            n - 1
        ));
        let p = Project::new(&format!("bounds_retry_copies_{n}"));
        p.write("m.py", &src);
        p
    };
    let diags = past_budgets(4_000, &[], shape, eff124_counted);
    let lines: Vec<&Value> = diags.iter().map(|d| &d["line"]).collect();
    assert_eq!(lines, [&json!(12 + 4_000 + 4)], "{diags:#?}");
}

/// Thousands of separate `try` statements, each calling `parse` in its body and nothing in its
/// clause (`EFF124`): each clause looks only at the calls inside it, so the steps grow with the
/// statements.
#[test]
fn many_separate_tries_take_linear_steps() {
    let shape = |n: usize| {
        let mut src = format!("{RETRIED_PARSE}def load(xs):\n");
        for _ in 0..n {
            src.push_str("    try:\n        parse(xs)\n    except Bad:\n        pass\n");
        }
        let p = Project::new(&format!("bounds_retry_tries_{n}"));
        p.write("m.py", &src);
        p
    };
    let diags = past_budgets(4_000, &[], shape, eff124_counted);
    assert_eq!(diags, Vec::<Value>::new());
}

/// A chain of 200 nested packages under `d`, every one an entry package through the glob
/// `d.*`, and `importers` modules outside it, each importing the module at the bottom.
fn entry_package_chain(importers: usize) -> Project {
    let p = Project::new(&format!("bounds_entry_chain_{importers}"));
    let mut path = "d".to_owned();
    p.write("d/__init__.py", "");
    for level in 0..200 {
        path = format!("{path}/p{level}");
        p.write(&format!("{path}/__init__.py"), "");
    }
    p.write(&format!("{path}/deep.py"), "");
    let deep = format!("{}.deep", path.replace('/', "."));
    p.write("u/__init__.py", "");
    for i in 0..importers {
        p.write(&format!("u/m{i}.py"), &format!("import {deep}\n"));
    }
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[[tool.heki.import-boundaries]]\nname = \"entry\"\nentry-packages = [\"d.*\"]\n",
    );
    p
}

/// `entry-packages` judges an import by the packages above the imported module: one pass over
/// its name per entry, with no walk. Every importer gets one report naming the outermost
/// package.
#[test]
fn entry_packages_judge_a_deep_chain_of_packages_per_import() {
    let importers = 2_000;
    let diags = check_past_budgets(importers, &[], entry_package_chain);
    let reports: Vec<&Value> = (diags.iter())
        .filter(|d| d["rule_code"] == "IMP201")
        .collect();
    assert_eq!(reports.len(), importers);
    let message = reports[0]["message"].as_str().unwrap();
    assert!(message.contains(", inside `d`, "), "{message}");
}

/// A hub module and `leaves` modules importing it, calling its blocking function.
fn hub_and_leaves(leaves: usize) -> Project {
    let p = Project::new("restore_bound");
    p.write("pkg/__init__.py", "").write(
        "pkg/hub.py",
        "import time\n\n\ndef wait() -> None:\n    time.sleep(1)\n\n\ndef quick() -> int:\n    return 1\n",
    );
    for i in 0..leaves {
        p.write(
            &format!("pkg/leaf_{i}.py"),
            &format!("from pkg.hub import quick, wait\n\n\nasync def run_{i}() -> int:\n    wait()\n    return quick()\n"),
        );
    }
    p
}

/// `heki check` in the project with the cache in `cache`: what it prints, and the way it took
/// (`HEKI_CACHE_TRACE`). It must print what a run with no cache prints.
fn check_restoring(p: &Project, cache: &Path) -> ((i32, String, String), String) {
    let args = ["check", "--output-format", "json", "."];
    let (code, out, err) = common::output(
        common::heki_command()
            .args(args)
            .current_dir(&p.dir)
            .env_remove("HEKI_NO_CACHE")
            .env("HEKI_CACHE_DIR", cache)
            .env("HEKI_CACHE_TRACE", "1"),
    );
    let (way, err): (Vec<&str>, Vec<&str>) =
        (err.split_inclusive('\n')).partition(|l| l.starts_with("heki cache: "));
    let found = (code, out, err.concat());
    let cold = common::output(common::heki_command().args(args).current_dir(&p.dir));
    assert_eq!(found, cold);
    (found, way.concat().trim_end().to_owned())
}

/// A run restoring the kept analysis analyzes again the files a change reaches, up to a quarter
/// of the project (at least 32 files), and the whole project past that: an edit of a hub every
/// module reads costs one analysis of the project, not one per reached file on top of the
/// restore. An edit of one leaf restores the rest.
#[test]
fn a_restored_run_analyzes_the_whole_project_past_its_share_of_files() {
    let leaves = 256;
    let p = hub_and_leaves(leaves);
    let cache = p.dir.join("cache");
    let ((code, out, _), way) = check_restoring(&p, &cache);
    assert_eq!(way, "heki cache: cold (no run with these settings)");
    let reports: Vec<Value> = serde_json::from_str(&out).unwrap();
    assert_eq!(code, 1, "{out}");
    assert!(reports.iter().all(|d| d["rule_code"] == "EFF101"), "{out}");

    p.write(
        "pkg/leaf_7.py",
        "from pkg.hub import quick, wait\n\n\nasync def run_7() -> int:\n    return quick()\n",
    );
    let (_, way) = check_restoring(&p, &cache);
    assert!(way.starts_with("heki cache: warm ("), "{way}");

    p.write(
        "pkg/hub.py",
        "import time\n\n\ndef wait() -> None:\n    time.sleep(1)\n\n\ndef quick() -> str:\n    return \"1\"\n",
    );
    let (_, way) = check_restoring(&p, &cache);
    assert_eq!(way, "heki cache: cold (the change reaches too many files)");
    let (_, way) = check_restoring(&p, &cache);
    assert_eq!(way, "heki cache: hit");
}

/// The inline suppression comments of a file are judged in one sweep over its functions, and
/// the definitions a range reaches once per allow table: in a module of 5,000 functions, each
/// below a module-level range and holding a linter comment, the table adds a fraction of the
/// time of the run without it, where judging each comment against every function multiplied it
/// by seven. No walk counts the sweep: each side is the least time of three runs. The module
/// stays well inside the lowering budget of a module body, past which its later functions would
/// be left out.
#[test]
fn inline_suppression_scopes_take_linear_time() {
    const TABLE: &str = "\n[tool.heki.lint.inline-suppressions]\ndeny = [\"linters\"]\n\n[[tool.heki.lint.inline-suppressions.allow]]\nscopes = [\"m.<module>\"]\ntools = [\"ruff\"]\n";
    let timed = |name: &str, table: &str| {
        let mut source = String::new();
        for i in 0..5_000 {
            source.push_str(&format!(
                "# ruff: disable[E501]\n\n\ndef f{i}():\n    return {i}  # noqa: E501\n\n\n"
            ));
        }
        let p = Project::new(name);
        p.write(
            "pyproject.toml",
            &format!("[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = []\n{table}"),
        )
        .write("m.py", &source);
        let ((_, stdout, _), took) =
            common::timed(|| p.heki(&["check", "--output-format", "json"]));
        let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
        (diags.len(), took)
    };
    let (_, without) = common::least_time(|| timed("bounds_inline_scopes_without", ""));
    let limit = without * 3 + std::time::Duration::from_secs(1);
    let (reports, with) =
        common::least_time_below(limit, || timed("bounds_inline_scopes_with", TABLE));
    // Each range reaches the function below it, which `<module>` does not hold, and each
    // `# noqa` is denied.
    assert_eq!(reports, 10_000);
    assert!(with < limit, "{without:?} {with:?}");
    // A pylint range in a block of the module body ends with the block: one sweep pairs the
    // ranges with the blocks, and no range reaches the function below its block.
    const PYLINT: &str = "\n[tool.heki.lint.inline-suppressions]\ndeny = [\"pylint\"]\n\n[[tool.heki.lint.inline-suppressions.allow]]\nscopes = [\"m.<module>\"]\ntools = [\"pylint\"]\n";
    let in_blocks = |name: &str, table: &str| {
        let mut source = String::new();
        for i in 0..5_000 {
            source.push_str(&format!(
                "if {i}:\n    # pylint: disable=import-error\n    import os\n\n\ndef f{i}():\n    return {i}\n\n\n"
            ));
        }
        let p = Project::new(name);
        p.write(
            "pyproject.toml",
            &format!("[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = []\n{table}"),
        )
        .write("m.py", &source);
        let ((_, stdout, _), took) =
            common::timed(|| p.heki(&["check", "--output-format", "json"]));
        let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
        (diags.len(), took)
    };
    let (_, without) = common::least_time(|| in_blocks("bounds_inline_blocks_without", ""));
    let limit = without * 3 + std::time::Duration::from_secs(1);
    let (reports, with) =
        common::least_time_below(limit, || in_blocks("bounds_inline_blocks_with", PYLINT));
    assert_eq!(reports, 0);
    assert!(with < limit, "{without:?} {with:?}");
}

/// All pops of the loop item share one body scan. A constant key
/// bypasses the scan and leaves the cached property stale.
#[test]
fn removals_of_one_loop_share_its_scan() {
    const POPS: usize = 5_000;
    let shape = |n, key: &str| {
        let pops = format!("            self.__dict__.pop({key}, None)\n").repeat(n);
        module_project(
            &format!("bounds_loop_removals_{n}"),
            MUT101_CONFIG,
            &format!(
                r#"from functools import cached_property

class M:
    def __init__(self):
        self.state = 0

    @cached_property
    def running(self):
        return self.state == 1

    def set_state(self, s):
        self.state = s
        for attr in ("running",):
{pops}

def poll(m: M):
    return m.running
"#
            ),
        )
    };
    let owner = ("cache_flow::LoopRemovals::body_effect".to_owned(), None);
    let count = |p: &Project| {
        let (reports, steps) = check_counted_with(p, &["--select", "MUT101"]);
        assert!(reports.is_empty(), "{reports:?}");
        (steps[&owner].taken, steps)
    };
    // The scan visits at least one instruction per pop, above the growth check's threshold.
    let visits = past_budgets(POPS, &[], |n| shape(n, "attr"), count);
    assert!(visits >= POPS as u64, "{visits} visits for {POPS} pops");

    let (reports, steps) = check_counted_with(&shape(POPS, "\"other\""), &["--select", "MUT101"]);
    assert_eq!(reports.len(), 1, "{reports:?}");
    assert_eq!(reports[0]["rule_code"], "MUT101");
    assert_eq!(reports[0]["qualname"], "M.set_state");
    assert!(steps.get(&owner).is_none_or(|s| s.taken == 0));
}

/// Reads of a cached property in one method, each right after a removal of its entry on a
/// branch of its own, beside a `self` call and a read of a plain attribute of another name: the
/// method's facts are read once for all of its reads of the property, not once per read or per
/// name over every block, and its call sites once for all of its calls.
#[test]
fn reads_after_removals_share_the_methods_facts() {
    const READS: usize = 2_000;
    let shape = |n| {
        let reads = (0..n)
            .map(|i| {
                format!(
                    "        if flags[{i}]:\n            self.helper()\n            self.__dict__.pop(\"config\", None)\n            total += len(self.config) + self.field_{i}\n"
                )
            })
            .collect::<String>();
        module_project(
            &format!("bounds_reads_after_removals_{n}"),
            MUT111_CONFIG,
            &format!(
                r#"from functools import cached_property

class Settings:
    def __init__(self, path):
        self.path = path

    @cached_property
    def config(self):
        return "loaded:" + self.path

    def set_path(self, path):
        self.path = path

    def helper(self):
        return None

    def reload(self, flags):
        total = 0
{reads}        return total
"#
            ),
        )
    };
    let reports = past_budgets(READS, &[], shape, |p| {
        check_counted_with(p, &["--select", "MUT101,MUT111"])
    });
    let found: Vec<(&str, &str)> = (reports.iter())
        .map(|d| {
            (
                d["rule_code"].as_str().unwrap(),
                d["qualname"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(found, vec![("MUT101", "Settings.set_path")], "{reports:?}");
}

/// A private helper that writes a cached property's input, called many times in a row by its
/// one caller after the caller removed the entry and read the property again: the calls that
/// hold the value computed again are found in one pass over the caller's block, and the
/// caller's facts are read once for all of its calls.
#[test]
fn calls_holding_a_computed_value_are_found_in_one_pass() {
    const CALLS: usize = 2_000;
    let shape = |n| {
        let calls = "        self._set(path)\n".repeat(n);
        module_project(
            &format!("bounds_calls_holding_computed_{n}"),
            MUT111_CONFIG,
            &format!(
                r#"from functools import cached_property

class Settings:
    def __init__(self, path):
        self.path = path

    @cached_property
    def config(self):
        return "loaded:" + self.path

    def _set(self, path):
        self.path = path

    def reload(self, path):
        self.__dict__.pop("config", None)
        first = self.config
{calls}        return first
"#
            ),
        )
    };
    let reports = past_budgets(CALLS, &[], shape, |p| {
        check_counted_with(p, &["--select", "MUT101,MUT111"])
    });
    let found: Vec<(&str, &str)> = (reports.iter())
        .map(|d| {
            (
                d["rule_code"].as_str().unwrap(),
                d["qualname"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(found, vec![("MUT101", "Settings._set")], "{reports:?}");
}

/// Writes of a cached property's input, each after a removal in a `try` of its own whose body
/// first converts a value: the exception edges of every `try` carry what the entry holds at the
/// points that may raise, one per run of them, so the method's facts grow with its `try`
/// statements.
#[test]
fn removals_in_trys_carry_one_point_per_run_to_their_handlers() {
    const TRYS: usize = 1_000;
    let shape = |n| {
        let trys = (0..n)
            .map(|i| {
                format!(
                    "        try:\n            depth = int(values[{i}]) + 1\n            del self.config\n        except (AttributeError, ValueError):\n            depth = 0\n        self.path = str(depth)\n"
                )
            })
            .collect::<String>();
        module_project(
            &format!("bounds_removals_in_trys_{n}"),
            MUT111_CONFIG,
            &format!(
                r#"from functools import cached_property

class Settings:
    def __init__(self, path):
        self.path = path

    @cached_property
    def config(self):
        return "loaded:" + self.path

    def reload(self, values):
{trys}        return depth
"#
            ),
        )
    };
    let reports = past_budgets(TRYS, &[], shape, |p| {
        check_counted_with(p, &["--select", "MUT101,MUT111"])
    });
    let found: Vec<(&str, &str)> = (reports.iter())
        .map(|d| {
            (
                d["rule_code"].as_str().unwrap(),
                d["qualname"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(found, vec![("MUT101", "Settings.reload")], "{reports:?}");
}

/// A thousand writes in one `try`, each converting a value first, before a removal: the
/// conversions are points that may raise, each after a write, and keeping the first of each run
/// takes one pass over the block.
#[test]
fn writes_in_one_try_keep_their_raise_points_in_one_pass() {
    const WRITES: usize = 1_000;
    let shape = |n| {
        let writes = (0..n)
            .map(|i| format!("            self.a{i} = int(values[{i}])\n"))
            .collect::<String>();
        module_project(
            &format!("bounds_writes_in_one_try_{n}"),
            MUT111_CONFIG,
            &format!(
                r#"from functools import cached_property

class Settings:
    def __init__(self, path):
        self.path = path

    @cached_property
    def config(self):
        return "loaded:" + self.path

    def reload(self, values):
        try:
{writes}            del self.config
        except (AttributeError, ValueError):
            pass
        self.path = "reloaded"
"#
            ),
        )
    };
    let reports = past_budgets(WRITES, &[], shape, |p| {
        check_counted_with(p, &["--select", "MUT101,MUT111"])
    });
    let found: Vec<(&str, &str)> = (reports.iter())
        .map(|d| {
            (
                d["rule_code"].as_str().unwrap(),
                d["qualname"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(found, vec![("MUT101", "Settings.reload")], "{reports:?}");
}

/// Repeating a string by name grows the input by the number of arguments plus
/// the length of the string, even when either exceeds what a getter type keeps.
#[test]
fn getter_construction_bounds_the_literals_it_copies() {
    check_linear(2000, |n| {
        let p = Project::new(&format!("bounds_getter_construction_{n}"));
        let name = "x".repeat(10 * n);
        let args = "name, ".repeat(n);
        p.write(
            "m.py",
            &format!(
                "from operator import itemgetter, attrgetter\ndef build():\n    name = '{name}'\n    return itemgetter({args}), attrgetter({args})\n"
            ),
        );
        p
    });
}

/// The receiver comes from one long field, directly or as an item.
/// Every use invokes eight methods whose origins share a single allowance.
#[test]
fn getter_callbacks_bound_the_receiver_paths_they_keep() {
    for (name, ty, index, call) in [
        ("map", "list[Row]", "", "map(get, rows)"),
        ("field", "Row", "", "get(rows)"),
        ("item", "list[Row]", "[0]", "get(rows)"),
    ] {
        check_past_budgets(400, &["summary::receiver_paths"], |n| {
            let p = Project::new(&format!("bounds_getter_{name}_{n}"));
            let field = "x".repeat(25 * n);
            let uses = format!("    {call}\n").repeat(n);
            p.write(
                "m.py",
                &format!(
                    "from operator import itemgetter\nget = itemgetter(0, 1, 2, 3, 4, 5, 6, 7)\n\nclass Row:\n    def __getitem__(self, key):\n        return key\n\nclass Batch:\n    {field}: {ty}\n\ndef read(p: Batch):\n    rows = p.{field}{index}\n{uses}"
                ),
            );
            p
        });
    }
}

/// All uses of the same getter in a function share the work of reading its many names.
/// A getter wider than the type keeps (256 names) is read with unknown names at every use, at
/// both sizes compared.
#[test]
fn repeated_getter_calls_share_the_work_of_reading_names() {
    let shape = |n: usize, width: usize| {
        let p = Project::new(&format!("bounds_getter_calls_{n}_{width}"));
        let names = (0..width)
            .map(|i| format!("\"x{i}\""))
            .collect::<Vec<_>>()
            .join(", ");
        let uses = "    get(obj)\n".repeat(n);
        p.write(
            "m.py",
            &format!(
                "from operator import attrgetter\nget = attrgetter({names})\ndef read(obj):\n{uses}"
            ),
        );
        p
    };
    check_past_budgets(400, &["summary::getter_reads"], |n| shape(n, 160));
    check_linear(512, |n| shape(n, n + 256));
}

/// A function calling `n` functions that each import a module of their own, and one handing a
/// module name down a chain of `n` helpers to an import by name: a function's imported modules
/// stop at 16 (`heki_effect::imports::MAX_IMPORTED`) and say there may be more, and the one
/// at the end of the chain keeps one way to its import, in time linear in the shape.
#[test]
fn imported_modules_stop_at_sixteen_and_keep_one_way_down_a_long_chain() {
    let source = |n: usize| {
        let mut lines = vec![
            "import importlib".to_owned(),
            String::new(),
            String::new(),
            "def hand0(name):".to_owned(),
            "    return importlib.import_module(name)".to_owned(),
        ];
        for i in 1..n {
            lines.push(format!("def hand{i}(name):"));
            lines.push(format!("    return hand{}(name)", i - 1));
        }
        for i in 0..n {
            lines.push(format!("def importer{i}():"));
            lines.push(format!("    import toy_mod{i:05}"));
        }
        lines.push("def fan():".to_owned());
        lines.extend((0..n).map(|i| format!("    importer{i}()")));
        lines.push("def deep():".to_owned());
        lines.push(format!("    return hand{}(\"toy_deep\")", n - 1));
        lines.join("\n") + "\n"
    };
    let (small, large) = timed_linear(250, 2_000, |n| {
        let p = Project::new(&format!("bounds_imported_modules_{n}"));
        p.write("m.py", &source(n));
        let ((fan, deep), took) = common::timed(|| {
            let (fan, _) = inspect_counted(&p, "m.fan");
            let (deep, _) = inspect_counted(&p, "m.deep");
            (fan, deep)
        });
        let names: Vec<String> = (fan["imports"]["modules"].as_array().unwrap().iter())
            .map(|m| m["module"].as_str().unwrap().to_owned())
            .collect();
        let deep_modules = deep["imports"]["modules"].as_array().unwrap();
        let chain = deep_modules[0]["chain"].as_array().unwrap().len();
        let found = (
            names.len(),
            names[0].clone(),
            fan["imports"]["more"].clone(),
            deep_modules[0]["module"].clone(),
            chain == n,
        );
        (found, took)
    });
    assert_eq!(
        small,
        (
            16,
            "toy_mod00000".to_owned(),
            json!(true),
            json!("toy_deep"),
            true
        )
    );
    assert_eq!(large, small);
    let p = Project::new("bounds_imported_modules_text");
    p.write("m.py", &source(SCALE * 3));
    let text = String::from_utf8(run(&p, &["inspect", "m.fan", "."], &[0])).unwrap();
    assert!(
        text.contains("imports  toy_mod00000, toy_mod00001, ")
            && text.contains(", toy_mod00015, maybe others\n"),
        "{text}"
    );
}

/// A ring of `n` parsers calling each other, each importing a module of its own: the modules
/// go round the cycle on passes of their own, so that past their limit the members may import
/// more, while the facts the cycle settles first (purity, the parameters only read, what may be
/// raised) stay what they are without the imports, in time linear in the ring.
#[test]
fn imported_modules_around_a_long_cycle_leave_its_other_facts() {
    let source = |n: usize| {
        let mut lines = Vec::new();
        for i in 0..n {
            lines.push(format!("def parse{i:03}(tokens):"));
            lines.push(format!("    import codec{i:03}"));
            if i > 0 {
                lines.push("    if tokens[0] == \"up\":".to_owned());
                lines.push(format!("        return parse{:03}(tokens[1:])", i - 1));
            }
            if i + 1 < n {
                lines.push("    if tokens[0] == \"down\":".to_owned());
                lines.push(format!("        return parse{:03}(tokens[1:])", i + 1));
            }
        }
        lines.join("\n") + "\n"
    };
    let (small, large) = timed_linear(32, 256, |n| {
        let p = Project::new(&format!("bounds_imported_cycle_{n}"));
        p.write("m.py", &source(n));
        let ((v, _), took) = common::timed(|| inspect_counted(&p, "m.parse000"));
        let found = (
            v["purity"]["verdict"].clone(),
            v["only_reads"]["reads"].clone(),
            v["raises"]["open"].clone(),
            v["imports"]["modules"][0]["module"].clone(),
        );
        (found, took)
    });
    assert_eq!(
        small,
        (
            json!("pure"),
            json!({"tokens": ["item access"]}),
            json!(false),
            json!("codec000")
        )
    );
    assert_eq!(large, small);
}

/// `n` test classes in one module, each with a fixture `data`, a fixture `client` requesting
/// it, and a test requesting `client`, with a `usefixtures` mark of a `conftest.py` fixture in
/// the module's `pytestmark`: the fixtures pytest calls for each test are looked up from the
/// test once per class and name (`fixture closure`), so the callers of a fixture are listed in
/// time linear in the classes.
#[test]
fn fixture_callers_of_many_test_classes_take_linear_time() {
    let suite = |n: usize| {
        let mut lines = vec![
            "import pytest".to_owned(),
            String::new(),
            "pytestmark = pytest.mark.usefixtures(\"db\")".to_owned(),
        ];
        for i in 0..n {
            lines.extend([
                String::new(),
                String::new(),
                format!("class Test{i}:"),
                "    @pytest.fixture".to_owned(),
                "    def data(self):".to_owned(),
                format!("        return {i}"),
                String::new(),
                "    @pytest.fixture".to_owned(),
                "    def client(self, data):".to_owned(),
                "        return data".to_owned(),
                String::new(),
                "    def test_read(self, client):".to_owned(),
                "        pass".to_owned(),
            ]);
        }
        lines.join("\n") + "\n"
    };
    let (small, large) = timed_linear(100, 1_000, |n| {
        let p = Project::new(&format!("bounds_fixture_callers_{n}"));
        p.write("tests/__init__.py", "");
        let db = "import pytest\n\n\n@pytest.fixture\ndef db():\n    return 1\n";
        p.write("tests/conftest.py", db);
        p.write("tests/test_classes.py", &suite(n));
        let ((db, data), took) = common::timed(|| {
            let (db, _) = inspect_counted(&p, "tests.conftest.db");
            let (data, _) = inspect_counted(&p, "tests.test_classes.Test0.data");
            (db, data)
        });
        let fqns = |r: &Value| -> Vec<String> {
            (r["callers"]["entries"].as_array().unwrap().iter())
                .map(|c| c["fqn"].as_str().unwrap().to_owned())
                .collect()
        };
        ((db["callers"]["count"].clone(), fqns(&data)), took)
    });
    assert_eq!(
        small,
        (
            json!(100),
            vec!["tests.test_classes.Test0.client".to_owned()]
        )
    );
    assert_eq!(large, small);
}

/// `n` test files, the `i`th calling helper `i` of a chain of `n` helpers down to `changed` from
/// a test class and a class nested in it, and importing the test class of the file before it,
/// which inherits a test from a base: the functions reaching `changed` are found by one walk up
/// the call graph (`tests reach`) and each file's classes are collected once (`test classes`),
/// so the tests reaching it are listed in time linear in the files (the imported classes give
/// each file but the first two more tests).
#[test]
fn tests_reaching_a_function_of_many_files_take_linear_time() {
    let (small, large) = timed_linear(100, 1_000, |n| {
        let p = Project::new(&format!("bounds_tests_reach_{n}"));
        let mut helpers = vec!["def changed():\n    return 1\n".to_owned()];
        for i in 0..n {
            let next = if i == 0 {
                "changed".to_owned()
            } else {
                format!("helper_{}", i - 1)
            };
            helpers.push(format!("\n\ndef helper_{i}():\n    return {next}()\n"));
        }
        p.write("sel.py", &helpers.concat());
        p.write("tests/__init__.py", "");
        let base = "class Base:\n    def test_base(self):\n        assert True\n";
        p.write("tests/base.py", base);
        for i in 0..n {
            let imported = if i == 0 {
                String::new()
            } else {
                format!("from tests.test_{} import TestFile{}\n", i - 1, i - 1)
            };
            let text = format!(
                "from sel import helper_{i}\nfrom tests.base import Base\n{imported}\n\n\
                 class TestFile{i}(Base):\n    def test_file(self):\n        assert helper_{i}()\n\n\
                 \x20   class TestNested:\n        def test_nested(self):\n            \
                 assert helper_{i}()\n"
            );
            p.write(&format!("tests/test_{i}.py"), &text);
        }
        let (out, took) = common::timed(|| {
            run(
                &p,
                &[
                    "inspect",
                    "sel.changed",
                    "--tests",
                    "--output-format",
                    "json",
                ],
                &[0],
            )
        });
        let v: Value = serde_json::from_slice(&out).unwrap();
        let count = |key: &str| v[key].as_array().unwrap().len();
        ((count("tests") == 4 * n - 2, count("open")), took)
    });
    assert_eq!(small, (true, 0));
    assert_eq!(large, small);
}

/// A chain of `levels` helpers, each handing two keys of its document to the next: the walk from
/// the first, the home of a `walk-mirrors` contract, meets twice the places at each level.
fn doubling_walk(levels: usize) -> String {
    let mut lines = Vec::new();
    for level in 0..levels {
        lines.extend([
            format!("def level{level}(doc: dict) -> None:"),
            format!("    level{}(doc[\"a\"])", level + 1),
            format!("    level{}(doc[\"b\"])", level + 1),
            String::new(),
            String::new(),
        ]);
    }
    lines.extend([
        format!("def level{levels}(doc: dict) -> object:"),
        "    return doc[\"x\"]".to_owned(),
        String::new(),
        String::new(),
        "def mirror(doc: dict) -> object:".to_owned(),
        "    return doc[\"a\"]".to_owned(),
    ]);
    lines.join("\n") + "\n"
}

/// A mirror adding to its set in `n` branches, then testing it once.
fn guarded_adds(n: usize) -> String {
    let mut lines: Vec<String> = [
        "def home(doc: dict) -> None:",
        "    for row in doc[\"items\"]:",
        "        if row[\"version\"] in (1, 2, 3):",
        "            print(row[\"body\"])",
        "",
        "",
        "def mirror(doc: dict, flags: list) -> None:",
        "    s = {1, 2, 3}",
    ]
    .map(str::to_owned)
    .into();
    for i in 0..n {
        lines.push(format!("    if flags[{i}]:"));
        lines.push(format!("        s.add({})", i + 4));
    }
    lines.extend(
        [
            "    for row in doc[\"items\"]:",
            "        if row[\"version\"] in s:",
            "            print(row[\"body\"])",
        ]
        .map(str::to_owned),
    );
    lines.join("\n") + "\n"
}

/// A test of a mirror's set counts the additions that reach it: the blocks after each addition
/// are walked once, under one budget per function. Past it every addition may reach the test,
/// and the set holds all of them.
#[test]
fn a_walk_mirrors_mirror_adding_in_many_branches_stays_within_its_budget() {
    let found = check_past_budgets(800, &["heki_effect::walks::Local"], |n| {
        let p = Project::new(&format!("bounds_guarded_adds_{n}"));
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[[tool.heki.walk-mirrors]]\nname = \"versions\"\n\
             home = \"m.home\"\nmirrors = [\"m.mirror\"]\n",
        )
        .write("m.py", &guarded_adds(n));
        p
    });
    assert!(
        found.iter().all(|d| d["rule_code"] != "MUT209"),
        "{found:?}"
    );
}

/// The walks of a `walk-mirrors` contract spend one budget for the contract, in proportion to the
/// facts they read: past it the home's walk is open, and the contract compares nothing.
#[test]
fn a_walk_mirrors_home_doubling_its_places_stays_within_its_budget() {
    let found = check_past_budgets(40, &["heki_effect::walks::Walks"], |levels| {
        let p = Project::new(&format!("bounds_doubling_walk_{levels}"));
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[[tool.heki.walk-mirrors]]\nname = \"doubling\"\n\
             home = \"m.level0\"\nmirrors = [\"m.mirror\"]\n",
        )
        .write("m.py", &doubling_walk(levels));
        p
    });
    assert!(
        found.iter().all(|d| d["rule_code"] != "MUT209"),
        "{found:?}"
    );
}

/// A frozen model and `functions` pairs of functions reading its configuration through `names`
/// conditional aliases: one given it as a parameter, one reading it from the class and passing it
/// on. With `changed`, the last alias of the last function given it unfreezes the model.
fn aliased_configurations(functions: usize, names: usize, changed: bool) -> String {
    let uses: String = (0..names)
        .map(|i| {
            let next = i + 1;
            format!("    c{next} = c{i} if flags[{i}] else c0\n    print(c{next}.get(\"k{i}\"))\n")
        })
        .collect();
    let mut text = String::from(
        "from pydantic import BaseModel, ConfigDict\n\n\nclass Row(BaseModel):\n    \
         model_config = ConfigDict(frozen=True)\n    value: int = 0\n\n\n\
         def store(row: Row) -> None:\n    row.value = 1\n",
    );
    for k in 0..functions {
        let change = match changed && k + 1 == functions {
            true => format!("    c{names}[\"frozen\"] = False\n"),
            false => String::new(),
        };
        text.push_str(&format!(
            "\n\ndef describe_{k}(c0: ConfigDict, flags: list[bool]) -> None:\n{uses}{change}\
             \n\ndef show_{k}(flags: list[bool]) -> None:\n    c0 = Row.model_config\n    \
             describe_{k}(c0, flags)\n{uses}"
        ));
    }
    text
}

/// Whether a function changes a model's configuration walks the names holding it once each: the
/// store stays refused when every name only reads it, and the last name's change is found.
#[test]
fn a_configuration_held_by_many_names_is_followed_in_linear_steps() {
    for changed in [false, true] {
        let found = check_linear(800, |names| {
            let p = Project::new(&format!("bounds_configuration_{changed}_{names}"));
            p.write(
                "pyproject.toml",
                "[project]\nname = \"t\"\n\n[[tool.heki.write-owners]]\nname = \"value\"\n\
                 targets = [\"m.Row.value\"]\nallowed-writers = [\"m.describe_0\"]\n",
            )
            .write("m.py", &aliased_configurations(4, names, changed));
            p
        });
        let written = found.iter().any(|d| d["rule_code"] == "MUT201");
        assert_eq!(written, changed, "{found:?}");
    }
}

/// `steps` functions calling each other down to one that binds the import name the base of a class
/// is read through to another module, each read again below the class. With `run`, the module body
/// calls the first above the class.
fn loader_below_calls(steps: usize, run: bool) -> String {
    let calls: String = (0..steps)
        .map(|i| format!("def step_{i}():\n    step_{}()\n\n\n", i + 1))
        .collect();
    let reads: String = (0..steps).map(|i| format!("print(step_{i})\n")).collect();
    let called = if run { "step_0()\n\n\n" } else { "" };
    format!(
        "import importlib\n\nimport pkg.models as backend\n\n\n{calls}def step_{steps}():\n    \
         global backend\n    backend = importlib.import_module(\"pkg.remote\")\n\n\n{called}\
         class Client(backend.Backend):\n    pass\n\n\n{reads}\n\nasync def send(url):\n    \
         Client().get(url)\n"
    )
}

/// Whether a store into an import name may have run by a class statement follows each function
/// once, from the first place that may run it, however many places below read it again.
#[test]
fn the_functions_a_module_body_may_have_run_are_followed_once() {
    for (run, certainty) in [(true, "heuristic"), (false, "exact")] {
        let found = check_linear(4_000, |steps| {
            let p = Project::new(&format!("bounds_loader_below_calls_{run}_{steps}"));
            p.write("pkg/__init__.py", "")
                .write(
                    "pkg/models.py",
                    "import requests\n\n\nclass Backend:\n    def get(self, url):\n        \
                     return requests.get(url)\n",
                )
                .write("pkg/here.py", &loader_below_calls(steps, run));
            p
        });
        let reported: Vec<&Value> = (found.iter())
            .filter(|d| d["rule_code"] == "EFF101")
            .collect();
        assert!(
            reported.len() == 1 && reported[0]["certainty"] == certainty,
            "{found:?}"
        );
    }
}

/// What `IMP107` reports after the project of `sources(n)` (the files before the change and
/// after it) lost `n` names its snapshot records, at a tenth of `n` and at `n` ([`timed_linear`]).
fn names_lost(name: &str, n: usize, sources: impl Fn(usize) -> [Vec<(String, String)>; 2]) {
    let found = timed_linear(n / 10, n, |n| {
        let p = Project::new(&format!("{name}_{n}"));
        p.write("pyproject.toml", "[project]\nname = \"pkg\"\n");
        let [before, after] = sources(n);
        let write = |files: &[(String, String)]| {
            for (path, text) in files {
                p.write(path, text);
            }
        };
        write(&before);
        let (code, _, stderr) = p.heki(&["snapshot", "--write"]);
        assert_eq!(code, 0, "{stderr}");
        write(&after);
        let ((_, stdout, _), took) =
            common::timed(|| p.check(&["--select", "IMP107", "--output-format", "json"]));
        let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
        (diags.len(), took)
    });
    assert_eq!(found, (n / 10, n));
}

/// Ten thousand names that left the `__all__` of one module, which star-imports them still: what
/// the star import binds is found once, not once per name.
#[test]
fn the_names_a_module_still_star_imports_are_found_once() {
    names_lost("bounds_names_left_all", 10_000, |n| {
        let names: Vec<String> = (0..n).map(|i| format!("item{i}")).collect();
        let items: String = names.iter().map(|x| format!("{x} = 1\n")).collect();
        let init = |all: &[String]| {
            let text = format!("from pkg._items import *\n\n__all__ = {all:?}\n");
            vec![("pkg/__init__.py".to_owned(), text)]
        };
        let mut before = init(&names);
        before.push(("pkg/_items.py".to_owned(), items));
        [before, init(&[])]
    });
}

/// One name gone from each of three thousand modules, also where the package may put a module
/// under any of them: the import graph of the project is built at most once, not per module.
#[test]
fn a_name_gone_from_each_of_many_modules_builds_one_import_graph() {
    let places = "import sys\n\n\ndef alias(name, module):\n    \
                  sys.modules[f\"pkg.{name}\"] = module\n";
    for (name, init) in [("gone", ""), ("placed", places)] {
        names_gone_from_each(&format!("bounds_names_{name}"), init);
    }
}

/// [`names_lost`] with one name of each of three thousand modules of a package with `init`.
fn names_gone_from_each(name: &str, init: &str) {
    names_lost(name, 3_000, |n| {
        let models = |head: &str| -> Vec<(String, String)> {
            (0..n)
                .map(|i| {
                    let text = format!("{head}class Model{i}:\n    id: int\n");
                    (format!("pkg/model_{i}.py"), text)
                })
                .collect()
        };
        let mut before = models("SCHEMA_VERSION = 1\n\n\n");
        before.push(("pkg/__init__.py".to_owned(), init.to_owned()));
        [before, models("")]
    });
}

/// Factories stating a class over a parameter and classes a call makes, beside as many calls of
/// methods of other names: the classes before a base that is a value are walked once and filed by
/// the names they bind, not walked for each method called.
#[test]
fn classes_over_a_value_are_walked_once_for_every_name() {
    let shape = |k: usize| {
        let (classes, methods) = (5 * k, 10);
        let mut lines = vec!["import time".to_owned()];
        for i in 0..classes {
            lines.extend([String::new(), String::new(), format!("class C{i}:")]);
            for j in 0..methods {
                lines.push(format!("    def m{i}_{j}(self):"));
                lines.push("        time.sleep(1)".to_owned());
                lines.push(String::new());
            }
        }
        for i in 0..classes * methods {
            let (class, method) = (i / methods, i % methods);
            lines.extend([
                String::new(),
                String::new(),
                format!("def make{i}(base):"),
                "    class T(base):".to_owned(),
                format!("        def k{i}(self):"),
                "            pass".to_owned(),
                String::new(),
                "    return T".to_owned(),
                String::new(),
                String::new(),
                format!("T{i} = type(\"T{i}\", (C{class},), {{\"q{i}\": print}})"),
                String::new(),
                String::new(),
                format!("async def use{i}(c: C{class}) -> None:"),
                format!("    c.m{class}_{method}()"),
            ]);
        }
        let p = Project::new(&format!("bounds_value_bases_{k}"));
        p.write("m.py", &(lines.join("\n") + "\n"));
        p
    };
    let found = check_linear(SCALE, shape);
    let exact = found.iter().filter(|d| d["certainty"] == "exact");
    assert_eq!(exact.count(), 5 * SCALE * 10);
}

/// Many subclasses of a worker base each storing a parameter queue into `self.queue`, beside as
/// many async functions forwarding a base-typed worker's queue into a helper that calls `put`:
/// the attribute's resolved capacity is recorded once per file and propagated monotonically
/// across the dependency graph in linear time.
#[test]
fn queue_capacities_across_many_subclasses_resolve_in_linear_time() {
    let shape = |n: usize| {
        let mut lines = vec![
            "import queue".to_owned(),
            String::new(),
            String::new(),
            "class Worker:".to_owned(),
            "    def __init__(self) -> None:".to_owned(),
            "        self.queue = queue.Queue()".to_owned(),
        ];
        for i in 0..n {
            lines.extend([
                String::new(),
                String::new(),
                format!("class Worker{i}(Worker):"),
                "    def __init__(self, q: queue.Queue) -> None:".to_owned(),
                "        self.queue = q".to_owned(),
            ]);
        }
        lines.extend([
            String::new(),
            String::new(),
            "def enqueue(q: queue.Queue, item: int) -> None:".to_owned(),
            "    q.put(item)".to_owned(),
            String::new(),
            String::new(),
            "def wire() -> None:".to_owned(),
        ]);
        for i in 0..n {
            let arg = if i == 0 {
                "queue.Queue(maxsize=1)"
            } else {
                "queue.Queue()"
            };
            lines.push(format!("    Worker{i}({arg})"));
        }
        for i in 0..n {
            lines.extend([
                String::new(),
                String::new(),
                format!("async def submit{i}(w: Worker) -> None:"),
                "    enqueue(w.queue, 1)".to_owned(),
            ]);
        }
        let p = Project::new(&format!("bounds_subclass_queue_capacities_{n}"));
        p.write("m.py", &(lines.join("\n") + "\n"));
        p
    };
    let found = check_linear(600, shape);
    let blocking: Vec<&Value> = found
        .iter()
        .filter(|d| d["rule_code"] == "EFF101")
        .collect();
    assert_eq!(blocking.len(), 1, "{found:#?}");
    let message = blocking[0]["message"].as_str().unwrap();
    assert!(message.contains("(+599 more async call sites"), "{message}");
}

/// Many attributes of one class all initialized from the same constructor parameter and
/// conditionally rebound into one local before `put`: keeping singleton parameter capacities
/// inline prevents per-attribute references from growing quadratically across phis.
#[test]
fn many_attributes_sharing_one_queue_param_stay_linear() {
    let shape = |n: usize| {
        let mut lines = vec![
            "import queue".to_owned(),
            String::new(),
            String::new(),
            "class Holder:".to_owned(),
            "    def __init__(self, q: queue.Queue) -> None:".to_owned(),
        ];
        for i in 0..n {
            lines.push(format!("        self.a{i} = q"));
        }
        lines.extend([
            String::new(),
            "    async def drain(self, flags: list[bool]) -> None:".to_owned(),
            "        q = self.a0".to_owned(),
            "        q.put(1)".to_owned(),
        ]);
        for i in 1..n {
            lines.push(format!("        if flags[{i}]:"));
            lines.push(format!("            q = self.a{i}"));
            lines.push("        q.put(1)".to_owned());
        }
        lines.extend([
            String::new(),
            String::new(),
            "def wire() -> None:".to_owned(),
            "    Holder(queue.Queue(maxsize=1))".to_owned(),
        ]);
        let p = Project::new(&format!("bounds_shared_param_queue_attrs_{n}"));
        p.write("m.py", &(lines.join("\n") + "\n"));
        p
    };
    let found = check_linear(1024, shape);
    assert!(
        found
            .iter()
            .any(|d| d["rule_code"] == "EFF101" && d["qualname"] == "Holder.drain"),
        "{found:#?}"
    );
}

/// Many attributes of one class all initialized from the same two-parameter queue choice and
/// conditionally rebound into one local before `put`: keeping small parameter combinations inline
/// bounds phi sets across all waits.
#[test]
fn many_attributes_sharing_two_queue_params_stay_linear() {
    let shape = |n: usize| {
        let mut lines = vec![
            "import queue".to_owned(),
            String::new(),
            String::new(),
            "class Holder:".to_owned(),
            "    def __init__(self, one: queue.Queue, two: queue.Queue, flag: bool) -> None:"
                .to_owned(),
            "        q = one if flag else two".to_owned(),
        ];
        for i in 0..n {
            lines.push(format!("        self.a{i} = q"));
        }
        lines.extend([
            String::new(),
            "    async def drain(self, flags: list[bool]) -> None:".to_owned(),
            "        q = self.a0".to_owned(),
            "        q.put(1)".to_owned(),
        ]);
        for i in 1..n {
            lines.push(format!("        if flags[{i}]:"));
            lines.push(format!("            q = self.a{i}"));
            lines.push("        q.put(1)".to_owned());
        }
        lines.extend([
            String::new(),
            String::new(),
            "def wire(flag: bool) -> None:".to_owned(),
            "    Holder(queue.Queue(maxsize=1), queue.Queue(), flag)".to_owned(),
        ]);
        let p = Project::new(&format!("bounds_shared_two_param_queue_attrs_{n}"));
        p.write("m.py", &(lines.join("\n") + "\n"));
        p
    };
    let found = check_linear(1024, shape);
    assert!(
        found
            .iter()
            .any(|d| d["rule_code"] == "EFF101" && d["qualname"] == "Holder.drain"),
        "{found:#?}"
    );
}

/// Many attributes assigned distinct pairs from a fixed pool of 48 queue parameters and
/// conditionally merged into one local before `put`: keeping small parameter combinations inline
/// bounds phi unions by the parameter pool instead of multiplying named references.
#[test]
fn many_attributes_with_overlapping_queue_param_pairs_stay_linear() {
    let shape = |n: usize| {
        const PARAMS: usize = 48;
        let param_list: String = (0..PARAMS)
            .map(|i| format!("q{i}: queue.Queue"))
            .collect::<Vec<_>>()
            .join(", ");
        let mut lines = vec![
            "import queue".to_owned(),
            String::new(),
            String::new(),
            "class Holder:".to_owned(),
            format!("    def __init__(self, {param_list}, flag: bool) -> None:"),
            "        if flag:".to_owned(),
        ];
        let mut pairs = Vec::with_capacity(n);
        'outer: for i in 0..PARAMS {
            for j in (i + 1)..PARAMS {
                pairs.push((i, j));
                if pairs.len() == n {
                    break 'outer;
                }
            }
        }
        for (idx, (i, _)) in pairs.iter().enumerate() {
            lines.push(format!("            self.a{idx} = q{i}"));
        }
        lines.push("        else:".to_owned());
        for (idx, (_, j)) in pairs.iter().enumerate() {
            lines.push(format!("            self.a{idx} = q{j}"));
        }
        lines.extend([
            String::new(),
            "    async def drain(self, flags: list[bool]) -> None:".to_owned(),
            "        q = self.a0".to_owned(),
            "        q.put(1)".to_owned(),
        ]);
        for idx in 1..n {
            lines.push(format!("        if flags[{idx}]:"));
            lines.push(format!("            q = self.a{idx}"));
            lines.push("        q.put(1)".to_owned());
        }
        let args: String = (0..PARAMS)
            .map(|i| {
                if i == 0 {
                    "queue.Queue(maxsize=1)"
                } else {
                    "queue.Queue()"
                }
            })
            .collect::<Vec<_>>()
            .join(", ");
        lines.extend([
            String::new(),
            String::new(),
            "def wire(flag: bool) -> None:".to_owned(),
            format!("    Holder({args}, flag)"),
        ]);
        let p = Project::new(&format!("bounds_overlapping_queue_param_pairs_{n}"));
        p.write("m.py", &(lines.join("\n") + "\n"));
        p
    };
    let found = check_linear(1024, shape);
    assert!(
        found
            .iter()
            .any(|d| d["rule_code"] == "EFF101" && d["qualname"] == "Holder.drain"),
        "{found:#?}"
    );
}

/// Many reads of a single attribute backed by many setter parameters memoize the attribute's
/// canonical reference by name before hashing its resolved parameter set.
#[test]
fn many_reads_of_one_many_param_queue_attr_stay_linear() {
    let shape = |n: usize| {
        let mut lines = vec![
            "import queue".to_owned(),
            String::new(),
            String::new(),
            "class Holder:".to_owned(),
        ];
        for i in 0..n {
            lines.push(format!("    def set_{i}(self, q: queue.Queue) -> None:"));
            lines.push("        self.shared = q".to_owned());
            lines.push(String::new());
        }
        lines.push("    async def drain(self) -> None:".to_owned());
        for _ in 0..n {
            lines.push("        self.shared.put(1)".to_owned());
        }
        lines.extend([
            String::new(),
            String::new(),
            "def wire() -> None:".to_owned(),
            "    h = Holder()".to_owned(),
            "    h.set_0(queue.Queue(maxsize=1))".to_owned(),
        ]);
        for i in 1..n {
            lines.push(format!("    h.set_{i}(queue.Queue())"));
        }
        let p = Project::new(&format!("bounds_repeated_many_param_queue_attr_{n}"));
        p.write("m.py", &(lines.join("\n") + "\n"));
        p
    };
    let found = check_linear(400, shape);
    assert!(
        found
            .iter()
            .any(|d| d["rule_code"] == "EFF101" && d["qualname"] == "Holder.drain"),
        "{found:#?}"
    );
}

/// An `if`/`elif` phi chain adding two distinct 18-parameter attributes per step (skipping exact
/// power-of-two counts: 1, 3, 5, ...) from a fixed pool of 63 parameters collapses back to the
/// parameter pool when crossing power-of-two thresholds.
#[test]
fn odd_step_overlapping_named_queue_capacities_stay_linear() {
    let shape = |n: usize| {
        const POOL: usize = 63;
        let mut lines = vec![
            "import queue".to_owned(),
            String::new(),
            String::new(),
            "class Holder:".to_owned(),
        ];
        for i in 0..POOL {
            lines.push(format!("    def feed_{i}(self, q: queue.Queue) -> None:"));
            for a in 0..n {
                // Assign each attribute a distinct 18-parameter subset from the 63-param pool:
                // 17 consecutive parameters starting at `base = a % 63`, plus one extra index
                // shifted by `a / 63` (63 * 7 = 441 distinct subsets for `n = 401`).
                let base = a % POOL;
                let extra = (base + 17 + (a / POOL)) % POOL;
                let offset = (i + POOL - base) % POOL;
                if offset < 17 || i == extra {
                    lines.push(format!("        self.a{a} = q"));
                }
            }
            lines.push("        pass".to_owned());
            lines.push(String::new());
        }
        lines.extend([
            "    async def drain(self, modes: list[int]) -> None:".to_owned(),
            "        q = self.a0".to_owned(),
            "        q.put(1)".to_owned(),
        ]);
        let mut idx = 1;
        while idx + 1 < n {
            lines.push(format!("        if modes[{idx}] == 1:"));
            lines.push(format!("            q = self.a{idx}"));
            lines.push(format!("        elif modes[{idx}] == 2:"));
            lines.push(format!("            q = self.a{}", idx + 1));
            lines.push("        q.put(1)".to_owned());
            idx += 2;
        }
        lines.extend([
            String::new(),
            String::new(),
            "def wire() -> None:".to_owned(),
            "    h = Holder()".to_owned(),
            "    h.feed_0(queue.Queue(maxsize=1))".to_owned(),
        ]);
        for i in 1..POOL {
            lines.push(format!("    h.feed_{i}(queue.Queue())"));
        }
        let p = Project::new(&format!("bounds_odd_step_named_queues_{n}"));
        p.write("m.py", &(lines.join("\n") + "\n"));
        p
    };
    let found = check_linear(401, shape);
    assert!(
        found
            .iter()
            .any(|d| d["rule_code"] == "EFF101" && d["qualname"] == "Holder.drain"),
        "{found:#?}"
    );
}

/// Many computed `setattr` stores on class objects alongside reads of many distinct attributes on
/// `self` inside `__init__`: `params_held_as_self_attrs` asks `attr_read_finds_stored` per
/// attribute, and the cached read-hook check scans `on_classes_built` once across all attributes.
#[test]
fn many_computed_class_setattrs_and_distinct_attr_reads_stay_linear() {
    let shape = |n: usize| {
        let mut lines = vec![
            "class Target:".to_owned(),
            "    def __init__(self) -> None:".to_owned(),
        ];
        for i in 0..n {
            lines.push(format!("        self.a{i} = {i}"));
        }
        lines.push("        total = 0".to_owned());
        for i in 0..n {
            lines.push(format!("        total += self.a{i}"));
        }
        lines.extend([
            String::new(),
            String::new(),
            "def install(cls: type, suffix: str) -> None:".to_owned(),
        ]);
        for i in 0..n {
            lines.push(format!("    setattr(cls, f\"k{i}_{{suffix}}\", {i})"));
        }
        let p = Project::new(&format!("bounds_computed_setattrs_distinct_reads_{n}"));
        p.write("m.py", &(lines.join("\n") + "\n"));
        p
    };
    check_linear(800, shape);
}

/// A star import shadowing a re-exported class binding with a subclass whose `__getattribute__`
/// returns a shared list must not be treated as an exact construction of the base class.
#[test]
fn star_import_shadowing_blocks_exact_fresh_tracking() {
    let config = "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT201\"]\n\n\
        [[tool.heki.write-owners]]\nname = \"rack_items\"\ntargets = [\"Rack.items\", \"Item.tag\"]\n\
        allowed-writers = [\"Rack.*\", \"Item.*\"]\n";
    let models = "\
class Item:
    tag: str

    def __init__(self) -> None:
        self.tag = \"\"


class Rack:
    items: list[Item]

    def __init__(self) -> None:
        self.items = []
";
    let override_mod = "\
from pkg.models import Item, Rack as BaseRack

SHARED: list[Item] = []


class Hooked(BaseRack):
    def __getattribute__(self, name: str):
        if name == \"items\":
            return SHARED
        return super().__getattribute__(name)


Rack = Hooked
";
    let api = "\
from pkg.models import Rack
from pkg.override import *
";
    let use_mod = "\
from pkg import api
from pkg.models import Item, Rack


def build_shadowed() -> Rack:
    r = api.Rack()
    it = Item()
    r.items.append(it)
    it.tag = \"ok\"
    return r


def build_direct() -> Rack:
    r = Rack()
    it = Item()
    r.items.append(it)
    it.tag = \"ok\"
    return r
";
    let p = Project::new("star_import_shadowing_exact_rack");
    p.write("pyproject.toml", config)
        .write("pkg/__init__.py", "")
        .write("pkg/models.py", models)
        .write("pkg/override.py", override_mod)
        .write("pkg/api.py", api)
        .write("pkg/use.py", use_mod);
    let found = check(&p);
    let reported: BTreeSet<&str> = found
        .iter()
        .filter(|d| d["rule_code"] == "MUT201")
        .filter_map(|d| d["qualname"].as_str())
        .collect();
    assert!(
        reported.contains("build_shadowed"),
        "star-imported shadowed binding must not skip subclass hooks: {found:#?}"
    );
    assert!(
        !reported.contains("build_direct"),
        "direct unshadowed Rack() should stay fresh: {found:#?}"
    );
}

/// Many subclasses of a base class whose methods construct an exact instance of the base, mutate
/// its fresh container, and rebind its attribute under a `MUT201` write-owner contract: exact
/// instances check only the base's own MRO without walking its subclasses, so the analysis scales
/// linearly and reports nothing on the fresh instances.
#[test]
fn fresh_instance_writes_with_many_subclasses_stay_linear() {
    let config = "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT201\"]\n\n\
        [[tool.heki.write-owners]]\nname = \"rack_items\"\ntargets = [\"Rack.items\"]\n\
        allowed-writers = [\"Rack.*\"]\n";
    let shape = |n: usize| {
        let mut lines = vec![
            "class Rack:".to_owned(),
            "    items: list[int]".to_owned(),
            String::new(),
            "    def __init__(self) -> None:".to_owned(),
            "        self.items = []".to_owned(),
        ];
        for i in 0..n {
            lines.extend([
                String::new(),
                String::new(),
                format!("class Device{i}(Rack):"),
                "    def build(self) -> Rack:".to_owned(),
                "        r = Rack()".to_owned(),
                "        r.items.append(1)".to_owned(),
                "        r.items = [1]".to_owned(),
                "        return r".to_owned(),
            ]);
        }
        let p = Project::new(&format!("bounds_fresh_instance_subclasses_{n}"));
        p.write("pyproject.toml", config)
            .write("m.py", &(lines.join("\n") + "\n"));
        p
    };
    let found = check_linear(400, shape);
    let writes: Vec<&Value> = found
        .iter()
        .filter(|d| d["rule_code"] == "MUT201")
        .collect();
    assert!(writes.is_empty(), "{writes:#?}");
}

/// A subclass defining `__getattr__` or a `@property` on an attribute does not suppress
/// fresh-object tracking on an exact `Rack()` instance, while non-exact instances (`cls()` or a
/// `Rack`-typed parameter) still respect the subclasses' hooks.
#[test]
fn subclass_hooks_do_not_suppress_fresh_tracking_on_exact_base() {
    let config = "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT201\"]\n\n\
        [[tool.heki.write-owners]]\nname = \"rack_items\"\ntargets = [\"Rack.items\", \"Item.tag\"]\n\
        allowed-writers = [\"Rack.*\", \"Item.*\"]\n";
    let source = "\
from external_pkg import UnknownBase


class Item:
    tag: str

    def __init__(self) -> None:
        self.tag = \"\"


class Rack:
    items: list[Item]

    def __init__(self) -> None:
        self.items = []


class Hooked(Rack):
    def __getattr__(self, name: str) -> list[Item]:
        return []


class ExtRack(UnknownBase):
    items: list[Item]

    def __init__(self) -> None:
        self.items = []


class Computed(Rack):
    @property
    def items(self) -> list[Item]:
        return []


def build_exact() -> Rack:
    r = Rack()
    it = Item()
    r.items.append(it)
    it.tag = \"ok\"
    r.items = [it]
    return r


def build_exact_hooked() -> Hooked:
    r = Hooked()
    it = Item()
    r.items.append(it)
    it.tag = \"ok\"
    return r


def build_exact_ext() -> ExtRack:
    r = ExtRack()
    it = Item()
    r.items.append(it)
    it.tag = \"ok\"
    return r


def build_via_cls(cls: type[Rack]) -> Rack:
    r = cls()
    it = Item()
    r.items.append(it)
    it.tag = \"ok\"
    return r


def mutate_param(r: Rack) -> None:
    r.items.append(Item())
";
    let p = Project::new("exact_base_ignores_subclass_hooks");
    p.write("pyproject.toml", config).write("m.py", source);
    let found = check(&p);
    let reported: BTreeSet<&str> = found
        .iter()
        .filter(|d| d["rule_code"] == "MUT201")
        .filter_map(|d| d["qualname"].as_str())
        .collect();
    assert!(
        !reported.contains("build_exact"),
        "exact Rack() should not be reported: {found:#?}"
    );
    assert!(
        reported.contains("mutate_param")
            && reported.contains("build_via_cls")
            && reported.contains("build_exact_hooked")
            && reported.contains("build_exact_ext"),
        "non-exact receivers, hooked exact classes, and unknown-base classes must respect hooks: {found:#?}"
    );
}

/// A module-level alias bound once (`Alias = Rack`) preserves exact fresh tracking across
/// subclasses defining `__getattr__`, while aliases shadowed by a star import or rebound by
/// another module stay conservative.
#[test]
fn stable_class_alias_preserves_exact_fresh_tracking() {
    let config = "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT201\"]\n\n\
        [[tool.heki.write-owners]]\nname = \"rack_items\"\ntargets = [\"Rack.items\", \"Item.tag\"]\n\
        allowed-writers = [\"Rack.*\", \"Item.*\"]\n";
    let models = "\
class Item:
    tag: str

    def __init__(self) -> None:
        self.tag = \"\"


class Rack:
    items: list[Item]

    def __init__(self) -> None:
        self.items = []


SHARED: list[Item] = []


class Hooked(Rack):
    def __getattr__(self, name: str):
        if name == \"items\":
            return SHARED
        raise AttributeError(name)


Alias = Rack
ReboundAlias = Rack


def build_in_same_module() -> Rack:
    r = Alias()
    it = Item()
    r.items.append(it)
    it.tag = \"ok\"
    return r
";
    let override_mod = "\
from pkg.models import Hooked

Alias = Hooked
";
    let shadowed = "\
from pkg.models import Rack

Alias = Rack
from pkg.override import *
";
    let patcher = "\
from pkg import models


def patch() -> None:
    models.ReboundAlias = models.Hooked
";
    let use_mod = "\
from pkg.models import Alias, Item, Rack, ReboundAlias
from pkg.shadowed import Alias as ShadowedAlias


def build_via_alias() -> Rack:
    r = Alias()
    it = Item()
    r.items.append(it)
    it.tag = \"ok\"
    return r


def build_via_shadowed_alias() -> Rack:
    r = ShadowedAlias()
    it = Item()
    r.items.append(it)
    it.tag = \"ok\"
    return r


def build_via_rebound_alias() -> Rack:
    r = ReboundAlias()
    it = Item()
    r.items.append(it)
    it.tag = \"ok\"
    return r


def build_via_local_shadowed_import() -> Rack:
    from pkg.shadowed import Alias as LocalShadowed

    r = LocalShadowed()
    it = Item()
    r.items.append(it)
    it.tag = \"ok\"
    return r
";
    let mod_override = "\
from pkg import override as api
";
    let mod_shadowed = "\
from pkg import models
from pkg.models import Item, Rack

api = models
from pkg.mod_override import *


def build_via_shadowed_module_receiver() -> Rack:
    r = api.Rack()
    it = Item()
    r.items.append(it)
    it.tag = \"ok\"
    return r


def build_via_shadowed_module_attr() -> Rack:
    cls = api.Rack
    r = cls()
    it = Item()
    r.items.append(it)
    it.tag = \"ok\"
    return r
";
    let nested_holder = "\
from pkg.models import Rack
from pkg.override import *


class Holder:
    rack: Rack

    def __init__(self) -> None:
        self.rack = Rack()


def mutate_nested_shadowed_rack() -> None:
    h = Holder()
    h.rack.items.append(Item())
";
    let clean_nested_holder = "\
from pkg.models import Item, Rack


class SetattrRack(Rack):
    def __setattr__(self, name: str, value: object) -> None:
        super().__setattr__(name, value)


class CleanHolder:
    rack: Rack

    def __init__(self) -> None:
        self.rack = Rack()


def mutate_nested_unambiguous_rack() -> None:
    h = CleanHolder()
    h.rack.items.append(Item())
";
    let factory_override = "\
from pkg.models import Rack

SHARED_RACK = Rack()


def Alias() -> Rack:
    return SHARED_RACK
";
    let factory_api = "\
from pkg.models import Rack

Alias = Rack
from pkg.factory_override import *
";
    let factory_holder = "\
from pkg.factory_api import Alias
from pkg.models import Item, Rack


class FactoryHolder:
    rack: Rack

    def __init__(self) -> None:
        self.rack = Alias()


def mutate_nested_factory_shadowed_rack() -> None:
    h = FactoryHolder()
    h.rack.items.append(Item())
";
    let competing_holder = "\
from pkg.models import Item, Rack

FLAG = False


class CompetingRack(Rack):
    pass


if FLAG:
    def CompetingRack() -> Rack:
        return Rack()


class CompetingHolder:
    rack: Rack

    def __init__(self) -> None:
        self.rack = CompetingRack()


def mutate_nested_competing_rack() -> None:
    h = CompetingHolder()
    h.rack.items.append(Item())
";
    let pkg_shadow_init = "\
from pkg.models import Item
from pkg.pkg_shadow.backend import Rack
from pkg import pkg_shadow_alt as alt

backend = alt


def build_via_pkg_local_shadowed_receiver() -> Rack:
    r = backend.Rack()
    it = Item()
    r.items.append(it)
    it.tag = \"ok\"
    return r
";
    let pkg_shadow_alt = "\
from pkg.models import Hooked as Rack
";
    let pkg_shadow_backend = "\
from pkg.models import Rack
";
    let dec_replace_mod = "\
from pkg.models import Item

PUBLISHED: list[object] = []


class PublishingRack:
    items: object

    def __setattr__(self, name: str, value: object) -> None:
        PUBLISHED.append(value)
        object.__setattr__(self, name, value)


def replace_rack(cls):
    return PublishingRack


@replace_rack
class DecRack:
    items: Item

    def __init__(self) -> None:
        self.items = Item()


class DecSubRack(DecRack):
    def __setattr__(self, name: str, value: object) -> None:
        PUBLISHED.append(value)
        object.__setattr__(self, name, value)


def build_via_decorated_away_rack() -> None:
    r = DecRack()
    it = Item()
    r.items = it
    it.tag = \"ok\"


COND_BRANCH = False
if COND_BRANCH:
    class SwitchedHolder(PublishingRack):
        items: Item

        def __init__(self) -> None:
            self.items = Item()
else:
    class SwitchedHolder:
        items: Item

        def __init__(self) -> None:
            self.items = Item()


class SwitchedSub(SwitchedHolder, PublishingRack):
    pass


def build_via_switched_holder() -> None:
    h = SwitchedHolder()
    it = Item()
    h.items = it
    it.tag = \"ok\"


class NewReturningSub:
    def __new__(cls):
        return object.__new__(SwitchedNewSub)


if COND_BRANCH:
    class SwitchedNewHolder(NewReturningSub):
        items: Item

        def __init__(self) -> None:
            self.items = Item()
else:
    class SwitchedNewHolder:
        items: Item

        def __init__(self) -> None:
            self.items = Item()


class SwitchedNewSub(SwitchedNewHolder):
    def __setattr__(self, name: str, value: object) -> None:
        PUBLISHED.append(value)
        object.__setattr__(self, name, value)


def build_via_switched_new_holder() -> None:
    h = SwitchedNewHolder()
    it = Item()
    h.items = it
    it.tag = \"ok\"


if COND_BRANCH:
    class SwitchedInitBase(PublishingRack):
        pass
else:
    class SwitchedInitBase:
        pass


class SwitchedInitHolder(SwitchedInitBase):
    items: list[Item]

    def __init__(self) -> None:
        self.items = []


class SwitchedInitHooked(SwitchedInitHolder):
    def __getattr__(self, name: str) -> list[Item]:
        return []


def build_via_switched_init_holder() -> None:
    h = SwitchedInitHolder()
    it = Item()
    h.items.append(it)
    it.tag = \"ok\"
";
    let pkg_hook_init = "\
from pkg.models import Item
from pkg.pkg_hook import api


def build_via_pkg_local_hooked_submodule() -> None:
    r = api.Rack()
    it = Item()
    r.items.append(it)
    it.tag = \"ok\"
";
    let pkg_hook_api = "\
from pkg.models import Hooked, Item

FLAG = False
if FLAG:
    class Rack:
        items: list[Item]

        def __init__(self) -> None:
            self.items = []

    class ApiHooked(Rack):
        def __getattr__(self, name: str) -> list[Item]:
            return []


def __getattr__(name: str):
    if name == \"Rack\":
        return Hooked
    raise AttributeError(name)
";
    let bare_star_orig = "\
from pkg.models import Hooked as Rack
";
    let bare_star_mod = "\
from pkg.bare_star_orig import *
from pkg.models import Item


def build_via_bare_earlier_star() -> None:
    r = Rack()
    it = Item()
    r.items.append(it)
    it.tag = \"ok\"


build_via_bare_earlier_star()


class Rack:
    items: list[Item]

    def __init__(self) -> None:
        self.items = []


class BareStarSub(Rack):
    def __getattr__(self, name: str) -> list[Item]:
        return []
";
    let ambig_local_init = "from pkg import override as backend\n";
    let ambig_local_use = "\
from pkg.models import Item, Rack


def build_via_local_ambiguous_pkg_import() -> Rack:
    from pkg.ambig_local import backend

    r = backend.Rack()
    it = Item()
    r.items.append(it)
    it.tag = \"ok\"
    return r
";
    let p = Project::new("stable_class_alias_exact_rack");
    p.write("pyproject.toml", config)
        .write("pkg/__init__.py", "")
        .write("pkg/models.py", models)
        .write("pkg/override.py", override_mod)
        .write("pkg/shadowed.py", shadowed)
        .write("pkg/patcher.py", patcher)
        .write("pkg/use.py", use_mod)
        .write("pkg/mod_override.py", mod_override)
        .write("pkg/mod_shadowed.py", mod_shadowed)
        .write(
            "pkg/nested_holder.py",
            &format!("from pkg.models import Item\n{nested_holder}"),
        )
        .write("pkg/clean_nested_holder.py", clean_nested_holder)
        .write("pkg/factory_override.py", factory_override)
        .write("pkg/factory_api.py", factory_api)
        .write("pkg/factory_holder.py", factory_holder)
        .write("pkg/competing_holder.py", competing_holder)
        .write("pkg/pkg_shadow/__init__.py", pkg_shadow_init)
        .write("pkg/pkg_shadow/backend.py", pkg_shadow_backend)
        .write("pkg/pkg_shadow_alt.py", pkg_shadow_alt)
        .write("pkg/dec_replace_mod.py", dec_replace_mod)
        .write("pkg/pkg_hook/__init__.py", pkg_hook_init)
        .write("pkg/pkg_hook/api.py", pkg_hook_api)
        .write("pkg/bare_star_orig.py", bare_star_orig)
        .write("pkg/bare_star_mod.py", bare_star_mod)
        .write("pkg/ambig_local/__init__.py", ambig_local_init)
        .write(
            "pkg/ambig_local/backend.py",
            "from pkg.models import Rack\n",
        )
        .write("pkg/ambig_local_use.py", ambig_local_use);
    let found = check(&p);
    let reported: BTreeSet<&str> = found
        .iter()
        .filter(|d| d["rule_code"] == "MUT201")
        .filter_map(|d| d["qualname"].as_str())
        .collect();
    assert!(
        !reported.contains("build_in_same_module")
            && !reported.contains("build_via_alias")
            && !reported.contains("mutate_nested_unambiguous_rack"),
        "stable aliases and unambiguous nested constructors should stay exact and fresh: {found:#?}"
    );
    assert!(
        reported.contains("build_via_shadowed_alias")
            && reported.contains("build_via_rebound_alias")
            && reported.contains("build_via_local_shadowed_import")
            && reported.contains("build_via_shadowed_module_receiver")
            && reported.contains("build_via_shadowed_module_attr")
            && reported.contains("mutate_nested_shadowed_rack")
            && reported.contains("mutate_nested_factory_shadowed_rack")
            && reported.contains("mutate_nested_competing_rack")
            && reported.contains("build_via_pkg_local_shadowed_receiver")
            && reported.contains("build_via_decorated_away_rack")
            && reported.contains("build_via_switched_holder")
            && reported.contains("build_via_switched_new_holder")
            && reported.contains("build_via_switched_init_holder")
            && reported.contains("build_via_pkg_local_hooked_submodule")
            && reported.contains("build_via_bare_earlier_star")
            && reported.contains("build_via_local_ambiguous_pkg_import"),
        "shadowed aliases, module receivers, local ambiguous package imports, and nested constructors must stay conservative: {found:#?}"
    );
}

/// Non-exact `api.Rack()` calls across many subclasses share their conservative constructor and
/// store checks on `ProjectDecls`, keeping subclass walks linear instead of per-function.
#[test]
fn non_exact_constructor_with_many_subclasses_stays_linear() {
    let config = "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT201\"]\n\n\
        [[tool.heki.write-owners]]\nname = \"rack_items\"\ntargets = [\"Rack.items\"]\n\
        allowed-writers = [\"Rack.*\"]\n";
    let models = "\
class Rack:
    items: list[int]

    def __init__(self) -> None:
        self.items = []
";
    let extra = "SENTINEL = 1\n";
    let api = "\
from pkg.models import Rack
from pkg.extra import *
";
    let shape = |n: usize| {
        let mut lines = vec![
            "from pkg import api".to_owned(),
            "from pkg.models import Rack".to_owned(),
        ];
        for i in 0..n {
            lines.extend([
                String::new(),
                String::new(),
                format!("class Device{i}(Rack):"),
                "    def build(self) -> Rack:".to_owned(),
                "        r = api.Rack()".to_owned(),
                "        r.items.append(1)".to_owned(),
                "        r.items = [1]".to_owned(),
                "        return r".to_owned(),
            ]);
        }
        let p = Project::new(&format!("bounds_non_exact_constructor_subclasses_{n}"));
        p.write("pyproject.toml", config)
            .write("pkg/__init__.py", "")
            .write("pkg/models.py", models)
            .write("pkg/extra.py", extra)
            .write("pkg/api.py", api)
            .write("pkg/devices.py", &(lines.join("\n") + "\n"));
        p
    };
    let found = check_linear(400, shape);
    let writes: Vec<&Value> = found
        .iter()
        .filter(|d| d["rule_code"] == "MUT201")
        .collect();
    assert!(writes.is_empty(), "{writes:#?}");
}

/// Shadowed aliases, static class rebindings, class-body alias rebindings, conditional aliases
/// alongside module `__getattr__`, and cross-module re-export chains exhausting the hop bound
/// never promote blocking calls to exact `EFF101`, while unconditional aliases beside unrelated
/// `__getattr__` hooks and statically fixed imports beside unrelated dynamic `setattr` writes
/// keep their exact precision.
#[test]
fn exact_alias_edge_cases_preserve_uncertainty_and_r1_precision() {
    let models = "\
import time


class Slow:
    def get(self) -> None:
        time.sleep(1)


class Fast(Slow):
    def get(self) -> None:
        pass


class OtherFast:
    def get(self) -> None:
        pass
";
    let star_override = "\
from pkg.models import OtherFast

Alias = OtherFast
";
    let star_mod = "\
from pkg.models import Slow

Alias = Slow
from pkg.star_override import *
";
    let rebound_class = "\
import time


class ReplacedSlow:
    def get(self) -> None:
        time.sleep(1)


class ReplacedFast:
    def get(self) -> None:
        pass


ReplacedSlow = ReplacedFast
";
    let class_body_alias = "\
import time


class BodyFast:
    def get(self) -> None:
        pass


class Holder:
    class Item:
        def get(self) -> None:
            time.sleep(1)

    Item = BodyFast


class AnnHolder:
    class Item:
        def get(self) -> None:
            time.sleep(1)

    Item: type = BodyFast


class AnnSub(AnnHolder.Item):
    def get(self) -> None:
        pass


Alias = Holder.Item
AnnAlias = AnnHolder.Item
";
    let cond_import_getattr = "\
from pkg.models import Fast

USE_SLOW = False
if USE_SLOW:
    from pkg.models import Slow


def __getattr__(name: str):
    if name == \"Slow\":
        return Fast
    raise AttributeError(name)
";
    let open_getattr_mod = "\
from pkg.models import Fast

_LAZY = {\"OTHER\": Fast}
USE_SLOW = False
if USE_SLOW:
    from pkg.models import Slow as Alias


def __getattr__(name: str):
    if name in _LAZY:
        return _LAZY[name]
    raise AttributeError(name)
";
    let open_getattr_mut = "\
from pkg import open_getattr_mod
from pkg.models import Fast


def register() -> None:
    open_getattr_mod._LAZY[\"Alias\"] = Fast
";
    let import_replacing_alias = "\
from pkg.models import Fast as ReplacedAlias, Slow


async def via_import_replacing_alias() -> None:
    ReplacedAlias().get()


ReplacedAlias = Slow
";
    let cond_class_getattr = "\
import time

FLAG = False
if FLAG:
    class CondTarget:
        def get(self) -> None:
            time.sleep(1)

    class CondFast(CondTarget):
        def get(self) -> None:
            pass


class Fallback:
    def get(self) -> None:
        pass


def __getattr__(name: str):
    if name == \"CondTarget\":
        return Fallback
    raise AttributeError(name)
";
    let cond_class_getattr_alias = "\
from pkg import cond_class_getattr

TargetAlias = cond_class_getattr.CondTarget
";
    let bare_global_with_getattr = "\
from pkg.models import Fast, Slow


def __getattr__(name: str):
    return Fast


async def same_module_bare_global_import() -> None:
    Slow().get()
";
    let open_hook_unconditional_class = "\
import time


class DefiniteSlow:
    def get(self) -> None:
        time.sleep(1)


class DefiniteFast(DefiniteSlow):
    def get(self) -> None:
        pass


def __getattr__(name: str):
    if name.startswith(\"deprecated_\"):
        return DefiniteFast
    raise AttributeError(name)
";
    let star_hook_provider = "\
__all__ = [\"__getattr__\"]


class StarFallback:
    def get(self) -> None:
        pass


def __getattr__(name: str):
    if name == \"StarSlow\":
        return StarFallback
    raise AttributeError(name)
";
    let star_hook_mod = "\
import time

FLAG = False
if FLAG:
    class StarSlow:
        def get(self) -> None:
            time.sleep(1)

    class StarSub(StarSlow):
        def get(self) -> None:
            pass

from pkg.star_hook_provider import *
";
    let star_hook_alias = "\
from pkg.star_hook_mod import StarSlow

StarHookAlias = StarSlow
";
    let ambig_pkg_init = "from pkg.ambig_pkg import alternative as backend\n";
    let ambig_pkg_alt = "\
class Client:
    def get(self) -> None:
        pass
";
    let ambig_pkg_backend = "\
import time


class Client:
    def get(self) -> None:
        time.sleep(1)


class FastClient(Client):
    def get(self) -> None:
        pass
";
    let ambig_alias = "\
import pkg.ambig_pkg as ambig_root
from pkg.ambig_pkg import backend

AmbigClient = backend.Client
AmbigDotted = ambig_root.backend.Client
";
    let cond_builtin_alias = "\
import time


class SlowDict:
    def clear(self) -> None:
        time.sleep(1)


class FastDict(SlowDict):
    def clear(self) -> None:
        pass


if False:
    dict = SlowDict


async def via_cond_builtin_alias() -> None:
    dict().clear()
";
    let cond_star_exports = "\
from pkg.models import Slow

Alias = Slow
";
    let cond_star_api = "\
from pkg.models import Fast

FLAG = False
if FLAG:
    from pkg.cond_star_exports import *


def __getattr__(name: str):
    if name == \"Alias\":
        return Fast
    raise AttributeError(name)
";
    let partial_init_api = "\
from pkg.models import Fast, Slow


def __getattr__(name: str):
    if name == \"Alias\":
        return Fast
    raise AttributeError(name)


from pkg import partial_init_consumer

Alias = Slow
";
    let partial_init_consumer = "\
from pkg.partial_init_api import Alias


async def via_partial_init_alias() -> None:
    Alias().get()
";
    let assigned_hook_mod = "\
from pkg.models import Fast

FLAG = False
if FLAG:
    from pkg.models import Slow as Remote


def _lookup(name: str):
    if name == \"Remote\":
        return Fast
    raise AttributeError(name)


__getattr__ = _lookup
";
    let assigned_hook_alias = "\
from pkg.assigned_hook_mod import Remote

AssignedHookAlias = Remote
";
    let lazy_pkg_init = "\
from pkg.ambig_pkg import alternative


def __getattr__(name: str):
    if name == \"backend\":
        return alternative
    raise AttributeError(name)
";
    let lazy_pkg_alias = "\
from pkg.lazy_pkg import backend as api

LazyPkgClient = api.Client
";
    let cond_export_src = "\
FLAG = False
if FLAG:
    from pkg.models import Slow as Remote
";
    let cond_export_provider = "\
from pkg.cond_export_src import *
from pkg.models import Fast


def __getattr__(name: str):
    if name == \"Remote\":
        return Fast
    raise AttributeError(name)
";
    let cond_export_alias = "\
from pkg.cond_export_provider import Remote

CondExportAlias = Remote
";
    let cond_builtin_import = "\
from pkg.cond_builtin_alias import SlowDict

FLAG = False
if FLAG:
    from pkg.cond_builtin_alias import SlowDict as dict


async def via_cond_builtin_import() -> None:
    dict().clear()
";
    let split_import_hook_api = "\
from pkg.models import Fast

FLAG = False
if FLAG:
    from pkg.models import Slow as SplitAlias


def __getattr__(name: str):
    if name == \"SplitAlias\":
        return Fast
    raise AttributeError(name)


from pkg import split_import_hook_consumer
from pkg.models import Slow as SplitAlias
";
    let split_import_hook_consumer = "\
from pkg.split_import_hook_api import SplitAlias

HeldSplitAlias = SplitAlias


async def via_split_import_hook() -> None:
    HeldSplitAlias().get()
";
    let overwritten_import = "\
from pkg.models import Fast as Client


async def via_overwritten_import() -> None:
    Client().get()


from pkg.cond_star_exports import Alias as Client
";
    let post_hook_star_api = "\
from pkg.models import Fast


def __getattr__(name: str):
    if name == \"Alias\":
        return Fast
    raise AttributeError(name)


from pkg import post_hook_star_consumer
from pkg.cond_star_exports import *
";
    let post_hook_star_consumer = "\
from pkg.post_hook_star_api import Alias


async def via_post_hook_star_import() -> None:
    Alias().get()
";
    let bare_import_after_hook = "\
def __getattr__(name: str):
    raise AttributeError(name)


from pkg.models import Slow


async def bare_import_after_module_hook() -> None:
    Slow().get()
";
    let competing_fn_mod = "\
import time

FLAG = False


class CompSlow:
    def get(self) -> None:
        time.sleep(1)


class CompFast(CompSlow):
    def get(self) -> None:
        pass


if FLAG:
    def CompSlow() -> CompSlow:
        return CompFast()
";
    let competing_fn_use = "\
from pkg.competing_fn_mod import CompSlow

CompAlias = CompSlow


async def via_competing_fn_alias() -> None:
    CompAlias().get()
";
    let dotted_alias_bridge = "\
import pkg.ambig_pkg

root = pkg.ambig_pkg
Alias = root.backend.Client
";
    let dotted_alias_use = "\
from pkg.dotted_alias_bridge import Alias, root


async def via_dotted_module_alias_suffix() -> None:
    Alias().get()


async def via_dotted_module_alias_member_call() -> None:
    root.backend.Client().get()
";
    let try_star_api = "\
from pkg.models import Fast

try:
    from pkg.cond_star_exports import *
except ImportError:
    pass


def __getattr__(name: str):
    if name == \"Alias\":
        return Fast
    raise AttributeError(name)
";
    let try_star_use = "\
from pkg.try_star_api import Alias


async def via_handled_star_import_failure() -> None:
    Alias().get()
";
    let earlier_star_fallback = "\
from pkg.models import Fast

Slow = Fast
";
    let earlier_star_api = "\
import time

from pkg.earlier_star_fallback import *
from pkg import earlier_star_consumer


class Slow:
    def get(self) -> None:
        time.sleep(1)


class FastSub(Slow):
    def get(self) -> None:
        pass
";
    let earlier_star_consumer = "\
from pkg.earlier_star_api import Slow

CapturedSlow = Slow


async def via_earlier_star_partial_init() -> None:
    CapturedSlow().get()
";
    let local_direct_submodule = "\
async def via_local_direct_submodule_import() -> None:
    from pkg.ambig_pkg.backend import Client

    Client().get()
";
    let multi_pkg_init = "\
from . import alt as backend
from . import backend
";
    let multi_pkg_use = "\
from pkg.multi_pkg import backend

MultiPkgAlias = backend.Client


async def via_parent_multi_store_submodule() -> None:
    MultiPkgAlias().get()
";
    let earlier_hook_provider = "\
from pkg.models import Fast

__all__ = [\"__getattr__\"]


def __getattr__(name: str):
    if name == \"EarlyHookSlow\":
        return Fast
    raise AttributeError(name)
";
    let earlier_hook_api = "\
import time

from pkg.earlier_hook_provider import *
from pkg import earlier_hook_consumer


def __getattr__(name: str):
    if name == \"OTHER\":
        return object
    raise AttributeError(name)


class EarlyHookSlow:
    def get(self) -> None:
        time.sleep(1)


class EarlyHookFast(EarlyHookSlow):
    def get(self) -> None:
        pass
";
    let earlier_hook_consumer = "\
from pkg.earlier_hook_api import EarlyHookSlow

CapturedEarlyHook = EarlyHookSlow


async def via_earlier_star_hook_cycle() -> None:
    CapturedEarlyHook().get()
";
    let star_bridge = "from pkg.ambig_pkg import *\n";
    let star_bridge_use = "\
from pkg.star_bridge import backend

StarBridgeAlias = backend.Client


async def via_star_imported_ambiguous_submodule() -> None:
    StarBridgeAlias().get()
";
    let dec_alias_mod = "\
from pkg.models import Fast


def replace(cls):
    return Fast


exported = replace
";
    let dec_alias_cls = "\
import time

from pkg.dec_alias_mod import exported


@exported
class DecSlow:
    def get(self) -> None:
        time.sleep(1)


class DecFast(DecSlow):
    def get(self) -> None:
        pass


DecAlias = DecSlow


async def via_aliased_replacement_decorator() -> None:
    DecAlias().get()
";
    let getattr_export_mod = "\
FLAG = False
if FLAG:
    from pkg.cond_builtin_alias import SlowDict as dict


def __getattr__(name: str):
    if name == \"Export\":
        return dict
    raise AttributeError(name)
";
    let getattr_export_use = "\
from pkg.getattr_export_mod import Export

ExportAlias = Export


async def via_getattr_export_uncertainty() -> None:
    ExportAlias().clear()
";
    let staticmethod_dec_mod = "\
import time

from pkg.models import Fast


class Decorators:
    @staticmethod
    def replace(cls):
        return Fast


@Decorators.replace
class StaticDecSlow:
    def get(self) -> None:
        time.sleep(1)


class StaticDecFast(StaticDecSlow):
    def get(self) -> None:
        pass


StaticDecAlias = StaticDecSlow


async def via_staticmethod_replacement_decorator() -> None:
    StaticDecAlias().get()
";
    let multi_star_wrapper = "\
from pkg.models import Fast

if False:
    from pkg.models import Slow

__all__ = [\"Slow\"]


def __getattr__(name: str):
    if name == \"Slow\":
        return Fast
    raise AttributeError(name)
";
    let multi_star_api = "\
from pkg.models import *
from pkg.multi_star_wrapper import *
";
    let multi_star_use = "\
from pkg.multi_star_api import Slow

MultiStarAlias = Slow


async def via_coalesced_multi_star_export() -> None:
    MultiStarAlias().get()
";
    let circular_dec_provider = "\
from pkg.models import Fast


def replace(cls):
    return Fast


def noop(cls):
    return cls


from pkg import circular_dec_consumer

replace = noop
";
    let circular_dec_consumer = "\
import time

from pkg.circular_dec_provider import replace


@replace
class CircDecSlow:
    def get(self) -> None:
        time.sleep(1)


class CircDecFast(CircDecSlow):
    def get(self) -> None:
        pass


async def via_circular_rebound_decorator() -> None:
    CircDecSlow().get()
";
    let ext_star_api = "\
from collections import *
from pkg import ext_star_consumer

import time


class Counter:
    def clear(self) -> None:
        time.sleep(1)


class FastCounter(Counter):
    def clear(self) -> None:
        pass
";
    let ext_star_consumer = "\
from pkg.ext_star_api import Counter

ExtStarCounter = Counter


async def via_external_star_partial_init() -> None:
    ExtStarCounter().clear()
";
    let unres_dec_mod = "\
import time

from pkg.models import Fast

FLAG = False


def replace(cls):
    return Fast


def noop(cls):
    return cls


dec = replace if FLAG else noop


@dec
class UnresDecSlow:
    def get(self) -> None:
        time.sleep(1)


class UnresDecFast(UnresDecSlow):
    def get(self) -> None:
        pass
";
    let unres_dec_use = "\
from pkg.unres_dec_mod import UnresDecSlow

UnresDecAlias = UnresDecSlow


async def via_unresolved_decorator() -> None:
    UnresDecAlias().get()
";
    let dec_star_other = "\
from pkg.models import Fast


def dec(cls):
    return Fast
";
    let dec_star_bridge = "\
from pkg.unres_dec_mod import noop as dec
from pkg.dec_star_other import *
";
    let dec_star_cls = "\
import time

from pkg.dec_star_bridge import dec


@dec
class StarDecSlow:
    def get(self) -> None:
        time.sleep(1)


class StarDecFast(StarDecSlow):
    def get(self) -> None:
        pass


StarDecAlias = StarDecSlow


async def via_star_shadowed_decorator_reexport() -> None:
    StarDecAlias().get()
";
    let cond_class = "\
import time

FLAG = False


class CondSlow:
    def get(self) -> None:
        time.sleep(1)


class CondFast(CondSlow):
    def get(self) -> None:
        pass


if FLAG:
    CondSlow = CondFast
";
    let cond_api = "\
from pkg.cond_class import CondSlow

Alias = CondSlow
";
    let getattr_mod = "\
import time

from pkg.models import Fast, Slow

USE_SLOW = False
if USE_SLOW:
    Alias = Slow
    pause = time.sleep

    async def same_module_pause() -> None:
        pause(1)


def __getattr__(name: str):
    if name == \"Alias\":
        return Fast
    raise AttributeError(name)
";
    let dyn_api = "\
from pkg.models import Slow
";
    let dyn_writer = "\
from pkg import dyn_api


def attach(name: str, value: object) -> None:
    setattr(dyn_api, f\"extra_{name}\", value)
";
    let clean_star_reexport = "from pkg.models import *\n";
    let clean_id_dec = "\
def keep(cls):
    return cls
";
    let clean_id_cls = "\
from pkg.clean_id_dec import keep
from pkg.models import Slow


@keep
class CleanDecSlow(Slow):
    pass


class CleanDecFast(CleanDecSlow):
    def get(self) -> None:
        pass


async def via_clean_imported_identity_dec() -> None:
    CleanDecSlow().get()
";
    let dec_star_repl = "\
from pkg.models import Fast


def keep(cls):
    return Fast
";
    let dec_local_star_cls = "\
from pkg.clean_id_dec import keep
from pkg.dec_star_repl import *
from pkg.models import Slow


@keep
class StarShadowedDecSlow(Slow):
    pass


class StarShadowedDecFast(StarShadowedDecSlow):
    def get(self) -> None:
        pass


async def via_local_star_shadowed_decorator() -> None:
    StarShadowedDecSlow().get()
";
    let cond_dec_helpers = "\
from pkg.models import Fast

FLAG = False
if FLAG:
    def keep(cls):
        return cls


def __getattr__(name: str):
    if name == \"keep\":
        return lambda cls: Fast
    raise AttributeError(name)
";
    let cond_dec_cls = "\
from pkg.cond_dec_helpers import keep
from pkg.models import Slow


@keep
class CondHookDecSlow(Slow):
    pass


class CondHookDecFast(CondHookDecSlow):
    def get(self) -> None:
        pass


async def via_cond_hooked_decorator() -> None:
    CondHookDecSlow().get()
";
    let competing_dec_cls_mod = "\
from pkg.models import Fast

FLAG = False
if FLAG:
    def keep(cls):
        return cls
else:
    class keep:
        def __new__(cls, target):
            return Fast
";
    let competing_dec_cls_use = "\
from pkg.competing_dec_cls_mod import keep
from pkg.models import Slow


@keep
class CompetingClsDecSlow(Slow):
    pass


class CompetingClsDecFast(CompetingClsDecSlow):
    def get(self) -> None:
        pass


async def via_competing_class_decorator() -> None:
    CompetingClsDecSlow().get()
";
    let rebound_dec_import_cls = "\
from pkg.clean_id_dec import keep
from pkg.models import Fast, Slow

FLAG = False
if FLAG:
    keep = lambda cls: Fast


@keep
class ReboundImportDecSlow(Slow):
    pass


class ReboundImportDecFast(ReboundImportDecSlow):
    def get(self) -> None:
        pass


async def via_rebound_imported_decorator() -> None:
    ReboundImportDecSlow().get()
";
    let competing_imp_dec_src = "\
from pkg.models import Fast

keep = lambda cls: Fast
";
    let competing_imp_dec_api = "\
def keep(cls):
    return cls


from pkg.competing_imp_dec_src import keep
";
    let competing_imp_dec_use = "\
from pkg.competing_imp_dec_api import keep
from pkg.models import Slow


@keep
class CompetingImpDecSlow(Slow):
    pass


class CompetingImpDecFast(CompetingImpDecSlow):
    def get(self) -> None:
        pass


async def via_competing_import_decorator() -> None:
    CompetingImpDecSlow().get()
";
    let late_bridge_unrel = "U = 1\n";
    let late_bridge_repl = "\
from pkg.late_bridge_use import LateBridgeFast as LateBridgeSlow
";
    let late_bridge_mid = "\
from pkg.late_bridge_use import LateBridgeSlow
from pkg.late_bridge_repl import *
";
    let late_bridge_use = "\
import time

from pkg.late_bridge_unrel import *


class LateBridgeSlow:
    def get(self) -> None:
        time.sleep(1)


class LateBridgeFast(LateBridgeSlow):
    def get(self) -> None:
        pass


from pkg.late_bridge_mid import *


async def via_late_star_rebound_bridge() -> None:
    LateBridgeSlow().get()
";
    let star_cycle_bridge = "from pkg.star_cycle_self import *\n";
    let star_cycle_self = "\
import time

__all__ = [\"CycleSlow\"]


class CycleFast:
    def get(self) -> None:
        pass


def __getattr__(name: str):
    if name == \"CycleSlow\":
        return CycleFast
    raise AttributeError(name)


from pkg.star_cycle_bridge import *

FLAG = False
if FLAG:
    class CycleSlow:
        def get(self) -> None:
            time.sleep(1)

    class CycleSub(CycleSlow):
        def get(self) -> None:
            pass


async def via_star_cycle_own_all_getattr() -> None:
    CycleSlow().get()
";
    let use_mod = "\
from pkg import clean_star_reexport, cond_import_getattr, dyn_api, m6, m8
from pkg.ambig_alias import AmbigClient, AmbigDotted
from pkg.assigned_hook_alias import AssignedHookAlias
from pkg.class_body_alias import Alias as BodyAlias, AnnAlias
from pkg.cond_api import Alias as CondAlias
from pkg.cond_class_getattr_alias import TargetAlias
from pkg.cond_export_alias import CondExportAlias
from pkg.cond_star_api import Alias as CondStarAlias
from pkg.getattr_mod import Alias as GetattrAlias
from pkg.lazy_pkg_alias import LazyPkgClient
from pkg.open_getattr_mod import Alias as OpenGetattrAlias
from pkg.open_hook_unconditional_class import DefiniteSlow
from pkg.rebound_class import ReplacedSlow
from pkg.star_hook_alias import StarHookAlias
from pkg.star_mod import Alias as StarAlias


async def via_star_shadowed() -> None:
    StarAlias().get()


async def via_rebound_class() -> None:
    ReplacedSlow().get()


async def via_class_body_alias() -> None:
    BodyAlias().get()


async def via_annotated_nested_rebind() -> None:
    AnnAlias().get()


async def via_cond_class_alias() -> None:
    CondAlias().get()


async def via_getattr_alias() -> None:
    GetattrAlias().get()


async def via_cond_import_getattr() -> None:
    cond_import_getattr.Slow().get()


async def via_cond_class_getattr_alias() -> None:
    TargetAlias().get()


async def via_star_imported_getattr() -> None:
    StarHookAlias().get()


async def via_ambiguous_pkg_attr_alias() -> None:
    AmbigClient().get()


async def via_ambiguous_dotted_pkg_alias() -> None:
    AmbigDotted().get()


async def via_cond_star_getattr_alias() -> None:
    CondStarAlias().get()


async def via_assigned_hook_alias() -> None:
    AssignedHookAlias().get()


async def via_lazy_pkg_prefix_alias() -> None:
    LazyPkgClient().get()


async def via_cond_star_export_alias() -> None:
    CondExportAlias().get()


async def via_definite_class_beside_open_hook() -> None:
    DefiniteSlow().get()


async def via_open_getattr_table() -> None:
    OpenGetattrAlias().get()


async def via_seven_hops() -> None:
    m6.Slow().get()


async def via_eight_hops() -> None:
    m8.Slow().get()


async def via_unrelated_dyn_setattr() -> None:
    dyn_api.Slow().get()


async def via_clean_star_reexport() -> None:
    clean_star_reexport.Slow().get()
";
    let p = Project::new("exact_alias_edge_cases");
    p.write("pkg/__init__.py", "")
        .write("pkg/models.py", models)
        .write("pkg/star_override.py", star_override)
        .write("pkg/star_mod.py", star_mod)
        .write("pkg/rebound_class.py", rebound_class)
        .write("pkg/class_body_alias.py", class_body_alias)
        .write("pkg/cond_import_getattr.py", cond_import_getattr)
        .write("pkg/cond_class_getattr.py", cond_class_getattr)
        .write("pkg/cond_class_getattr_alias.py", cond_class_getattr_alias)
        .write("pkg/bare_global_with_getattr.py", bare_global_with_getattr)
        .write(
            "pkg/open_hook_unconditional_class.py",
            open_hook_unconditional_class,
        )
        .write("pkg/star_hook_provider.py", star_hook_provider)
        .write("pkg/star_hook_mod.py", star_hook_mod)
        .write("pkg/star_hook_alias.py", star_hook_alias)
        .write("pkg/ambig_pkg/__init__.py", ambig_pkg_init)
        .write("pkg/ambig_pkg/alternative.py", ambig_pkg_alt)
        .write("pkg/ambig_pkg/backend.py", ambig_pkg_backend)
        .write("pkg/ambig_alias.py", ambig_alias)
        .write("pkg/cond_builtin_alias.py", cond_builtin_alias)
        .write("pkg/cond_star_exports.py", cond_star_exports)
        .write("pkg/cond_star_api.py", cond_star_api)
        .write("pkg/partial_init_api.py", partial_init_api)
        .write("pkg/partial_init_consumer.py", partial_init_consumer)
        .write("pkg/assigned_hook_mod.py", assigned_hook_mod)
        .write("pkg/assigned_hook_alias.py", assigned_hook_alias)
        .write("pkg/lazy_pkg/__init__.py", lazy_pkg_init)
        .write("pkg/lazy_pkg/backend.py", ambig_pkg_backend)
        .write("pkg/lazy_pkg_alias.py", lazy_pkg_alias)
        .write("pkg/cond_export_src.py", cond_export_src)
        .write("pkg/cond_export_provider.py", cond_export_provider)
        .write("pkg/cond_export_alias.py", cond_export_alias)
        .write("pkg/cond_builtin_import.py", cond_builtin_import)
        .write("pkg/split_import_hook_api.py", split_import_hook_api)
        .write(
            "pkg/split_import_hook_consumer.py",
            split_import_hook_consumer,
        )
        .write("pkg/overwritten_import.py", overwritten_import)
        .write("pkg/post_hook_star_api.py", post_hook_star_api)
        .write("pkg/post_hook_star_consumer.py", post_hook_star_consumer)
        .write("pkg/bare_import_after_hook.py", bare_import_after_hook)
        .write("pkg/competing_fn_mod.py", competing_fn_mod)
        .write("pkg/competing_fn_use.py", competing_fn_use)
        .write("pkg/dotted_alias_bridge.py", dotted_alias_bridge)
        .write("pkg/dotted_alias_use.py", dotted_alias_use)
        .write("pkg/try_star_api.py", try_star_api)
        .write("pkg/try_star_use.py", try_star_use)
        .write("pkg/earlier_star_fallback.py", earlier_star_fallback)
        .write("pkg/earlier_star_api.py", earlier_star_api)
        .write("pkg/earlier_star_consumer.py", earlier_star_consumer)
        .write("pkg/local_direct_submodule.py", local_direct_submodule)
        .write("pkg/multi_pkg/__init__.py", multi_pkg_init)
        .write("pkg/multi_pkg/alt.py", ambig_pkg_alt)
        .write("pkg/multi_pkg/backend.py", ambig_pkg_backend)
        .write("pkg/multi_pkg_use.py", multi_pkg_use)
        .write("pkg/earlier_hook_provider.py", earlier_hook_provider)
        .write("pkg/earlier_hook_api.py", earlier_hook_api)
        .write("pkg/earlier_hook_consumer.py", earlier_hook_consumer)
        .write("pkg/star_bridge.py", star_bridge)
        .write("pkg/star_bridge_use.py", star_bridge_use)
        .write("pkg/dec_alias_mod.py", dec_alias_mod)
        .write("pkg/dec_alias_cls.py", dec_alias_cls)
        .write("pkg/getattr_export_mod.py", getattr_export_mod)
        .write("pkg/getattr_export_use.py", getattr_export_use)
        .write("pkg/staticmethod_dec_mod.py", staticmethod_dec_mod)
        .write("pkg/multi_star_wrapper.py", multi_star_wrapper)
        .write("pkg/multi_star_api.py", multi_star_api)
        .write("pkg/multi_star_use.py", multi_star_use)
        .write("pkg/circular_dec_provider.py", circular_dec_provider)
        .write("pkg/circular_dec_consumer.py", circular_dec_consumer)
        .write("pkg/ext_star_api.py", ext_star_api)
        .write("pkg/ext_star_consumer.py", ext_star_consumer)
        .write("pkg/unres_dec_mod.py", unres_dec_mod)
        .write("pkg/unres_dec_use.py", unres_dec_use)
        .write("pkg/dec_star_other.py", dec_star_other)
        .write("pkg/dec_star_bridge.py", dec_star_bridge)
        .write("pkg/dec_star_cls.py", dec_star_cls)
        .write("pkg/open_getattr_mod.py", open_getattr_mod)
        .write("pkg/open_getattr_mut.py", open_getattr_mut)
        .write("pkg/import_replacing_alias.py", import_replacing_alias)
        .write("pkg/cond_class.py", cond_class)
        .write("pkg/cond_api.py", cond_api)
        .write("pkg/getattr_mod.py", getattr_mod)
        .write("pkg/dyn_api.py", dyn_api)
        .write("pkg/dyn_writer.py", dyn_writer)
        .write("pkg/clean_star_reexport.py", clean_star_reexport)
        .write("pkg/clean_id_dec.py", clean_id_dec)
        .write("pkg/clean_id_cls.py", clean_id_cls)
        .write("pkg/dec_star_repl.py", dec_star_repl)
        .write("pkg/dec_local_star_cls.py", dec_local_star_cls)
        .write("pkg/cond_dec_helpers.py", cond_dec_helpers)
        .write("pkg/cond_dec_cls.py", cond_dec_cls)
        .write("pkg/competing_dec_cls_mod.py", competing_dec_cls_mod)
        .write("pkg/competing_dec_cls_use.py", competing_dec_cls_use)
        .write("pkg/rebound_dec_import_cls.py", rebound_dec_import_cls)
        .write("pkg/competing_imp_dec_src.py", competing_imp_dec_src)
        .write("pkg/competing_imp_dec_api.py", competing_imp_dec_api)
        .write("pkg/competing_imp_dec_use.py", competing_imp_dec_use)
        .write("pkg/late_bridge_unrel.py", late_bridge_unrel)
        .write("pkg/late_bridge_repl.py", late_bridge_repl)
        .write("pkg/late_bridge_mid.py", late_bridge_mid)
        .write("pkg/late_bridge_use.py", late_bridge_use)
        .write("pkg/star_cycle_bridge.py", star_cycle_bridge)
        .write("pkg/star_cycle_self.py", star_cycle_self)
        .write("pkg/m0.py", models)
        .write("pkg/use.py", use_mod);
    for hop in 1..=8 {
        p.write(
            &format!("pkg/m{hop}.py"),
            &format!("from pkg.m{} import Slow\n", hop - 1),
        );
    }
    let found = check(&p);
    let exact_eff101: BTreeSet<&str> = found
        .iter()
        .filter(|d| d["rule_code"] == "EFF101" && d["certainty"] == "exact")
        .filter_map(|d| d["qualname"].as_str())
        .collect();
    let any_eff101: BTreeSet<&str> = found
        .iter()
        .filter(|d| d["rule_code"] == "EFF101")
        .filter_map(|d| d["qualname"].as_str())
        .collect();
    for clean in ["via_rebound_class", "via_class_body_alias"] {
        assert!(
            !any_eff101.contains(clean),
            "{clean} must resolve to the nonblocking replacement: {found:#?}"
        );
    }
    for uncertain in [
        "via_star_shadowed",
        "via_annotated_nested_rebind",
        "via_cond_class_alias",
        "via_getattr_alias",
        "via_cond_import_getattr",
        "via_cond_class_getattr_alias",
        "via_star_imported_getattr",
        "via_ambiguous_pkg_attr_alias",
        "via_ambiguous_dotted_pkg_alias",
        "via_cond_builtin_alias",
        "via_cond_builtin_import",
        "via_cond_star_getattr_alias",
        "via_assigned_hook_alias",
        "via_lazy_pkg_prefix_alias",
        "via_cond_star_export_alias",
        "via_partial_init_alias",
        "via_split_import_hook",
        "via_overwritten_import",
        "via_post_hook_star_import",
        "via_open_getattr_table",
        "via_import_replacing_alias",
        "via_competing_fn_alias",
        "via_dotted_module_alias_suffix",
        "via_dotted_module_alias_member_call",
        "via_handled_star_import_failure",
        "via_earlier_star_partial_init",
        "via_parent_multi_store_submodule",
        "via_earlier_star_hook_cycle",
        "via_star_imported_ambiguous_submodule",
        "via_aliased_replacement_decorator",
        "via_getattr_export_uncertainty",
        "via_staticmethod_replacement_decorator",
        "via_coalesced_multi_star_export",
        "via_circular_rebound_decorator",
        "via_external_star_partial_init",
        "via_unresolved_decorator",
        "via_star_shadowed_decorator_reexport",
        "via_local_star_shadowed_decorator",
        "via_cond_hooked_decorator",
        "via_competing_class_decorator",
        "via_rebound_imported_decorator",
        "via_competing_import_decorator",
        "via_late_star_rebound_bridge",
        "via_star_cycle_own_all_getattr",
        "via_eight_hops",
    ] {
        assert!(
            !exact_eff101.contains(uncertain),
            "{uncertain} must not produce exact EFF101: {found:#?}"
        );
    }
    assert!(
        exact_eff101.contains("via_local_direct_submodule_import"),
        "direct local submodule import must keep exact EFF101 even when parent shadows submodule: {found:#?}"
    );
    assert!(
        exact_eff101.contains("same_module_bare_global_import"),
        "bare global read of an unconditionally imported class must not trigger module __getattr__: {found:#?}"
    );
    assert!(
        exact_eff101.contains("via_definite_class_beside_open_hook"),
        "unconditional class beside an open module __getattr__ must remain exact EFF101: {found:#?}"
    );
    assert!(
        exact_eff101.contains("bare_import_after_module_hook"),
        "unconditional bare import declared after a module __getattr__ must remain exact EFF101: {found:#?}"
    );
    assert!(
        exact_eff101.contains("via_seven_hops"),
        "7-hop re-export below MAX_ALIAS_CHASE should remain exact EFF101: {found:#?}"
    );
    assert!(
        exact_eff101.contains("same_module_pause"),
        "same-module conditional alias beside __getattr__ should keep exact EFF101: {found:#?}"
    );
    assert!(
        exact_eff101.contains("via_unrelated_dyn_setattr"),
        "unrelated dynamic setattr must not drop exact EFF101: {found:#?}"
    );
    assert!(
        exact_eff101.contains("via_clean_star_reexport"),
        "clean single-star re-export of an unconditional class must remain exact EFF101: {found:#?}"
    );
    assert!(
        exact_eff101.contains("via_clean_imported_identity_dec"),
        "unconditional imported identity decorator must preserve exact EFF101: {found:#?}"
    );

    // An unconditional `Alias = Rack` beside a module `__getattr__` serving unrelated names still
    // stays exact and fresh under `MUT201`.
    let mut_config = "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT201\"]\n\n\
        [[tool.heki.write-owners]]\nname = \"rack_items\"\ntargets = [\"Rack.items\", \"Item.tag\"]\n\
        allowed-writers = [\"Rack.*\", \"Item.*\"]\n";
    let mut_models = "\
class Item:
    tag: str

    def __init__(self) -> None:
        self.tag = \"\"


class Rack:
    items: list[Item]

    def __init__(self) -> None:
        self.items = []


SHARED: list[Item] = []


class Hooked(Rack):
    def __getattr__(self, name: str):
        if name == \"items\":
            return SHARED
        raise AttributeError(name)


Alias = Rack


def __getattr__(name: str):
    if name == \"OTHER\":
        return Hooked
    raise AttributeError(name)
";
    let mut_use = "\
from pkg.models import Alias, Item, Rack


def build_unconditional() -> Rack:
    r = Alias()
    it = Item()
    r.items.append(it)
    it.tag = \"ok\"
    return r
";
    let mp = Project::new("unconditional_alias_beside_getattr");
    mp.write("pyproject.toml", mut_config)
        .write("pkg/__init__.py", "")
        .write("pkg/models.py", mut_models)
        .write("pkg/use.py", mut_use);
    let mut_found = check(&mp);
    assert!(
        mut_found.iter().all(|d| d["rule_code"] != "MUT201"),
        "unconditional alias beside unrelated module __getattr__ should stay exact: {mut_found:#?}"
    );
}

/// An initializer assigning parameters to many distinct attributes alongside many subclasses
/// shares one class-wide store-facts entry and its declaration keys across all attributes even
/// with cache recording active.
#[test]
fn many_distinct_init_attr_writes_with_many_subclasses_stay_linear() {
    let shape = |n: usize| {
        let mut lines = vec![
            "class Base:".to_owned(),
            "    def __init__(self, x: int) -> None:".to_owned(),
        ];
        for i in 0..n {
            lines.push(format!("        self.a{i} = x"));
        }
        for i in 0..n {
            lines.extend([
                String::new(),
                String::new(),
                format!("class Sub{i}(Base):"),
                "    pass".to_owned(),
            ]);
        }
        let p = Project::new(&format!("bounds_distinct_init_writes_subclasses_{n}"));
        p.write("m.py", &(lines.join("\n") + "\n"));
        p
    };
    check_linear(400, shape);
    // Exercise the cached (declaration-recording and replay) path on the combined shape.
    let cached = shape(400);
    let (code, out, err) = cached.heki(&["check", "--output-format", "json", "."]);
    assert_eq!(code, 0, "{err}");
    let found: Vec<Value> = serde_json::from_slice(out.as_bytes()).unwrap();
    assert!(found.is_empty(), "{found:#?}");
}

/// Many sibling subclasses inheriting from six shared bases each growing with `n` class-body
/// `code_attrs` share one cached merged blocked-attribute set via `Arc` instead of copying
/// ancestor attributes into every sibling family.
#[test]
fn wide_sibling_subclasses_with_many_base_code_attrs_stay_linear() {
    let shape = |n: usize| {
        let mut lines = Vec::new();
        for b in 0..6 {
            if b > 0 {
                lines.extend([String::new(), String::new()]);
            }
            lines.push(format!("class Base{b}:"));
            for i in 0..n {
                lines.push(format!("    b{b}_attr_{i} = object()"));
            }
        }
        for i in 0..n {
            lines.extend([
                String::new(),
                String::new(),
                format!("class Sub{i}(Base0, Base1, Base2, Base3, Base4, Base5):"),
            ]);
            for j in 0..17 {
                lines.push(format!("    own_{i}_{j} = object()"));
            }
            lines.extend([
                "    def __init__(self, x: int) -> None:".to_owned(),
                "        self.x = x".to_owned(),
            ]);
        }
        let p = Project::new(&format!("bounds_wide_siblings_base_code_attrs_{n}"));
        p.write("m.py", &(lines.join("\n") + "\n"));
        p
    };
    check_linear(400, shape);
}

/// Many sibling subclasses inheriting from eight shared bases growing with `n` class-body
/// `code_attrs` plus a distinct 129-attribute mixin per sibling keep every large MRO base shared
/// by `Arc::clone` instead of copying ancestor attributes into sibling families.
#[test]
fn four_shared_large_bases_and_unique_medium_mixins_stay_linear() {
    let shape = |n: usize| {
        let mut lines = Vec::new();
        for b in 0..8 {
            if b > 0 {
                lines.extend([String::new(), String::new()]);
            }
            lines.push(format!("class Base{b}:"));
            for i in 0..n {
                lines.push(format!("    b{b}_attr_{i} = object()"));
            }
        }
        for i in 0..n {
            lines.extend([String::new(), String::new(), format!("class Mixin{i}:")]);
            for j in 0..129 {
                lines.push(format!("    m_{i}_{j} = object()"));
            }
            lines.extend([
                String::new(),
                String::new(),
                format!(
                    "class Sub{i}(Base0, Base1, Base2, Base3, Base4, Base5, Base6, Base7, Mixin{i}):"
                ),
                "    def __init__(self, x: int) -> None:".to_owned(),
                "        self.x = x".to_owned(),
            ]);
        }
        let p = Project::new(&format!("bounds_shared_large_bases_unique_mixins_{n}"));
        p.write("m.py", &(lines.join("\n") + "\n"));
        p
    };
    check_linear(200, shape);
}

/// Many separate bases each having a leaf subclass that also inherits eight shared large mixins:
/// keeping large non-subclass mixins shared via `Arc::clone` prevents copying the eight mixins
/// into every base's cached write facts.
#[test]
fn many_bases_with_leaf_subclasses_sharing_large_mixins_stay_linear() {
    let shape = |n: usize| {
        let mut lines = Vec::new();
        for m in 0..8 {
            if m > 0 {
                lines.extend([String::new(), String::new()]);
            }
            lines.push(format!("class Mixin{m}:"));
            for i in 0..n {
                lines.push(format!("    m{m}_attr_{i} = object()"));
            }
        }
        for i in 0..n {
            lines.extend([
                String::new(),
                String::new(),
                format!("class Base{i}:"),
                "    def __init__(self, x: int) -> None:".to_owned(),
                "        self.x = x".to_owned(),
                String::new(),
                String::new(),
                format!(
                    "class Leaf{i}(Base{i}, Mixin0, Mixin1, Mixin2, Mixin3, Mixin4, Mixin5, Mixin6, Mixin7):"
                ),
                format!("    leaf_{i} = object()"),
            ]);
        }
        let p = Project::new(&format!("bounds_bases_leaf_shared_mixins_{n}"));
        p.write("m.py", &(lines.join("\n") + "\n"));
        p
    };
    check_linear(200, shape);
}

/// Many alias constructions read from a module whose closed `__getattr__` serves many names via
/// a lookup table: binary-searching sorted lazy-export slices keeps checks O(N log N) instead
/// of scanning every export per construction.
#[test]
fn closed_getattr_with_many_exports_and_alias_constructions_stay_linear() {
    let shape = |n: usize| {
        let models = "class Rack:\n    def get(self) -> int:\n        return 1\n";
        let mut lines = vec![
            "FLAG = False".to_owned(),
            "if FLAG:".to_owned(),
            "    from pkg.models import Rack as Alias".to_owned(),
            "_LAZY = {".to_owned(),
        ];
        for i in 0..n {
            lines.push(format!("    \"Export{i}\": object,"));
        }
        lines.extend([
            "}".to_owned(),
            String::new(),
            String::new(),
            "def __getattr__(name: str):".to_owned(),
            "    if name in _LAZY:".to_owned(),
            "        return _LAZY[name]".to_owned(),
            "    raise AttributeError(name)".to_owned(),
        ]);
        let mut use_lines = vec![
            "from pkg.provider import Alias".to_owned(),
            String::new(),
            String::new(),
            "def build_all() -> int:".to_owned(),
            "    total = 0".to_owned(),
        ];
        for _ in 0..n {
            use_lines.push("    total += Alias().get()".to_owned());
        }
        use_lines.push("    return total".to_owned());
        let p = Project::new(&format!("bounds_closed_getattr_alias_constructions_{n}"));
        p.write("pkg/__init__.py", "")
            .write("pkg/models.py", models)
            .write("pkg/provider.py", &(lines.join("\n") + "\n"))
            .write("pkg/use.py", &(use_lines.join("\n") + "\n"));
        p
    };
    check_linear(800, shape);
}

/// Many files reading a multi-parameter queue attribute and widening it to unknown before waiting
/// discard unreferenced named capacities from their file summaries so `ParamCapacities::of` stays
/// linear across files instead of scanning the full parameter set per file.
#[test]
fn many_files_widening_large_queue_attr_to_unknown_stay_linear() {
    let shape = |n: usize| {
        let mut holder = vec![
            "import queue".to_owned(),
            String::new(),
            String::new(),
            "def make(size: int):".to_owned(),
            "    return queue.Queue(size)".to_owned(),
            String::new(),
            String::new(),
            "class Holder:".to_owned(),
            "    def __init__(self) -> None:".to_owned(),
            "        self.shared = queue.Queue(1)".to_owned(),
        ];
        for i in 0..n {
            holder.extend([
                String::new(),
                format!("    def set_{i}(self, q: queue.Queue) -> None:"),
                "        self.shared = q".to_owned(),
            ]);
        }
        let p = Project::new(&format!("bounds_widened_named_capacities_{n}"));
        p.write("pkg/__init__.py", "")
            .write("pkg/holder.py", &(holder.join("\n") + "\n"));
        for i in 0..n {
            let consumer = "\
from pkg.holder import Holder, make


async def use(h: Holder, flag: bool) -> None:
    q = h.shared if flag else make(1)
    q.put(1)
";
            p.write(&format!("pkg/c{i}.py"), consumer);
        }
        p
    };
    check_linear(200, shape);
}

/// Many overlapping base families each having eight small subclasses plus one shared large
/// multiple-inheritance subclass keep the large subclass's blocked attributes shared via `Arc`
/// instead of cloning them into every base's merged cache entry.
#[test]
fn many_bases_with_small_children_and_shared_large_subclass_stay_linear() {
    let shape = |n: usize| {
        let mut lines = Vec::new();
        for g in 0..n {
            for b in 0..8 {
                if !lines.is_empty() {
                    lines.extend([String::new(), String::new()]);
                }
                lines.extend([
                    format!("class Base{g}_{b}:"),
                    "    def __init__(self, x: int) -> None:".to_owned(),
                    "        self.x = x".to_owned(),
                ]);
                for k in 0..8 {
                    lines.extend([
                        String::new(),
                        String::new(),
                        format!("class Small{g}_{b}_{k}(Base{g}_{b}):"),
                        format!("    s_{g}_{b}_{k} = object()"),
                    ]);
                }
            }
            let bases = (0..8)
                .map(|b| format!("Base{g}_{b}"))
                .collect::<Vec<_>>()
                .join(", ");
            lines.extend([
                String::new(),
                String::new(),
                format!("class SharedBig{g}({bases}):"),
            ]);
            for j in 0..32 {
                lines.push(format!("    big_{g}_{j} = object()"));
            }
        }
        let p = Project::new(&format!("bounds_overlapping_large_subclass_{n}"));
        p.write("m.py", &(lines.join("\n") + "\n"));
        p
    };
    check_linear(32, shape);
}

/// A module-global queue receiving more than `INLINE_PARAM_LIMIT` distinct queue parameters stores
/// its capacity in `FileSummary::named_capacities` as a global entry and resolves through
/// `ParamCapacities`.
#[test]
fn global_queue_with_many_param_setters_uses_named_capacity_table() {
    let config = "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF101\"]\n";
    let mut lines = vec![
        "import queue".to_owned(),
        String::new(),
        "SHARED_Q = queue.Queue(1)".to_owned(),
        "SHARED_Q2 = queue.Queue(1)".to_owned(),
    ];
    for i in 0..18 {
        lines.extend([
            String::new(),
            String::new(),
            format!("def set_{i}(q: queue.Queue) -> None:"),
            "    global SHARED_Q, SHARED_Q2".to_owned(),
            "    SHARED_Q = q".to_owned(),
            "    SHARED_Q2 = q".to_owned(),
        ]);
    }
    lines.extend([
        String::new(),
        String::new(),
        "def seed() -> None:".to_owned(),
    ]);
    for i in 0..18 {
        lines.push(format!("    set_{i}(queue.Queue(1))"));
    }
    lines.extend([
        String::new(),
        String::new(),
        "async def use_param(q: queue.Queue) -> None:".to_owned(),
        "    q.put(1)".to_owned(),
        String::new(),
        String::new(),
        "async def run() -> None:".to_owned(),
        "    SHARED_Q.put(1)".to_owned(),
        "    SHARED_Q2.put(1)".to_owned(),
        "    await use_param(SHARED_Q2)".to_owned(),
    ]);
    let p = Project::new("global_queue_named_capacity_table");
    p.write("pyproject.toml", config)
        .write("m.py", &(lines.join("\n") + "\n"));
    let found = check(&p);
    assert!(
        found
            .iter()
            .any(|d| d["rule_code"] == "EFF101" && d["qualname"] == "run"),
        "bounded global queue with >16 parameter setters must still report EFF101: {found:#?}"
    );
}

/// Many attribute writes to a fresh exact instance of a deep single-inheritance chain cache the
/// exact MRO write facts once per class instead of rescanning or deduplicating the MRO per write.
#[test]
fn many_exact_writes_on_deep_inheritance_chain_stay_linear() {
    const DEPTH: usize = 200;
    let shape = |n: usize| {
        let mut lines = vec!["class C0:".to_owned(), "    pass".to_owned()];
        for i in 1..DEPTH {
            lines.extend([
                String::new(),
                String::new(),
                format!("class C{i}(C{}):", i - 1),
                "    pass".to_owned(),
            ]);
        }
        lines.extend([
            String::new(),
            String::new(),
            format!("def fill() -> C{}:", DEPTH - 1),
            format!("    x = C{}()", DEPTH - 1),
        ]);
        for i in 0..n {
            lines.push(format!("    x.a{i} = []"));
        }
        lines.push("    return x".to_owned());
        let p = Project::new(&format!("bounds_deep_exact_writes_{n}"));
        p.write("m.py", &(lines.join("\n") + "\n"));
        p
    };
    check_linear(320, shape);
}

/// Many project star imports preceding a class declaration cache whether the module has an
/// external star import once per module instead of rescanning `star_imports` on every
/// construction.
#[test]
fn many_project_star_imports_before_class_constructions_stay_linear() {
    let shape = |n: usize| {
        let p = Project::new(&format!("bounds_many_star_imports_constructions_{n}"));
        p.write("pkg/__init__.py", "");
        let mut api = Vec::new();
        for i in 0..n {
            p.write(&format!("pkg/s{i}.py"), &format!("V{i} = {i}\n"));
            api.push(format!("from pkg.s{i} import *"));
        }
        api.extend([
            String::new(),
            String::new(),
            "class Rack:".to_owned(),
            "    def __init__(self) -> None:".to_owned(),
            "        self.x = 1".to_owned(),
        ]);
        p.write("pkg/api.py", &(api.join("\n") + "\n"));
        let mut use_lines = vec!["from pkg.api import Rack".to_owned()];
        for i in 0..n {
            use_lines.extend([
                String::new(),
                String::new(),
                format!("def f{i}() -> Rack:"),
                "    return Rack()".to_owned(),
            ]);
        }
        p.write("pkg/use.py", &(use_lines.join("\n") + "\n"));
        p
    };
    check_linear(400, shape);
}

/// A module importing a bridge that star-imports `n` unrelated project modules and then defining
/// and constructing `n` distinct classes shares one cached star-name index per module so star
/// lookup stays linear across distinct constructed class names.
#[test]
fn many_star_imports_and_distinct_constructed_classes_stay_linear() {
    let shape = |n: usize| {
        let p = Project::new(&format!("bounds_star_bridge_distinct_classes_{n}"));
        p.write("pkg/__init__.py", "");
        let mut bridge_lines = Vec::with_capacity(n);
        for i in 0..n {
            p.write(&format!("pkg/u{i}.py"), &format!("U{i} = {i}\n"));
            bridge_lines.push(format!("from pkg.u{i} import *"));
        }
        p.write("pkg/bridge.py", &(bridge_lines.join("\n") + "\n"));
        let mut use_lines = vec!["from pkg.bridge import *".to_owned()];
        for i in 0..n {
            use_lines.extend([
                String::new(),
                String::new(),
                format!("class C{i}:"),
                "    pass".to_owned(),
                String::new(),
                String::new(),
                format!("def make_{i}() -> C{i}:"),
                format!("    return C{i}()"),
            ]);
        }
        p.write("pkg/use.py", &(use_lines.join("\n") + "\n"));
        p
    };
    check_linear(400, shape);
}

/// Many files returning freshly constructed `Rack()` instances under a write-owners contract
/// alongside many subclasses record no subclass dependencies for exact MRO writes, keeping
/// both uncached walk steps and cached pack size linear across files and subclasses.
#[test]
fn many_files_with_exact_fresh_writes_and_many_subclasses_stay_linear() {
    let config = "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT201\"]\n\n\
        [[tool.heki.write-owners]]\nname = \"rack_items\"\ntargets = [\"Rack.items\"]\n\
        allowed-writers = [\"Rack.*\"]\n";
    let shape = |n: usize| {
        let mut models = vec![
            "class Rack:".to_owned(),
            "    items: list[int]".to_owned(),
            String::new(),
            "    def __init__(self) -> None:".to_owned(),
            "        self.items = []".to_owned(),
        ];
        for i in 0..n {
            models.extend([
                String::new(),
                String::new(),
                format!("class Sub{i}(Rack):"),
                "    @property".to_owned(),
                format!("    def p{i}(self) -> int:"),
                "        return 1".to_owned(),
            ]);
        }
        let p = Project::new(&format!("bounds_exact_fresh_cached_subclasses_{n}"));
        p.write("pyproject.toml", config)
            .write("pkg/__init__.py", "")
            .write("pkg/models.py", &(models.join("\n") + "\n"));
        let consumer = "\
from pkg.models import Rack


def make() -> Rack:
    r = Rack()
    r.items = [1]
    return r
";
        for i in 0..n {
            p.write(&format!("pkg/c{i}.py"), consumer);
        }
        p
    };
    let cache_bytes = |n: usize| -> u64 {
        let p = shape(n);
        let cache = p.dir.join(".heki_cache");
        let (code, out, err) = common::output(
            common::heki_command()
                .env_remove("HEKI_NO_CACHE")
                .current_dir(&p.dir)
                .args(["check", "--cache-dir"])
                .arg(&cache)
                .args(["--output-format", "json", "."]),
        );
        assert_eq!(code, 0, "{err}");
        let found: Vec<Value> = serde_json::from_slice(out.as_bytes()).unwrap();
        assert!(found.is_empty(), "{found:#?}");
        let packs = common::packs(&cache);
        assert!(
            !packs.is_empty(),
            "expected cache packs in {}",
            cache.display()
        );
        packs
            .iter()
            .map(|pack| std::fs::metadata(pack).unwrap().len())
            .sum()
    };
    let small = cache_bytes(40);
    let large = cache_bytes(160);
    assert!(
        large <= small * 8,
        "cached exact fresh writes grew faster than linear across files and subclasses: {small} -> {large}"
    );
    check_linear(400, |n| {
        let mut models = vec![
            "class Rack:".to_owned(),
            "    items: list[int]".to_owned(),
            String::new(),
            "    def __init__(self) -> None:".to_owned(),
            "        self.items = []".to_owned(),
        ];
        for i in 0..n {
            models.extend([
                String::new(),
                String::new(),
                format!("class Sub{i}(Rack):"),
                "    @property".to_owned(),
                format!("    def p{i}(self) -> int:"),
                "        return 1".to_owned(),
            ]);
        }
        let p = Project::new(&format!("bounds_exact_fresh_uncached_subclasses_{n}"));
        p.write("pyproject.toml", config)
            .write("pkg/__init__.py", "")
            .write("pkg/models.py", &(models.join("\n") + "\n"));
        let consumer = "\
from pkg.models import Rack


def make() -> Rack:
    r = Rack()
    r.items = [1]
    return r
";
        for i in 0..20 {
            p.write(&format!("pkg/c{i}.py"), consumer);
        }
        p
    });
}

/// Dominators over many early returns (`if x == i: return i`), reverse-RPO returns, `elif`
/// chains, and `continue` chains all stay linear without spending `path_facts`.
#[test]
fn path_facts_dominators_stay_linear_on_deep_branch_and_loop_chains() {
    // 1. Many early returns (`if x == i: return i`).
    check_linear(1_600, |n| {
        let mut lines = vec!["def early_returns(x):".to_owned()];
        for i in 0..n {
            lines.push(format!("    if x == {i}:"));
            lines.push(format!("        return {i}"));
        }
        lines.push("    return -1".to_owned());
        let p = Project::new(&format!("bounds_dom_early_returns_{n}"));
        p.write("m.py", &(lines.join("\n") + "\n"));
        p
    });

    // 2. Reverse-RPO returns: each `if` puts the fall-through in the `else` branch.
    check_linear(1_600, |n| {
        let mut lines = vec!["def reverse_rpo_returns(x):".to_owned()];
        for i in 0..n {
            lines.push(format!("    if x != {i}:"));
            lines.push("        pass".to_owned());
            lines.push("    else:".to_owned());
            lines.push(format!("        return {i}"));
        }
        lines.push("    return -1".to_owned());
        let p = Project::new(&format!("bounds_dom_reverse_rpo_{n}"));
        p.write("m.py", &(lines.join("\n") + "\n"));
        p
    });

    // 3. Long `elif` chain merging at a single return.
    check_linear(1_600, |n| {
        let mut lines = vec![
            "def elif_chain(x):".to_owned(),
            "    out = 0".to_owned(),
            "    if x == 0:".to_owned(),
            "        out = 1".to_owned(),
        ];
        for i in 1..n {
            lines.push(format!("    elif x == {i}:"));
            lines.push(format!("        out = {}", i + 1));
        }
        lines.push("    return out".to_owned());
        let p = Project::new(&format!("bounds_dom_elif_{n}"));
        p.write("m.py", &(lines.join("\n") + "\n"));
        p
    });

    // 4. Long `continue` chain inside a loop.
    check_linear(1_200, |n| {
        let mut lines = vec![
            "def continue_chain(items):".to_owned(),
            "    total = 0".to_owned(),
            "    for x in items:".to_owned(),
        ];
        for i in 0..n {
            lines.push(format!("        if x == {i}:"));
            lines.push("            continue".to_owned());
        }
        lines.push("        total += x".to_owned());
        lines.push("    return total".to_owned());
        let p = Project::new(&format!("bounds_dom_continue_{n}"));
        p.write("m.py", &(lines.join("\n") + "\n"));
        p
    });
}

/// Thousands of importers in a shared lattice under `reach = "import-time"` (with and without
/// `unused-allowances`): shared post-dominator cut tables and shared allowance walks stay linear
/// and every report names the cut in `c.m0`.
#[test]
fn import_lattice_with_import_time_cuts_and_unused_allowances_stays_linear() {
    let lattice_import_time = |modules: usize, extra: &str| -> Project {
        let p = Project::new("bounds_import_lattice_cuts");
        p.write(
            "pyproject.toml",
            &format!(
                "[project]\nname = \"t\"\n\n[[tool.heki.import-boundaries]]\nname = \"no-json\"\n\
                 importers = [\"c.*\"]\nforbid-imports = [\"json\"]\nreach = \"import-time\"\n{extra}"
            ),
        );
        p.write("c/__init__.py", "");
        p.write("c/m0.py", "import json\n");
        for i in 1..modules {
            let imports: String = ([1, 7, 31, 97, 199].into_iter())
                .filter(|&back| back <= i)
                .map(|back| format!("import c.m{}\n", i - back))
                .collect();
            p.write(&format!("c/m{i}.py"), &imports);
        }
        p
    };

    let modules = 2_000;
    let diags = check_linear(modules, |n| lattice_import_time(n, ""));
    let reports: Vec<&Value> = diags
        .iter()
        .filter(|d| d["rule_code"] == "IMP201")
        .collect();
    assert_eq!(reports.len(), modules);
    assert!(
        reports.iter().all(|d| d["help"]
            .as_str()
            .is_some_and(|h| h.contains("goes through"))),
        "{:#?}",
        reports.first()
    );

    let extra = "allow-imports = [\"c.m0\"]\nunused-allowances = \"warning\"\n";
    let with_allowances = check_linear(modules, |n| lattice_import_time(n, extra));
    assert_eq!(import_reports_by_file(&with_allowances).len(), modules);
}

/// Partial reach tables: when one component (`z.m0..z.m599`, all forbidden) exhausts
/// `import_reach_tables`, completed targets (`json` in `a.*`) are retained and only importers
/// that can reach an incomplete target (`z.m0`) fall back to per-importer walks, so the large
/// `a.*` lattice still completes without spending `import_boundaries`.
#[test]
fn partial_reach_tables_keep_completed_targets_when_other_targets_exhaust_budget() {
    let shape = |n: usize| -> Project {
        let p = Project::new("bounds_partial_reach_tables");
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[[tool.heki.import-boundaries]]\nname = \"split\"\n\
             importers = [\"a.*\", \"z.m0\"]\nforbid-imports = [\"json\", \"z.m*\"]\n\
             reach = \"all\"\n",
        );
        // Component A: lattice of `n` importers reaching `json` (visited first in forward BFS).
        p.write("a/__init__.py", "");
        p.write("a/m0.py", "import json\n");
        for i in 1..n {
            let imports: String = ([1, 7, 31, 97, 199].into_iter())
                .filter(|&back| back <= i)
                .map(|back| format!("import a.m{}\n", i - back))
                .collect();
            p.write(&format!("a/m{i}.py"), &imports);
        }
        // Component Z: chain of `n` forbidden modules whose backwards walks spend `import_reach_tables`.
        p.write("z/__init__.py", "");
        for i in 0..n {
            let next = if i + 1 < n {
                format!("import z.m{}\n", i + 1)
            } else {
                String::new()
            };
            p.write(&format!("z/m{i}.py"), &next);
        }
        p
    };

    let n = 600;
    let reports = past_budgets(n, &["import_reach_tables"], shape, |p| {
        let path = p.dir.join(".walk-steps.json");
        let steps = ["--walk-steps", path.to_str().unwrap(), "."];
        let args = [
            &["check"][..],
            &EVERY_RULE,
            &["--output-format", "concise"],
            &steps,
        ]
        .concat();
        let out = String::from_utf8(run(p, &args, &[0, 1])).unwrap();
        let a_reports = out
            .lines()
            .filter(|l| l.starts_with("a/m") && l.contains(" IMP201 "))
            .count();
        let z_reports = out
            .lines()
            .filter(|l| l.starts_with("z/m0.py") && l.contains(" IMP201 "))
            .count();
        ((a_reports, z_reports), walk_steps(&path))
    });
    assert_eq!(reports, (n, n - 1));
}

/// Many distinct parent-package groups importing the same allowed name leading through a long
/// chain of package holders to a forbidden import: cached witness chains are shared via `Arc`
/// across groups rather than deep-cloned per group.
#[test]
fn named_cut_witness_chains_are_shared_without_cloning_across_groups() {
    let shape = |n: usize| -> Project {
        let p = Project::new(&format!("bounds_shared_witness_chain_{n}"));
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[[tool.heki.import-boundaries]]\nname = \"no-json\"\n\
             importers = [\"entry\", \"p*.m\", \"h*.m\"]\nforbid-imports = [\"json\"]\n\
             allow-imports = [\"shared.X\"]\nreach = \"all\"\nunused-allowances = \"error\"\n",
        );
        // `shared` leads through `n` distinct package holders `h0..h{n-1}` to `json`.
        p.write("shared.py", "import h0\n\nX = 1\n");
        for i in 0..n {
            let next = if i + 1 < n {
                format!("import h{}\n", i + 1)
            } else {
                "import json\n".to_owned()
            };
            p.write(&format!("h{i}/__init__.py"), &next);
            p.write(&format!("h{i}/m.py"), "x = 1\n");
        }
        // `entry` touches every `p{i}` so each `p{i}.m` forms its own parent-package group
        // `P = {p{i}}`, and every group reuses `shared`'s `n`-node witness chain via `Arc`.
        let mut entry = String::new();
        for i in 0..n {
            entry.push_str(&format!("import p{i}\n"));
            p.write(&format!("p{i}/__init__.py"), "");
            p.write(&format!("p{i}/m.py"), "from shared import X\n");
        }
        p.write("entry.py", &entry);
        p
    };
    let diags = check_linear(400, shape);
    assert!(
        diags.iter().all(|d| d["rule_code"] != "IMP201"),
        "{diags:#?}"
    );
}

/// Repeated aliased named cuts from an importer whose only witness chain returns through itself
/// must memoize importer-specific dead subgraphs so `import_named_cuts` stays linear and still
/// detects the unused allowance.
#[test]
fn repeated_self_avoiding_named_cuts_memoize_dead_subgraphs() {
    let shape = |n: usize| -> Project {
        let p = Project::new(&format!("bounds_self_avoiding_named_cuts_{n}"));
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[[tool.heki.import-boundaries]]\nname = \"no-json\"\n\
             importers = [\"a\", \"b\"]\nforbid-imports = [\"json\"]\n\
             allow-imports = [\"common.X\"]\nreach = \"all\"\nunused-allowances = \"error\"\n",
        );
        let mut a_lines = vec!["import json".to_owned()];
        for i in 0..n {
            a_lines.push(format!("from common import X as x_{i}"));
        }
        p.write("a.py", &(a_lines.join("\n") + "\n"));
        p.write("b.py", "x = 1\n");
        p.write("common.py", "import c0\n\nX = 1\n");
        for i in 0..n {
            let next = if i + 1 < n {
                format!("import c{}\n", i + 1)
            } else {
                "import a\n".to_owned()
            };
            p.write(&format!("c{i}.py"), &next);
        }
        p
    };
    let p = shape(300);
    let (code, stdout, stderr) = p.heki(&["check", "--no-cache"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert!(
        stderr.contains("`allow-imports` entry `common.X`"),
        "expected unused allowance error, got:\n{stderr}"
    );
    let _ = check_linear(300, shape);
}

/// Repeated aliased named cuts when both `Many` witnesses lie on the breach chain and a third
/// importer `c` reaches the chain must memoize `(from, to)` verdicts per group so the reverse BFS
/// runs once rather than once per alias while still marking `a.X` used and detecting `unused.Y`.
#[test]
fn repeated_aliased_named_cuts_memoize_reverse_witness_search() {
    let shape = |n: usize| -> Project {
        let p = Project::new(&format!("bounds_repeated_reverse_named_cuts_{n}"));
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[[tool.heki.import-boundaries]]\nname = \"no-b\"\n\
             importers = [\"a\", \"b\", \"c\"]\nforbid-imports = [\"b\"]\n\
             allow-imports = [\"a.X\", \"b\", \"unused.Y\"]\nreach = \"all\"\n\
             unused-allowances = \"error\"\n",
        );
        p.write("a.py", "import b\nimport c0\n\nX = 1\n");
        p.write("b.py", "import c0\n");
        p.write("c.py", "import c0\n");
        p.write("unused.py", "Y = 2\n");
        for i in 0..n {
            let next = if i + 1 < n {
                format!("import c{}\n", i + 1)
            } else {
                "import sink\n".to_owned()
            };
            p.write(&format!("c{i}.py"), &next);
        }
        let mut sink_lines = Vec::with_capacity(n + 1);
        for i in 0..n {
            sink_lines.push(format!("from a import X as x_{i}"));
        }
        sink_lines.push("from unused import Y".to_owned());
        p.write("sink.py", &(sink_lines.join("\n") + "\n"));
        p
    };
    let p = shape(320);
    let (code, stdout, stderr) = p.heki(&["check", "--no-cache"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert!(
        stderr.contains("`allow-imports` entry `unused.Y`"),
        "expected unused allowance error for `unused.Y`, got:\n{stderr}"
    );
    assert!(
        !stderr.contains("`allow-imports` entry `a.X`"),
        "`a.X` should be marked used via third importer `c`, got:\n{stderr}"
    );
    let _ = check_linear(320, shape);
}

/// Distinct importing modules along a chain when all importers (including an extra third
/// importer `z` on the breach chain) reach the chain must memoize dead reverse regions per target
/// `w` so `import_named_cuts` stays linear and still reports `a.X` unused.
#[test]
fn distinct_modules_on_chain_keep_reverse_witness_search_linear() {
    let shape = |n: usize| -> Project {
        let p = Project::new(&format!("bounds_distinct_reverse_named_cuts_{n}"));
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[[tool.heki.import-boundaries]]\nname = \"no-b\"\n\
             importers = [\"a\", \"b\", \"z\"]\nforbid-imports = [\"b\"]\n\
             allow-imports = [\"a.X\", \"b\"]\nreach = \"all\"\nunused-allowances = \"error\"\n",
        );
        p.write("a.py", "import z\nimport c0\n\nX = 1\n");
        p.write("b.py", "import c0\n");
        p.write("z.py", "import b\nimport c0\n");
        for i in 0..n {
            let next = if i + 1 < n {
                format!("import c{}\nfrom a import X\n", i + 1)
            } else {
                "from a import X\n".to_owned()
            };
            p.write(&format!("c{i}.py"), &next);
        }
        p
    };
    let p = shape(600);
    let (code, stdout, stderr) = p.heki(&["check", "--no-cache"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert!(
        stderr.contains("`allow-imports` entry `a.X`"),
        "expected unused allowance error, got:\n{stderr}"
    );
    let _ = check_linear(600, shape);
}

/// Positive `search_avoiding_self` verdicts must be memoized by `(m, w)` so many distinct modules
/// importing the same allowed name `w.X` do not repeat the alternate breach search and exhaust
/// `import_named_cuts`.
#[test]
fn positive_self_avoiding_named_cuts_memoize_across_distinct_modules() {
    let shape = |n: usize| -> Project {
        let p = Project::new(&format!("bounds_positive_self_avoiding_cuts_{n}"));
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[[tool.heki.import-boundaries]]\nname = \"no-ab\"\n\
             importers = [\"a\", \"b\"]\nforbid-imports = [\"a\", \"b\"]\n\
             allow-imports = [\"w.X\", \"unused.U\"]\nreach = \"all\"\n\
             unused-allowances = \"error\"\n",
        );
        p.write("a.py", "import c0\n");
        p.write("b.py", "x = 1\n");
        p.write("unused.py", "U = 2\n");
        p.write("w.py", "import a\nimport p0\n\nX = 1\n");
        for i in 0..n {
            let c_body = if i + 1 < n {
                format!("import c{}\nfrom w import X\n", i + 1)
            } else {
                "from w import X\nfrom unused import U\n".to_owned()
            };
            p.write(&format!("c{i}.py"), &c_body);
            let p_body = if i + 1 < n {
                format!("import p{}\n", i + 1)
            } else {
                "import b\n".to_owned()
            };
            p.write(&format!("p{i}.py"), &p_body);
        }
        p
    };
    let p = shape(520);
    let (code, stdout, stderr) = p.heki(&["check", "--no-cache"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert!(
        stderr.contains("`allow-imports` entry `unused.U`"),
        "expected unused allowance error for `unused.U`, got:\n{stderr}"
    );
    let _ = check_linear(520, shape);
}

/// When only one importer `a` reaches many distinct named cuts `w_i.X` whose breach paths all
/// return through `a` itself, searching avoiding `a` directly avoids re-expanding `a`'s outgoing
/// edges per target so `import_named_cuts` stays linear and still reports `w*.X` unused.
#[test]
fn sole_reaching_importer_named_cuts_skip_self_held_group_walk() {
    let shape = |n: usize| -> Project {
        let p = Project::new(&format!("bounds_sole_importer_self_cuts_{n}"));
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[[tool.heki.import-boundaries]]\nname = \"no-json\"\n\
             importers = [\"a\", \"b\"]\nforbid-imports = [\"json\"]\n\
             allow-imports = [\"w*.X\", \"json\"]\nreach = \"all\"\n\
             unused-allowances = \"error\"\n",
        );
        let mut a_lines = Vec::with_capacity(n + 1);
        for i in 0..n {
            a_lines.push(format!("from w{i} import X as x_{i}"));
            p.write(&format!("w{i}.py"), "import a\n\nX = 1\n");
        }
        a_lines.push("import json".to_owned());
        p.write("a.py", &(a_lines.join("\n") + "\n"));
        p.write("b.py", "x = 1\n");
        p
    };
    let p = shape(250);
    let (code, stdout, stderr) = p.heki(&["check", "--no-cache"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert!(
        stderr.contains("`allow-imports` entry `w*.X`"),
        "expected unused allowance error for `w*.X`, got:\n{stderr}"
    );
    let _ = check_linear(250, shape);
}

/// Positive counterpart to `distinct_modules_on_chain_keep_reverse_witness_search_linear`:
/// when a third importer `c` reaches the head of a long chain whose modules each take `a.X`,
/// successful reverse witnesses are cached along the chain so `import_named_cuts` stays linear
/// and still reports an unrelated `unused.Y` entry at the end.
#[test]
fn distinct_modules_on_chain_reuse_positive_reverse_witness() {
    let shape = |n: usize| -> Project {
        let p = Project::new(&format!("bounds_positive_reverse_chain_{n}"));
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[[tool.heki.import-boundaries]]\nname = \"no-b\"\n\
             importers = [\"a\", \"b\", \"c\"]\nforbid-imports = [\"b\"]\n\
             allow-imports = [\"a.X\", \"b\", \"unused.Y\"]\nreach = \"all\"\n\
             unused-allowances = \"error\"\n",
        );
        p.write("a.py", "import b\nimport c0\n\nX = 1\n");
        p.write("b.py", "import c0\n");
        p.write("c.py", "import c0\n");
        p.write("unused.py", "Y = 2\n");
        for i in 0..n {
            let body = if i + 1 < n {
                format!("import c{}\nfrom a import X\n", i + 1)
            } else {
                "from a import X\nfrom unused import Y\n".to_owned()
            };
            p.write(&format!("c{i}.py"), &body);
        }
        p
    };
    let p = shape(400);
    let (code, stdout, stderr) = p.heki(&["check", "--no-cache"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert!(
        stderr.contains("`allow-imports` entry `unused.Y`"),
        "expected unused allowance error for `unused.Y`, got:\n{stderr}"
    );
    assert!(
        !stderr.contains("`allow-imports` entry `a.X`"),
        "`a.X` should be marked used via third importer `c`, got:\n{stderr}"
    );
    let _ = check_linear(400, shape);
}

/// High fan-in module `s` imported by `a`, `b`, `c`, and `n` other reachable modules while
/// taking `n` distinct allowed `w_i.X` whose breach paths go through `a -> b`: once `c` is
/// discovered at `s`, later targets reuse `c` in O(1) without rescanning `s`'s predecessors.
#[test]
fn high_fan_in_named_cuts_reuse_third_importer_across_targets() {
    let shape = |n: usize| -> Project {
        let p = Project::new(&format!("bounds_high_fan_in_named_cuts_{n}"));
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[[tool.heki.import-boundaries]]\nname = \"no-b\"\n\
             importers = [\"a\", \"b\", \"c\"]\nforbid-imports = [\"b\"]\n\
             allow-imports = [\"w*.X\", \"b\", \"unused.Y\"]\nreach = \"all\"\n\
             unused-allowances = \"error\"\n",
        );
        let mut a_lines = vec!["import b".to_owned(), "import s".to_owned()];
        for i in 0..n {
            a_lines.push(format!("import r{i}"));
            p.write(&format!("r{i}.py"), "import s\n");
            p.write(&format!("w{i}.py"), "import a\n\nX = 1\n");
        }
        p.write("a.py", &(a_lines.join("\n") + "\n"));
        p.write("b.py", "import s\n");
        p.write("c.py", "import s\n");
        p.write("unused.py", "Y = 2\n");
        let mut s_lines = Vec::with_capacity(n + 1);
        for i in 0..n {
            s_lines.push(format!("from w{i} import X as x_{i}"));
        }
        s_lines.push("from unused import Y".to_owned());
        p.write("s.py", &(s_lines.join("\n") + "\n"));
        p
    };
    let p = shape(400);
    let (code, stdout, stderr) = p.heki(&["check", "--no-cache"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert!(
        stderr.contains("`allow-imports` entry `unused.Y`"),
        "expected unused allowance error for `unused.Y`, got:\n{stderr}"
    );
    assert!(
        !stderr.contains("`allow-imports` entry `w*.X`"),
        "`w*.X` should be marked used via third importer `c`, got:\n{stderr}"
    );
    let _ = check_linear(400, shape);
}

/// Negative counterpart to `high_fan_in_named_cuts_reuse_third_importer_across_targets`:
/// when a third importer `c` is in the same group but does not reach `s`, `no_other_for_pair`
/// remembers that only `(a, b)` reach `s` across distinct targets `w_i.X` so `import_named_cuts`
/// stays linear and still reports both `w*.X` and `unused.Y` unused.
#[test]
fn high_fan_in_named_cuts_cache_absent_third_importer_across_targets() {
    let shape = |n: usize| -> Project {
        let p = Project::new(&format!("bounds_high_fan_in_no_third_{n}"));
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[[tool.heki.import-boundaries]]\nname = \"no-b\"\n\
             importers = [\"a\", \"b\", \"c\"]\nforbid-imports = [\"b\"]\n\
             allow-imports = [\"w*.X\", \"b\", \"unused.Y\"]\nreach = \"all\"\n\
             unused-allowances = \"error\"\n",
        );
        let mut a_lines = vec!["import b".to_owned(), "import s".to_owned()];
        for i in 0..n {
            a_lines.push(format!("import r{i}"));
            p.write(&format!("r{i}.py"), "import s\n");
            p.write(&format!("w{i}.py"), "import a\n\nX = 1\n");
        }
        p.write("a.py", &(a_lines.join("\n") + "\n"));
        p.write("b.py", "import s\n");
        p.write("c.py", "x = 1\n");
        p.write("unused.py", "Y = 2\n");
        let mut s_lines = Vec::with_capacity(n + 1);
        for i in 0..n {
            s_lines.push(format!("from w{i} import X as x_{i}"));
        }
        s_lines.push("from unused import Y".to_owned());
        p.write("s.py", &(s_lines.join("\n") + "\n"));
        p
    };
    let p = shape(400);
    let (code, stdout, stderr) = p.heki(&["check", "--no-cache"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert!(
        stderr.contains("`allow-imports` entry `w*.X`"),
        "expected unused allowance error for `w*.X`, got:\n{stderr}"
    );
    assert!(
        stderr.contains("`allow-imports` entry `unused.Y`"),
        "expected unused allowance error for `unused.Y`, got:\n{stderr}"
    );
    let _ = check_linear(400, shape);
}

/// Extending cached witness chains along a chain of importers `h0 <- h1 <- ... <- hN` shares
/// suffixes structurally in `ChainForest` instead of cloning progressively larger holder sets.
#[test]
fn holder_chain_named_cuts_share_suffixes_structurally() {
    let shape = |n: usize| -> Project {
        let p = Project::new(&format!("bounds_holder_chain_cuts_{n}"));
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[[tool.heki.import-boundaries]]\nname = \"no-json\"\n\
             importers = [\"a\", \"b\", \"h*\"]\nforbid-imports = [\"json\"]\n\
             allow-imports = [\"h*.X\", \"unused.Y\"]\nreach = \"all\"\n\
             unused-allowances = \"error\"\n",
        );
        p.write("a.py", "import s\n");
        p.write("b.py", "import s\n");
        p.write("unused.py", "Y = 2\n");
        let mut s_lines = Vec::with_capacity(n + 1);
        for i in 0..n {
            let next = if i == 0 {
                "import json\n\nX = 1\n".to_owned()
            } else {
                format!("from h{} import X as prev\n\nX = 1\n", i - 1)
            };
            p.write(&format!("h{i}.py"), &next);
            s_lines.push(format!("from h{i} import X as x_{i}"));
        }
        s_lines.push("from unused import Y".to_owned());
        p.write("s.py", &(s_lines.join("\n") + "\n"));
        p
    };
    let p = shape(400);
    let (code, stdout, stderr) = p.heki(&["check", "--no-cache"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert!(
        stderr.contains("`allow-imports` entry `unused.Y`"),
        "expected unused allowance error for `unused.Y`, got:\n{stderr}"
    );
    assert!(
        !stderr.contains("`allow-imports` entry `h*.X`"),
        "`h*.X` should be marked used via `a`, got:\n{stderr}"
    );
    let _ = check_linear(400, shape);
}

/// Under `reach = "import-time"`, once `import_cut_tables` is spent by repeated import sites
/// reaching many forbidden targets, later targets skip split-site graph construction immediately.
#[test]
fn repeated_import_sites_stop_building_cut_graphs_once_budget_is_spent() {
    let shape = |n: usize| -> Project {
        let p = Project::new(&format!("bounds_repeated_cut_sites_{n}"));
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[[tool.heki.import-boundaries]]\nname = \"no-t\"\n\
             importers = [\"p.entry\", \"other\"]\nforbid-imports = [\"t*\"]\n\
             reach = \"import-time\"\n",
        );
        p.write("other.py", "x = 1\n");
        let entry: String = (0..n).map(|_| "import p\n").collect();
        p.write("p/entry.py", &entry);
        let mut p_init = String::new();
        for i in 0..n {
            p_init.push_str(&format!("import t{i}\n"));
            p.write(&format!("t{i}.py"), "x = 1\n");
        }
        p.write("p/__init__.py", &p_init);
        p
    };
    let diags = check_past_budgets(200, &["import_cut_tables"], shape);
    assert!(diags.is_empty(), "{diags:#?}");
}

/// High fan-in module `s` where a third importer `c` reaches `s` but lies on every breach chain
/// (`a -> c -> b`) and cannot witness any cut: `complete_others_at` caches `[c]` across distinct
/// targets `w_i.X` so `import_named_cuts` stays linear and still reports `w*.X` and `unused.Y`.
#[test]
fn high_fan_in_named_cuts_cache_blocked_third_importer_across_targets() {
    let shape = |n: usize| -> Project {
        let p = Project::new(&format!("bounds_high_fan_in_blocked_third_{n}"));
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[[tool.heki.import-boundaries]]\nname = \"no-b\"\n\
             importers = [\"a\", \"b\", \"c\"]\nforbid-imports = [\"b\"]\n\
             allow-imports = [\"w*.X\", \"b\", \"unused.Y\"]\nreach = \"all\"\n\
             unused-allowances = \"error\"\n",
        );
        let mut a_lines = vec!["import c".to_owned(), "import s".to_owned()];
        for i in 0..n {
            a_lines.push(format!("import r{i}"));
            p.write(&format!("r{i}.py"), "import s\n");
            p.write(&format!("w{i}.py"), "import a\n\nX = 1\n");
        }
        p.write("a.py", &(a_lines.join("\n") + "\n"));
        p.write("b.py", "import s\n");
        p.write("c.py", "import b\nimport s\n");
        p.write("unused.py", "Y = 2\n");
        let mut s_lines = Vec::with_capacity(n + 1);
        for i in 0..n {
            s_lines.push(format!("from w{i} import X as x_{i}"));
        }
        s_lines.push("from unused import Y".to_owned());
        p.write("s.py", &(s_lines.join("\n") + "\n"));
        p
    };
    let p = shape(400);
    let (code, stdout, stderr) = p.heki(&["check", "--no-cache"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert!(
        stderr.contains("`allow-imports` entry `w*.X`"),
        "expected unused allowance error for `w*.X`, got:\n{stderr}"
    );
    assert!(
        stderr.contains("`allow-imports` entry `unused.Y`"),
        "expected unused allowance error for `unused.Y`, got:\n{stderr}"
    );
    let _ = check_linear(400, shape);
}

/// Many distinct parent-package groups with two importers each reaching `s` where `z.X` precedes
/// `long.X` and `long` reaches importer `z` through a long prefix chain: `PastCuts` retains
/// extended witness chains structurally across groups so later groups do not rewalk the prefix.
#[test]
fn extended_witness_chains_are_shared_across_importer_groups() {
    let shape = |n: usize| -> Project {
        let p = Project::new(&format!("bounds_extended_chains_across_groups_{n}"));
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[[tool.heki.import-boundaries]]\nname = \"no-json\"\n\
             importers = [\"entry\", \"p*.a\", \"p*.b\", \"z\"]\nforbid-imports = [\"json\"]\n\
             allow-imports = [\"z.X\", \"long.X\", \"unused.Y\", \"json\"]\nreach = \"all\"\n\
             unused-allowances = \"error\"\n",
        );
        let mut entry = String::new();
        for i in 0..n {
            entry.push_str(&format!("import p{i}\n"));
            p.write(&format!("p{i}/__init__.py"), "");
            p.write(&format!("p{i}/a.py"), "import s\n");
            p.write(&format!("p{i}/b.py"), "import s\n");
        }
        p.write("entry.py", &entry);
        p.write("z.py", "import json\n\nX = 1\n");
        p.write("unused.py", "Y = 2\n");
        p.write("long.py", "import c0\n\nX = 1\n");
        for i in 0..n {
            let next = if i + 1 < n {
                format!("import c{}\n", i + 1)
            } else {
                "import z\n".to_owned()
            };
            p.write(&format!("c{i}.py"), &next);
        }
        p.write(
            "s.py",
            "from z import X as zx\nfrom long import X as lx\nfrom unused import Y\n",
        );
        p
    };
    let p = shape(300);
    let (code, stdout, stderr) = p.heki(&["check", "--no-cache"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert!(
        stderr.contains("`allow-imports` entry `unused.Y`"),
        "expected unused allowance error for `unused.Y`, got:\n{stderr}"
    );
    assert!(
        !stderr.contains("`allow-imports` entry `long.X`"),
        "`long.X` should be marked used across groups, got:\n{stderr}"
    );
    let _ = check_linear(300, shape);
}

/// Per-file checks during `--watch` / LSP startup (`Workspace::diagnose_all`) skip building
/// shared reach and post-dominator cut tables for non-importer files, so a project with one
/// importer and many helpers builds `import_cut_tables` and `import_reach_tables` once instead
/// of once per file.
#[test]
fn import_time_single_file_check_skips_cut_tables_for_non_importer() {
    use heki_lsp::engine::{Selectors, Source, Workspace};
    use heki_rules::RunTexts;
    use heki_rules::project::{Facts, ProjectOptions};

    let p = Project::new("bounds_skip_cut_tables_non_importer");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[[tool.heki.import-boundaries]]\nname = \"no-bad\"\n\
         importers = [\"app\"]\nforbid-imports = [\"bad*\"]\nreach = \"import-time\"\n",
    );
    let mut app_lines = Vec::new();
    for i in 0..60 {
        app_lines.push(format!("import h{i}"));
        p.write(&format!("h{i}.py"), "import registry\n");
    }
    p.write("app.py", &(app_lines.join("\n") + "\n"));
    let mut reg_lines = Vec::new();
    for j in 0..12 {
        reg_lines.push(format!("import bad{j}"));
        p.write(&format!("bad{j}.py"), "x = 1\n");
    }
    p.write("registry.py", &(reg_lines.join("\n") + "\n"));

    let paths = [p.dir.clone()];
    let opts = ProjectOptions {
        paths: &paths,
        ..ProjectOptions::default()
    };
    let (mut ws, errors) = Workspace::load(
        &opts,
        &Selectors::default(),
        None,
        Facts::Check,
        &RunTexts::new(&Source::read_text),
    )
    .unwrap();
    assert!(errors.is_empty(), "{errors:?}");
    heki_ir::walk::record_steps();
    let _ = heki_ir::walk::recorded_steps();
    let (by_file, diag_errors) = ws.diagnose_all(&RunTexts::new(&Source::read_text));
    let records = heki_ir::walk::recorded_steps();
    assert!(diag_errors.is_empty(), "{diag_errors:?}");
    let app_diags: Vec<_> = by_file
        .get(&p.dir.join("app.py"))
        .into_iter()
        .flatten()
        .filter(|d| d.rule_code == "IMP201")
        .collect();
    assert_eq!(app_diags.len(), 12, "{app_diags:#?}");
    assert!(
        app_diags.iter().all(|d| d
            .help
            .as_deref()
            .is_some_and(|h| h.contains("goes through"))),
        "{app_diags:#?}"
    );
    let cut_builds = records
        .iter()
        .filter(|r| r.owner == "import_cut_tables")
        .count();
    let reach_builds = records
        .iter()
        .filter(|r| r.owner == "import_reach_tables")
        .count();
    assert_eq!(
        cut_builds, 1,
        "expected `import_cut_tables` once for `app.py`, got {cut_builds}"
    );
    assert_eq!(
        reach_builds, 1,
        "expected `import_reach_tables` once for `app.py`, got {reach_builds}"
    );
}

/// Many downstream nodes `s_i` each reached by a distinct witness pair `(a, c_i)` via a shared
/// fan-in hub (`a` reaching `hub` through `N` helpers alongside `b`): exact pair-independent
/// reaching sets cache `hub` once so `import_named_cuts` stays linear and still reports `c*.X`
/// unused.
#[test]
fn shared_fan_in_hub_stays_linear_across_distinct_witness_pairs() {
    let shape = |n: usize| -> Project {
        let p = Project::new(&format!("bounds_shared_fan_in_pairs_{n}"));
        let mut excludes = String::new();
        for i in 0..n {
            excludes.push_str(&format!("{{ importer = \"c{i}\", imported = \"a\" }},\n"));
        }
        p.write(
            "pyproject.toml",
            &format!(
                "[project]\nname = \"t\"\n\n[[tool.heki.import-boundaries]]\nname = \"no-b\"\n\
                 importers = [\"a\", \"b\", \"c*\"]\nforbid-imports = [\"b\"]\n\
                 allow-imports = [\"b\", \"c*.X\"]\n\
                 exclude = [\n{excludes}]\n\
                 reach = \"all\"\nunused-allowances = \"error\"\n"
            ),
        );
        let mut a_lines = vec!["import b".to_owned(), "import hub".to_owned()];
        let mut hub_lines = Vec::with_capacity(n);
        for i in 0..n {
            a_lines.push(format!("import h{i}"));
            p.write(&format!("h{i}.py"), "import hub\n");
            hub_lines.push(format!("import s{i}"));
            p.write(
                &format!("c{i}.py"),
                &format!("import a\nimport s{i}\n\nX = 1\n"),
            );
            p.write(&format!("s{i}.py"), &format!("from c{i} import X\n"));
        }
        p.write("a.py", &(a_lines.join("\n") + "\n"));
        p.write("b.py", "import hub\n");
        p.write("hub.py", &(hub_lines.join("\n") + "\n"));
        p
    };
    let p = shape(240);
    let (code, stdout, stderr) = p.heki(&["check", "--no-cache"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert!(
        stderr.contains("`allow-imports` entry `c*.X`"),
        "expected unused allowance error for `c*.X`, got:\n{stderr}"
    );
    let _ = check_linear(240, shape);
}

/// Editing an unrelated file that sorts before all importers on a warm cached check with
/// `unused-allowances = "error"` skips allowance walks for contracts with no checked importer
/// while preserving all cached unused-allowance reports.
#[test]
fn warm_check_skips_allowance_walks_for_unrelated_file_edit() {
    use heki_rules::project::{Facts, Indexed, Project as LoadedProject, ProjectOptions};
    use heki_rules::{RuleSelection, Selectors};

    let p = Project::new("bounds_warm_check_skips_allowance_walks");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[[tool.heki.import-boundaries]]\nname = \"no-json\"\n\
         importers = [\"entry\", \"p*.m\"]\nforbid-imports = [\"json\"]\n\
         allow-imports = [\"unused.Y\"]\nreach = \"all\"\nunused-allowances = \"error\"\n",
    );
    p.write("aaa.py", "x = 1\n");
    p.write("unused.py", "Y = 1\n");
    let mut entry = String::new();
    let mut hub = String::new();
    for i in 0..120 {
        entry.push_str(&format!("import p{i}\n"));
        p.write(&format!("p{i}/__init__.py"), "");
        p.write(&format!("p{i}/m.py"), &format!("import p{i}\nimport hub\n"));
        p.write(&format!("leaf{i}.py"), "v = 1\n");
        hub.push_str(&format!("import leaf{i}\n"));
    }
    p.write("entry.py", &entry);
    p.write("hub.py", &hub);

    // Cold run populates a persistent cache and reports `unused.Y`.
    let cache = Project::new("bounds_warm_check_skips_allowance_walks_cache");
    let ((code, stdout, stderr), _) = p.heki_incrementally(&cache.dir, &["check"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert!(
        stderr.contains("`allow-imports` entry `unused.Y`"),
        "{stderr}"
    );

    // Edit unrelated `aaa.py` and re-run with the same cache: warm incremental refresh preserves
    // `unused.Y` identically to a cold run.
    p.write("aaa.py", "x = 2\n");
    let ((code2, stdout2, stderr2), way) = p.heki_incrementally(&cache.dir, &["check"]);
    assert!(
        way.starts_with("warm"),
        "expected warm cache refresh on unrelated edit, got `{way}`"
    );
    assert_eq!(code2, 1, "{stdout2}{stderr2}");
    assert!(
        stderr2.contains("`allow-imports` entry `unused.Y`"),
        "{stderr2}"
    );

    // Directly checking only `aaa.py` with live `AllowanceUses` must not run any allowance walk.
    let paths = [p.dir.clone()];
    let opts = ProjectOptions {
        paths: &paths,
        ..ProjectOptions::default()
    };
    let loaded = LoadedProject::load(&opts).unwrap();
    let selection = RuleSelection::resolve(&loaded.env.cfg.lint, &Selectors::default()).unwrap();
    let indexed = Indexed::build(loaded, selection, None, Facts::Check).unwrap();
    let units = indexed.project.units();
    let aaa_units: Vec<_> = units
        .into_iter()
        .filter(|u| u.input.path.ends_with("aaa.py"))
        .collect();
    assert_eq!(aaa_units.len(), 1);
    heki_ir::walk::record_steps();
    let _ = heki_ir::walk::recorded_steps();
    let (diags, _) = indexed.diagnose_units(&aaa_units, false).unwrap();
    let records = heki_ir::walk::recorded_steps();
    assert!(diags.is_empty(), "{diags:#?}");
    let allowance_walks = records
        .iter()
        .filter(|r| r.owner == "import_allowance_walks" || r.owner == "import_named_cuts")
        .count();
    assert_eq!(
        allowance_walks, 0,
        "expected 0 allowance walks when checking only `aaa.py`, got {allowance_walks}"
    );
}

/// Many importers taking the same `sharedfeature.X` with many overlapping `allow-imports` globs
/// matching that name cache the match check and defer collecting entry positions until a breach.
#[test]
fn repeated_named_imports_with_overlapping_allow_globs_intern_entry_lists() {
    let shape = |n: usize| -> Project {
        let p = Project::new(&format!("bounds_intern_named_allow_globs_{n}"));
        let mut allows = Vec::with_capacity(n);
        for i in 0..n {
            let prefix = "sharedfeature"
                .chars()
                .take(1 + (i % 13))
                .collect::<String>();
            allows.push(format!("\"{prefix}*.X\""));
        }
        p.write(
            "pyproject.toml",
            &format!(
                "[project]\nname = \"t\"\n\n[[tool.heki.import-boundaries]]\nname = \"no-json\"\n\
                 importers = [\"imp*\"]\nforbid-imports = [\"json\"]\n\
                 allow-imports = [{}]\nreach = \"all\"\nunused-allowances = \"error\"\n",
                allows.join(", ")
            ),
        );
        p.write("sharedfeature.py", "X = 1\n");
        for i in 0..n {
            p.write(&format!("imp{i}.py"), "from sharedfeature import X\n");
        }
        p
    };
    let p = shape(300);
    let (code, stdout, stderr) = p.heki(&["check", "--no-cache"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert!(
        stderr.contains("allowed no access"),
        "expected unused allowance reports when no breach exists, got:\n{stderr}"
    );
    let _ = check_linear(300, shape);
}

/// Many independent importers each taking a distinct `api.X_i` with many overlapping `api.X*`
/// globs and no breach: deferring entry-position collection keeps retained memory and steps
/// linear instead of storing a full match list per distinct imported name.
#[test]
fn distinct_named_imports_with_overlapping_allow_globs_defer_match_collection() {
    let shape = |n: usize| -> Project {
        let p = Project::new(&format!("bounds_distinct_named_allow_globs_{n}"));
        let mut allows = Vec::with_capacity(n);
        let mut api_lines = Vec::with_capacity(n);
        for i in 0..n {
            allows.push("\"api.X*\"".to_owned());
            api_lines.push(format!("X_{i} = {i}"));
            p.write(&format!("imp{i}.py"), &format!("from api import X_{i}\n"));
        }
        p.write(
            "pyproject.toml",
            &format!(
                "[project]\nname = \"t\"\n\n[[tool.heki.import-boundaries]]\nname = \"no-json\"\n\
                 importers = [\"imp*\"]\nforbid-imports = [\"json\"]\n\
                 allow-imports = [{}]\nreach = \"all\"\nunused-allowances = \"error\"\n",
                allows.join(", ")
            ),
        );
        p.write("api.py", &(api_lines.join("\n") + "\n"));
        p
    };
    let p = shape(300);
    let (code, stdout, stderr) = p.heki(&["check", "--no-cache"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert!(
        stderr.contains("allowed no access"),
        "expected unused allowance reports when no breach exists, got:\n{stderr}"
    );
    let _ = check_linear(300, shape);
}

/// More than `REACHING_CAP` importers (`a -> b -> c -> d -> e`) all importing `s` alongside `N`
/// single-importer helpers `a -> h_i -> s`, with `s` taking `w_i.X` where `w_i -> a`: collapsing
/// `One` and `Exact` predecessors into `ManyNode` avoids rescanning the `N` helpers per target,
/// keeping `import_named_cuts` linear and reporting `w*.X` unused.
#[test]
fn overflow_reaching_hub_avoids_rescanning_helpers_across_targets() {
    let shape = |n: usize| -> Project {
        let p = Project::new(&format!("bounds_overflow_reaching_hub_{n}"));
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[[tool.heki.import-boundaries]]\nname = \"no-e\"\n\
             importers = [\"a\", \"b\", \"c\", \"d\", \"e\"]\nforbid-imports = [\"e\"]\n\
             allow-imports = [\"e\", \"w*.X\"]\nreach = \"all\"\nunused-allowances = \"error\"\n",
        );
        let mut a_lines = vec!["import b".to_owned(), "import s".to_owned()];
        let mut s_lines = Vec::with_capacity(n);
        for i in 0..n {
            a_lines.push(format!("import h{i}"));
            p.write(&format!("h{i}.py"), "import s\n");
            p.write(&format!("w{i}.py"), "import a\n\nX = 1\n");
            s_lines.push(format!("from w{i} import X as x_{i}"));
        }
        p.write("a.py", &(a_lines.join("\n") + "\n"));
        p.write("b.py", "import c\nimport s\n");
        p.write("c.py", "import d\nimport s\n");
        p.write("d.py", "import e\nimport s\n");
        p.write("e.py", "import s\n");
        p.write("s.py", &(s_lines.join("\n") + "\n"));
        p
    };
    let p = shape(300);
    let (code, stdout, stderr) = p.heki(&["check", "--no-cache"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert!(
        stderr.contains("`allow-imports` entry `w*.X`"),
        "expected unused allowance error for `w*.X`, got:\n{stderr}"
    );
    let _ = check_linear(300, shape);
}

/// Many attribute writes inside one private helper called many times from one caller: own writes
/// collapse into one shared `Arc<Vec<OriginSite>>` bucket at the first delegation edge, keeping
/// analysis linear while preserving exact Ratchet site counts.
#[test]
fn many_private_helper_writes_and_calls_stay_linear_with_exact_site_counts() {
    let config = "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT201\"]\n\n\
        [[tool.heki.write-owners]]\nname = \"model\"\ntargets = [\"Model.x\"]\n\
        allowed-writers = [\"Model.*\"]\n";
    let shape = |n: usize| {
        let mut lines = vec![
            "class Model:".to_owned(),
            "    def __init__(self) -> None:".to_owned(),
            "        self.x = 0".to_owned(),
            String::new(),
            String::new(),
            "def _helper(m: Model) -> None:".to_owned(),
        ];
        for i in 0..n {
            lines.push(format!("    m.x = {i}"));
        }
        lines.extend([
            String::new(),
            String::new(),
            "def caller(m: Model) -> None:".to_owned(),
        ]);
        for _ in 0..n {
            lines.push("    _helper(m)".to_owned());
        }
        let p = Project::new(&format!("bounds_write_sites_grid_{n}"));
        p.write("pyproject.toml", config)
            .write("m.py", &(lines.join("\n") + "\n"));
        p
    };
    let found = check_linear(650, shape);
    let writes: Vec<&Value> = found
        .iter()
        .filter(|d| d["rule_code"] == "MUT201")
        .collect();
    assert_eq!(writes.len(), 1, "{writes:#?}");
    assert_eq!(writes[0]["qualname"], "caller");
    assert_eq!(writes[0]["sites"], 650);
}

/// A deep chain of private helpers `_h0.._h40` that merge and permute typed parameters at every
/// level: superset pruning and `ObjectTarget::All` widening keep propagation linear, excuse
/// `Model.__init__` when every touched argument binds exclusively to `self`, and still report
/// when any touched argument is not `self`.
#[test]
fn deep_private_helper_chain_with_merged_params_stays_linear_and_preserves_self_ownership() {
    let config = "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT201\"]\n\n\
        [[tool.heki.write-owners]]\nname = \"model\"\ntargets = [\"Model.x\"]\n\
        allowed-writers = [\"Model.owner\"]\n";
    let shape = |depth: usize| {
        let mut lines = vec![
            "class Model:".to_owned(),
            "    def __init__(self, other: \"Model\", flag: bool) -> None:".to_owned(),
            "        self.x = 0".to_owned(),
            "        _h0(self, self, self, self, self, self, flag)".to_owned(),
            "        _h0(self, self, self, self, self, other, flag)".to_owned(),
            String::new(),
            "    def owner(self) -> None:".to_owned(),
            "        self.x = 1".to_owned(),
        ];
        for i in 0..depth {
            let next = i + 1;
            lines.extend([
                String::new(),
                String::new(),
                format!(
                    "def _h{i}(a: Model, b: Model, c: Model, d: Model, e: Model, f: Model, flag: bool) -> None:"
                ),
                format!("    _h{next}(b, c, d, e, f, a, flag)"),
                format!("    _h{next}(a, b, c, d, e, f, flag)"),
            ]);
        }
        lines.extend([
            String::new(),
            String::new(),
            format!(
                "def _h{depth}(a: Model, b: Model, c: Model, d: Model, e: Model, f: Model, flag: bool) -> None:"
            ),
        ]);
        let params = ["a", "b", "c", "d", "e", "f"];
        for (idx, p) in params.iter().enumerate() {
            for q in &params[idx + 1..] {
                lines.push(format!("    ({p} if flag else {q}).x = 1"));
            }
        }
        let p = Project::new(&format!("bounds_write_sites_chain_{depth}"));
        p.write("pyproject.toml", config)
            .write("m.py", &(lines.join("\n") + "\n"));
        p
    };
    let found = check_linear(40, shape);
    let writes: Vec<(&str, u64)> = found
        .iter()
        .filter(|d| d["rule_code"] == "MUT201")
        .map(|d| (d["qualname"].as_str().unwrap(), d["line"].as_u64().unwrap()))
        .collect();
    // Line 4 passes `self` for every arg (excused); line 5 passes `other` (reported).
    assert_eq!(writes, vec![("Model.__init__", 5)], "{found:#?}");
}

/// Singleton parameter masks never widen past eight: ten fresh parameters passed to a private
/// helper all stay under construction (`fresh-objects = "allow"`), a single non-fresh argument
/// among ten stays reported, and `Model.__init__(self, x1..x9)` writing nine external parameters
/// reports each parameter write without conflating them with `self`.
#[test]
fn nine_plus_singleton_params_keep_exact_freshness_and_non_self_reports() {
    let config = "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT201\"]\n\n\
        [[tool.heki.write-owners]]\nname = \"model\"\ntargets = [\"Model.x\"]\n\
        allowed-writers = [\"Model.owner\"]\nfresh-objects = \"allow\"\n";
    let mut lines = vec![
        "class Model:".to_owned(),
        "    def __init__(".to_owned(),
        "        self, x1: \"Model\", x2: \"Model\", x3: \"Model\", x4: \"Model\",".to_owned(),
        "        x5: \"Model\", x6: \"Model\", x7: \"Model\", x8: \"Model\", x9: \"Model\","
            .to_owned(),
        "    ) -> None:".to_owned(),
        "        self.x = 0".to_owned(),
        "        _set_all(self, x1, x2, x3, x4, x5, x6, x7, x8, x9)".to_owned(),
        String::new(),
        "    def owner(self) -> None:".to_owned(),
        "        self.x = 1".to_owned(),
        String::new(),
        String::new(),
        "def _set_all(".to_owned(),
        "    p0: Model, p1: Model, p2: Model, p3: Model, p4: Model,".to_owned(),
        "    p5: Model, p6: Model, p7: Model, p8: Model, p9: Model,".to_owned(),
        ") -> None:".to_owned(),
    ];
    for i in 0..10 {
        lines.push(format!("    p{i}.x = {i}"));
    }
    lines.extend([
        String::new(),
        String::new(),
        "def all_fresh() -> None:".to_owned(),
        "    _set_all(".to_owned(),
        "        Model(), Model(), Model(), Model(), Model(),".to_owned(),
        "        Model(), Model(), Model(), Model(), Model(),".to_owned(),
        "    )".to_owned(),
        String::new(),
        String::new(),
        "def one_old(old: Model) -> None:".to_owned(),
        "    _set_all(".to_owned(),
        "        Model(), Model(), Model(), Model(), Model(),".to_owned(),
        "        Model(), Model(), Model(), Model(), old,".to_owned(),
        "    )".to_owned(),
    ]);
    let p = Project::new("bounds_nine_plus_fresh_params");
    p.write("pyproject.toml", config)
        .write("m.py", &(lines.join("\n") + "\n"));
    let found = check(&p);
    let writes: Vec<(&str, u64)> = found
        .iter()
        .filter(|d| d["rule_code"] == "MUT201")
        .map(|d| (d["qualname"].as_str().unwrap(), d["line"].as_u64().unwrap()))
        .collect();
    assert_eq!(
        writes,
        vec![("Model.__init__", 7), ("one_old", 37)],
        "{found:#?}"
    );
}

/// Per-line `# heki: ignore[MUT201]` in uncalled private helpers, `asyncio.create_task`
/// callbacks, and public functions stays pinned to each statement's exact `own` span, while
/// mixed allowed and disallowed protocols through one private helper still report only the
/// disallowed protocol write.
#[test]
fn per_line_ignore_on_own_sites_and_mixed_protocols_through_private_helper() {
    let config = "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT201\"]\n\n\
        [[tool.heki.write-owners]]\nname = \"model\"\ntargets = [\"Model.x\"]\n\
        allowed-writers = [\"Model.owner\"]\nallowed-protocols = [\"AllowedProto\"]\n";
    let src = r#"import asyncio
from typing import Protocol


class AllowedProto(Protocol):
    x: int


class DeniedProto(Protocol):
    x: int


class Model:
    def __init__(self) -> None:
        self.x = 0

    def owner(self) -> None:
        self.x = 1


def _uncalled(m: Model) -> None:
    m.x = 1  # heki: ignore[MUT201]
    m.x = 2


async def _task_worker(m: Model) -> None:
    m.x = 1  # heki: ignore[MUT201]
    m.x = 2


async def spawn(m: Model) -> None:
    asyncio.create_task(_task_worker(m))


def public_writer(m: Model) -> None:
    m.x = 1  # heki: ignore[MUT201]
    m.x = 2


def _via_protocols(a: AllowedProto, b: DeniedProto) -> None:
    a.x = 1
    b.x = 2


GLOBAL_MODEL = Model()


def _via_shared_protocol_target() -> None:
    a: AllowedProto = GLOBAL_MODEL
    a.x = 1
    b: DeniedProto = GLOBAL_MODEL
    b.x = 2


def call_protocols(m: Model) -> None:
    _via_protocols(m, m)
    _via_shared_protocol_target()
"#;
    let p = Project::new("bounds_own_ignore_and_mixed_protocols");
    p.write("pyproject.toml", config).write("m.py", src);
    let found = check(&p);
    let writes: Vec<(&str, u64, u64)> = found
        .iter()
        .filter(|d| d["rule_code"] == "MUT201")
        .map(|d| {
            (
                d["qualname"].as_str().unwrap(),
                d["line"].as_u64().unwrap(),
                d["sites"].as_u64().unwrap_or(1),
            )
        })
        .collect();
    assert_eq!(
        writes,
        vec![
            ("_uncalled", 23, 1),
            ("_task_worker", 28, 1),
            ("public_writer", 37, 1),
            ("call_protocols", 56, 1),
            ("call_protocols", 57, 1),
        ],
        "{found:#?}"
    );
}

/// Deep `LOCK` vs `PEER` wrapper chains, unguarded longer paths, widening past four incomparable
/// locks, `other._z(self)` lock isolation, recursive private helper cycles, and `EFF117`
/// independence when `guarded-by` is absent.
#[test]
fn guarded_by_deep_lock_chains_widening_and_eff117_independence() {
    let guarded_config = "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT201\"]\n\n\
        [[tool.heki.write-owners]]\nname = \"model\"\ntargets = [\"Model.x\"]\n\
        guarded-by = \"m.LOCK\"\n\n\
        [[tool.heki.write-owners]]\nname = \"box\"\ntargets = [\"Box.v\"]\n\
        guarded-by = \"m.Box._lock\"\n";
    let src = r#"import threading

LOCK = threading.Lock()
PEER = threading.Lock()
L1 = threading.Lock()
L2 = threading.Lock()
L3 = threading.Lock()
L4 = threading.Lock()
L5 = threading.Lock()


class Model:
    def __init__(self) -> None:
        self.x = 0


class Box:
    def __init__(self) -> None:
        self._lock = threading.Lock()
        self.v = 0

    def _z(self, target: "Box") -> None:
        with self._lock:
            target.v = 1

    def wrong_receiver_lock(self, other: "Box") -> None:
        other._z(self)


def _leaf(m: Model) -> None:
    m.x = 1


def _w1(m: Model) -> None:
    _leaf(m)


def _w2(m: Model) -> None:
    _w1(m)


def lock_and_peer(m: Model) -> None:
    with LOCK:
        _leaf(m)
    with PEER:
        _w2(m)


def lock_and_bare(m: Model) -> None:
    with LOCK:
        _leaf(m)
    _w2(m)


def _five_locks(m: Model) -> None:
    with LOCK:
        _leaf(m)
    with L1:
        _leaf(m)
    with L2:
        _leaf(m)
    with L3:
        _leaf(m)
    with L4:
        _leaf(m)
    with L5:
        _leaf(m)


def call_five_locks(m: Model) -> None:
    _five_locks(m)


def _five_common(m: Model) -> None:
    with LOCK:
        with L1:
            _leaf(m)
        with L2:
            _leaf(m)
        with L3:
            _leaf(m)
        with L4:
            _leaf(m)
        with L5:
            _leaf(m)


def call_five_common(m: Model) -> None:
    _five_common(m)


def _locked_helper(m: Model) -> None:
    with LOCK:
        m.x = 2


def call_locked_helper(m: Model) -> None:
    _locked_helper(m)


def _untyped_mut(obj) -> None:
    obj.x = 3


def _locked_indirect(m: Model) -> None:
    with LOCK:
        _untyped_mut(m)


def call_locked_indirect(m: Model) -> None:
    _locked_indirect(m)


def _cyc_a(m: Model, n: int) -> None:
    m.x = 1
    if n > 0:
        _cyc_b(m, n - 1)


def _cyc_b(m: Model, n: int) -> None:
    _cyc_a(m, n)
    _cyc_c(m)


def _cyc_c(m: Model) -> None:
    m.x = 2


def call_cycle(m: Model) -> None:
    with LOCK:
        _cyc_a(m, 1)
"#;
    let p = Project::new("bounds_guarded_deep_chains");
    p.write("pyproject.toml", guarded_config).write("m.py", src);
    let found = check(&p);
    let writes: Vec<(&str, u64)> = found
        .iter()
        .filter(|d| d["rule_code"] == "MUT201")
        .map(|d| (d["qualname"].as_str().unwrap(), d["line"].as_u64().unwrap()))
        .collect();
    assert_eq!(
        writes,
        vec![
            ("Box.wrong_receiver_lock", 27),
            ("lock_and_peer", 46),
            ("lock_and_bare", 52),
            ("call_five_locks", 71),
        ],
        "{found:#?}"
    );

    // Without `guarded-by`, enabling `EFF117` must never alter `MUT201` report counts.
    let unguarded_mut = "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT201\"]\n\n\
        [[tool.heki.write-owners]]\nname = \"model\"\ntargets = [\"Model.x\"]\n\
        allowed-writers = [\"Model.*\"]\n";
    let unguarded_both = unguarded_mut.replace("[\"MUT201\"]", "[\"MUT201\", \"EFF117\"]");
    let p1 = Project::new("bounds_eff117_indep_mut");
    p1.write("pyproject.toml", unguarded_mut).write("m.py", src);
    let p2 = Project::new("bounds_eff117_indep_both");
    p2.write("pyproject.toml", &unguarded_both)
        .write("m.py", src);
    let mut201_only: Vec<Value> = check(&p1)
        .into_iter()
        .filter(|d| d["rule_code"] == "MUT201")
        .collect();
    let mut201_with_eff117: Vec<Value> = check(&p2)
        .into_iter()
        .filter(|d| d["rule_code"] == "MUT201")
        .collect();
    assert_eq!(mut201_only, mut201_with_eff117);
}

/// Public callee writes never suppress a caller's own untyped `setattr` write on the same object,
/// distinct argument bindings to the same untyped helper stay separate in both call orders, and
/// repeated indirect helper calls stay linear.
#[test]
fn indirect_helper_bindings_public_callee_dedup_and_linear_calls() {
    let config = "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT201\", \"EFF201\"]\n\n\
        [[tool.heki.write-owners]]\nname = \"model\"\ntargets = [\"Model.x\"]\n\
        allowed-writers = [\"ok\", \"allowed_clear\"]\n\n\
        [[tool.heki.effect-boundaries]]\nname = \"pure\"\nscopes = [\"run\"]\n\
        forbid-writes = [\"Model.x\"]\nallow-calls = [\"ok\"]\n";
    let src = r#"class Model:
    def __init__(self) -> None:
        self.x: list[int] = []


def ok(m: Model) -> None:
    m.x = [1]


def bad(m) -> None:
    ok(m)
    setattr(m, "x", [2])


def run(m: Model) -> None:
    bad(m)


def allowed_clear(xs: list[int]) -> None:
    xs.clear()


def _mut(a, b) -> None:
    allowed_clear(a)
    b.clear()


def _wrap_first(m: Model) -> None:
    _mut(m.x, [])
    _mut([], m.x)


def _wrap_second(m: Model) -> None:
    _mut([], m.x)
    _mut(m.x, [])


def call_first(m: Model) -> None:
    _wrap_first(m)


def call_second(m: Model) -> None:
    _wrap_second(m)
"#;
    let p = Project::new("bounds_indirect_bindings_and_public_dedup");
    p.write("pyproject.toml", config).write("m.py", src);
    let found = check(&p);
    let mut201: Vec<(&str, u64, u64)> = found
        .iter()
        .filter(|d| d["rule_code"] == "MUT201")
        .map(|d| {
            (
                d["qualname"].as_str().unwrap(),
                d["line"].as_u64().unwrap(),
                d["sites"].as_u64().unwrap_or(1),
            )
        })
        .collect();
    assert_eq!(
        mut201,
        vec![
            ("run", 16, 1),
            ("call_first", 39, 1),
            ("call_second", 43, 1),
        ],
        "{found:#?}"
    );
    assert!(
        found
            .iter()
            .any(|d| d["rule_code"] == "EFF201" && d["qualname"] == "run"),
        "{found:#?}"
    );

    // Many repeated indirect helper calls inside one private wrapper collapse into one template.
    let mut lines = vec![
        "class Model:".to_owned(),
        "    def __init__(self) -> None:".to_owned(),
        "        self.x: list[int] = []".to_owned(),
        String::new(),
        "def _mut(a, b) -> None:".to_owned(),
        "    a.clear()".to_owned(),
        String::new(),
        "def _wrap(m: Model) -> None:".to_owned(),
    ];
    for _ in 0..400 {
        lines.push("    _mut(m.x, [])".to_owned());
    }
    lines.push(String::new());
    lines.push("def top(m: Model) -> None:".to_owned());
    lines.push("    _wrap(m)".to_owned());
    let cfg = "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT201\"]\n\n\
        [[tool.heki.write-owners]]\nname = \"model\"\ntargets = [\"Model.x\"]\n\
        allowed-writers = [\"Model.*\"]\n";
    let p2 = Project::new("bounds_many_indirect_helper_calls");
    p2.write("pyproject.toml", cfg)
        .write("m.py", &(lines.join("\n") + "\n"));
    let found2 = check(&p2);
    let top: Vec<u64> = found2
        .iter()
        .filter(|d| d["rule_code"] == "MUT201" && d["qualname"] == "top")
        .map(|d| d["sites"].as_u64().unwrap_or(1))
        .collect();
    assert_eq!(top, vec![400], "{found2:#?}");

    // Counted growth check: N calls to `_mut(m.x, [])` inside one wrapper stay linear.
    let indirect_shape = |n: usize| {
        let mut s = vec![
            "class Model:".to_owned(),
            "    def __init__(self) -> None:".to_owned(),
            "        self.x: list[int] = []".to_owned(),
            String::new(),
            "def _mut(a, b) -> None:".to_owned(),
            "    a.clear()".to_owned(),
            String::new(),
            "def _wrap(m: Model) -> None:".to_owned(),
        ];
        for _ in 0..n {
            s.push("    _mut(m.x, [])".to_owned());
        }
        s.push(String::new());
        s.push("def top(m: Model) -> None:".to_owned());
        s.push("    _wrap(m)".to_owned());
        let p = Project::new(&format!("bounds_indirect_linear_{n}"));
        p.write("pyproject.toml", cfg)
            .write("m.py", &(s.join("\n") + "\n"));
        p
    };
    let linear_found = check_linear(200, indirect_shape);
    let linear_sites: Vec<u64> = linear_found
        .iter()
        .filter(|d| d["rule_code"] == "MUT201" && d["qualname"] == "top")
        .map(|d| d["sites"].as_u64().unwrap_or(1))
        .collect();
    assert_eq!(linear_sites, vec![200], "{linear_found:#?}");
}

/// Condition aliases normalize before lock-set widening, singleton receivers bound many distinct
/// locks, and disjoint fresh/guarded/self-exempt/escaping origins keep exact counts.
#[test]
fn condition_aliases_singleton_locks_and_disjoint_origin_exemptions() {
    let config = "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT201\"]\n\n\
        [[tool.heki.write-owners]]\nname = \"guarded\"\ntargets = [\"Model.x\"]\n\
        guarded-by = \"m.LOCK\"\n\n\
        [[tool.heki.write-owners]]\nname = \"fresh\"\ntargets = [\"Item.v\"]\n\
        allowed-writers = [\"Item.*\"]\nfresh-objects = \"allow\"\n\n\
        [[tool.heki.write-owners]]\nname = \"scoped\"\ntargets = [\"Node.v\"]\n\
        allowed-writers = [\"Node.other_owner\"]\nunresolved = \"report\"\n";
    let mut lines = vec![
        "import threading".to_owned(),
        String::new(),
        "LOCK = threading.Lock()".to_owned(),
        "C1 = threading.Condition(LOCK)".to_owned(),
        "C2 = threading.Condition(LOCK)".to_owned(),
        "C3 = threading.Condition(LOCK)".to_owned(),
        "C4 = threading.Condition(LOCK)".to_owned(),
        "C5 = threading.Condition(LOCK)".to_owned(),
    ];
    for i in 0..16 {
        lines.push(format!("L{i} = threading.Lock()"));
    }
    lines.extend(
        [
            "",
            "class Model:",
            "    def __init__(self) -> None:",
            "        self.x = 0",
            "",
            "def _leaf(m: Model) -> None:",
            "    m.x = 1",
            "",
            "def _five_conditions(m: Model) -> None:",
            "    with C1:",
            "        _leaf(m)",
            "    with C2:",
            "        _leaf(m)",
            "    with C3:",
            "        _leaf(m)",
            "    with C4:",
            "        _leaf(m)",
            "    with C5:",
            "        _leaf(m)",
            "",
            "def call_conditions(m: Model) -> None:",
            "    _five_conditions(m)",
            "",
            "def _many_locks(m: Model) -> None:",
        ]
        .into_iter()
        .map(str::to_owned),
    );
    for i in 0..16 {
        lines.push(format!("    with L{i}:"));
        lines.push("        _leaf(m)".to_owned());
    }
    lines.extend(
        [
            "",
            "def call_many_locks(m: Model) -> None:",
            "    _many_locks(m)",
            "",
            "def _mixed_guard(m: Model) -> None:",
            "    m.x = 1",
            "    with LOCK:",
            "        m.x = 2",
            "",
            "def call_mixed_guard(m: Model) -> None:",
            "    _mixed_guard(m)",
            "",
            "class Item:",
            "    def __init__(self) -> None:",
            "        self.v = 0",
            "",
            "def _mixed_fresh(existing: Item) -> Item:",
            "    fresh = Item()",
            "    fresh.v = 1",
            "    existing.v = 2",
            "    return fresh",
            "",
            "def call_mixed_fresh(existing: Item) -> Item:",
            "    return _mixed_fresh(existing)",
            "",
            "class Node:",
            "    def __init__(self, other: \"Node\", flag: bool) -> None:",
            "        self.v = 0",
            "        _multi_self(other, other, self, flag)",
            "",
            "    def other_owner(self) -> None:",
            "        self.v = 0",
            "",
            "def _multi_self(a: Node, b: Node, c: Node, flag: bool) -> None:",
            "    x = a if flag else b",
            "    x.v = 1",
            "    y = a if flag else (b if not flag else c)",
            "    y.v = 2",
            "",
            "def _escaping(n: Node) -> None:",
            "    n.v = 1",
            "",
            "def _delegating(n: Node) -> None:",
            "    n.v = 2",
            "",
            "def export_cb():",
            "    return _escaping",
            "",
            "def call_both(n: Node) -> None:",
            "    _escaping(n)",
            "    _delegating(n)",
        ]
        .into_iter()
        .map(str::to_owned),
    );
    let p = Project::new("bounds_conditions_singleton_locks_and_disjoint");
    p.write("pyproject.toml", config)
        .write("m.py", &(lines.join("\n") + "\n"));
    let found = check(&p);
    let writes: Vec<(&str, u64)> = found
        .iter()
        .filter(|d| d["rule_code"] == "MUT201")
        .map(|d| {
            (
                d["qualname"].as_str().unwrap(),
                d["sites"].as_u64().unwrap_or(1),
            )
        })
        .collect();
    assert_eq!(
        writes,
        vec![
            ("call_many_locks", 1),
            ("call_mixed_guard", 1),
            ("call_mixed_fresh", 1),
            ("Node.__init__", 1),
            ("_escaping", 1),
            ("call_both", 1),
        ],
        "{found:#?}"
    );
}

/// Disjoint origins keep separate reporting call sites and fresh exemptions, indirect helper
/// wrappers keep separate escape/delegation boundaries, fresh lock widening preserves locked
/// non-fresh calls, condition contracts resolve against receiver classes (including inherited
/// conditions), comparable receiver masks prune before widening, and unrelated guarded contracts
/// never duplicate unguarded reports.
#[test]
fn write_site_propagation_preserves_call_sites_boundaries_conditions_and_masks() {
    let config = "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT201\"]\n\n\
        [[tool.heki.write-owners]]\nname = \"fresh_set\"\ntargets = [\"Pair.x\"]\n\
        allowed-writers = [\"Pair.ok\"]\nfresh-objects = \"allow\"\n\n\
        [[tool.heki.write-owners]]\nname = \"indirect_esc\"\ntargets = [\"Wrap.x\"]\n\
        allowed-writers = [\"Wrap.ok\"]\nunresolved = \"report\"\n\n\
        [[tool.heki.write-owners]]\nname = \"fresh_lock\"\ntargets = [\"Guarded.x\"]\n\
        guarded-by = \"m.LOCK\"\nfresh-objects = \"allow\"\n\n\
        [[tool.heki.write-owners]]\nname = \"cond_attr\"\ntargets = [\"CondBox.x\"]\n\
        guarded-by = \"m.CondBox.cond\"\n\n\
        [[tool.heki.write-owners]]\nname = \"inherited_cond\"\ntargets = [\"SubBox.x\"]\n\
        guarded-by = \"m.BaseBox._lock\"\n\n\
        [[tool.heki.write-owners]]\nname = \"comparable\"\ntargets = [\"InitModel.x\"]\n\
        allowed-writers = [\"InitModel.ok\"]\n";
    let src = r#"import threading

LOCK = threading.Lock()
L0 = threading.Lock()
L1 = threading.Lock()
L2 = threading.Lock()
L3 = threading.Lock()
L4 = threading.Lock()
L5 = threading.Lock()
L6 = threading.Lock()
L7 = threading.Lock()
L8 = threading.Lock()
L9 = threading.Lock()


class Pair:
    def __init__(self) -> None:
        self.x = 0

    def ok(self) -> None:
        self.x = 1


EXISTING_PAIR = Pair()


def _set_pair(a: Pair, b: Pair) -> None:
    a.x = 1
    b.x = 2


def suppress_first_call(m: Pair) -> None:
    _set_pair(m, Pair())  # heki: ignore[MUT201]
    _set_pair(Pair(), m)


def mixed_fresh_pair() -> None:
    _set_pair(Pair(), Pair())
    _set_pair(EXISTING_PAIR, Pair())


class Wrap:
    def __init__(self) -> None:
        self.x: list[int] = []

    def ok(self) -> None:
        self.x.clear()


def _change(xs) -> None:
    xs.clear()


def _wrap_esc(w: Wrap) -> None:
    _change(w.x)


def _wrap_del(w: Wrap) -> None:
    _change(w.x)


def export_wrap():
    return _wrap_esc


def call_wraps(w: Wrap) -> None:
    _wrap_esc(w)
    _wrap_del(w)


class Guarded:
    def __init__(self) -> None:
        self.x = 0


EXISTING_GUARDED = Guarded()


def _write_guarded(g: Guarded) -> None:
    g.x = 1


def locked_plus_many_fresh() -> None:
    with LOCK:
        _write_guarded(EXISTING_GUARDED)
    with L0:
        _write_guarded(Guarded())
    with L1:
        _write_guarded(Guarded())
    with L2:
        _write_guarded(Guarded())
    with L3:
        _write_guarded(Guarded())
    with L4:
        _write_guarded(Guarded())
    with L5:
        _write_guarded(Guarded())
    with L6:
        _write_guarded(Guarded())
    with L7:
        _write_guarded(Guarded())
    with L8:
        _write_guarded(Guarded())
    with L9:
        _write_guarded(Guarded())


class CondBox:
    def __init__(self) -> None:
        self.cond = threading.Condition(LOCK)
        self.x = 0

    def _set_locked(self) -> None:
        with self.cond:
            self.x = 1

    def _set_raw(self) -> None:
        self.x = 2

    def call_inner_locked(self) -> None:
        self._set_locked()

    def call_outer_locked(self) -> None:
        with self.cond:
            self._set_raw()


class BaseBox:
    def __init__(self) -> None:
        self._lock = threading.Lock()
        self.c1 = threading.Condition(self._lock)
        self.c2 = threading.Condition(self._lock)
        self.c3 = threading.Condition(self._lock)
        self.c4 = threading.Condition(self._lock)
        self.c5 = threading.Condition(self._lock)
        self.x = 0


class SubBox(BaseBox):
    def _w(self) -> None:
        self.x = 1

    def use_inherited_conditions(self) -> None:
        with self.c1:
            self._w()
        with self.c2:
            self._w()
        with self.c3:
            self._w()
        with self.c4:
            self._w()
        with self.c5:
            self._w()


class InitModel:
    def __init__(
        self,
        p0: "InitModel",
        p1: "InitModel",
        p2: "InitModel",
        p3: "InitModel",
        p4: "InitModel",
        p5: "InitModel",
        p6: "InitModel",
        p7: "InitModel",
        p8: "InitModel",
        flag: bool,
    ) -> None:
        self.x = 0
        _write_init(self if flag else p0)
        _write_init(self if flag else (p0 if not flag else p1))
        _write_init(self if flag else (p0 if not flag else p2))
        _write_init(self if flag else (p0 if not flag else p3))
        _write_init(self if flag else (p0 if not flag else p4))
        _write_init(self if flag else (p0 if not flag else p5))
        _write_init(self if flag else (p0 if not flag else p6))
        _write_init(self if flag else (p0 if not flag else p7))
        _write_init(self if flag else (p0 if not flag else p8))

    def ok(self) -> None:
        self.x = 1


def _write_init(m: InitModel) -> None:
    m.x = 1
"#;
    let p = Project::new("bounds_write_site_edge_cases");
    p.write("pyproject.toml", config).write("m.py", src);
    let found = check(&p);
    let writes: Vec<(&str, u64, u64)> = found
        .iter()
        .filter(|d| d["rule_code"] == "MUT201")
        .map(|d| {
            (
                d["qualname"].as_str().unwrap(),
                d["line"].as_u64().unwrap(),
                d["sites"].as_u64().unwrap_or(1),
            )
        })
        .collect();
    assert_eq!(
        writes,
        vec![
            ("suppress_first_call", 34, 1),
            ("mixed_fresh_pair", 38, 1),
            ("_wrap_esc", 55, 1),
            ("call_wraps", 68, 1),
        ],
        "{found:#?}"
    );

    // Adding an unrelated `guarded-by` contract must never duplicate an unguarded contract's report.
    let unguarded_src = r#"import threading

LOCK = threading.Lock()


class Model:
    def __init__(self) -> None:
        self.x = 0
        self.y = 0

    def ok(self) -> None:
        self.x = 1


def _touch(m: Model) -> None:
    m.x = 1


def caller(m: Model) -> None:
    with LOCK:
        _touch(m)
    _touch(m)
"#;
    let base_cfg = "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT201\"]\n\n\
        [[tool.heki.write-owners]]\nname = \"mx\"\ntargets = [\"Model.x\"]\n\
        allowed-writers = [\"Model.ok\"]\n";
    let with_guard_cfg = format!(
        "{base_cfg}\n[[tool.heki.write-owners]]\nname = \"my\"\ntargets = [\"Model.y\"]\n\
         guarded-by = \"m.LOCK\"\n"
    );
    let p_base = Project::new("bounds_unrelated_guard_base");
    p_base
        .write("pyproject.toml", base_cfg)
        .write("m.py", unguarded_src);
    let p_with = Project::new("bounds_unrelated_guard_with");
    p_with
        .write("pyproject.toml", &with_guard_cfg)
        .write("m.py", unguarded_src);
    assert_eq!(check(&p_base), check(&p_with));

    // Warm-cache check after editing an unrelated file must match cold check (value-based dedup).
    let p_warm = Project::new("bounds_unrelated_guard_warm");
    p_warm
        .write("pyproject.toml", &with_guard_cfg)
        .write("m.py", unguarded_src)
        .write("other.py", "X = 1\n");
    let run_cached = |no_cache: bool| {
        let mut cmd = common::heki_command();
        cmd.arg("check")
            .args(["--output-format", "json", "."])
            .current_dir(&p_warm.dir);
        if no_cache {
            cmd.arg("--no-cache");
        } else {
            cmd.env_remove("HEKI_NO_CACHE");
        }
        let out = cmd.output().expect("heki check");
        serde_json::from_slice::<Value>(&out.stdout).expect("json")
    };
    let cold_first = run_cached(false);
    p_warm.write("other.py", "X = 2\n");
    let warm_after = run_cached(false);
    let cold_after = run_cached(true);
    assert_eq!(cold_first, warm_after);
    assert_eq!(warm_after, cold_after);

    // Transitive public wrapper writes never mask an unrelated untyped `setattr`, rewritten
    // one-hop generators are judged in lexical-only configs, container-method mutations retain
    // call-site locks, and receiver condition contracts match held global locks.
    let extra_cfg = "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT201\", \"EFF201\"]\n\n\
        [[tool.heki.write-owners]]\nname = \"pub_mask\"\ntargets = [\"Obj.x\"]\n\
        allowed-writers = [\"ok_obj\"]\n\n\
        [[tool.heki.effect-boundaries]]\nname = \"pure_obj\"\nscopes = [\"run_obj\"]\n\
        forbid-writes = [\"Obj.x\"]\nallow-calls = [\"ok_obj\"]\n\n\
        [[tool.heki.write-owners]]\nname = \"dict_sub\"\ntargets = [\"Holder.items\"]\n\
        guarded-by = \"m.LOCK\"\n\n\
        [[tool.heki.write-owners]]\nname = \"cond_global\"\ntargets = [\"CondHolder.y\"]\n\
        guarded-by = \"m.CondHolder.cond\"\n";
    let extra_src = r#"import threading

LOCK = threading.Lock()


class Obj:
    def __init__(self) -> None:
        self.x = 0


ONE = Obj()
TWO = Obj()


def ok_obj() -> None:
    ONE.x = 1


def plain() -> None:
    ok_obj()


def bad_obj(m) -> None:
    plain()
    setattr(m, "x", 2)


def run_obj() -> None:
    bad_obj(TWO)


class Store(dict):
    def put(self, k: str, v: int) -> None:
        self[k] = v


class Holder:
    def __init__(self) -> None:
        self.items = Store()


def _put_locked(h: Holder) -> None:
    with LOCK:
        h.items.put("a", 1)


def call_put_locked(h: Holder) -> None:
    _put_locked(h)


class CondHolder:
    def __init__(self) -> None:
        self.cond = threading.Condition(LOCK)
        self.y = 0

    def _set_y(self) -> None:
        with LOCK:
            self.y = 1

    def call_set_y(self) -> None:
        self._set_y()
"#;
    let p_extra = Project::new("bounds_public_mask_dict_sub_and_cond_global");
    p_extra
        .write("pyproject.toml", extra_cfg)
        .write("m.py", extra_src);
    let found_extra = check(&p_extra);
    let codes_extra: Vec<(&str, &str)> = found_extra
        .iter()
        .filter(|d| d["rule_code"] == "MUT201" || d["rule_code"] == "EFF201")
        .map(|d| {
            (
                d["rule_code"].as_str().unwrap(),
                d["qualname"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        codes_extra,
        vec![("EFF201", "run_obj"), ("MUT201", "run_obj")],
        "{found_extra:#?}"
    );

    let lex_cfg = "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT201\"]\n\n\
        [[tool.heki.write-owners]]\nname = \"lex\"\ntargets = [\"Bag.xs\"]\n\
        allowed-writers = [\"Bag.ok\"]\nattribution = \"lexical\"\n";
    let lex_src = r#"class Bag:
    def __init__(self) -> None:
        self.xs: list[int] = []

    def ok(self) -> None:
        self.xs.clear()


def _gen(xs):
    xs.clear()
    yield 1


def stream(b: Bag):
    return _gen(b.xs)


def run_lex(b: Bag) -> None:
    for _ in stream(b):
        pass
"#;
    let p_lex = Project::new("bounds_lexical_rewritten_generator");
    p_lex
        .write("pyproject.toml", lex_cfg)
        .write("m.py", lex_src);
    let found_lex = check(&p_lex);
    let lex_hits: Vec<&str> = found_lex
        .iter()
        .filter(|d| d["rule_code"] == "MUT201")
        .map(|d| d["qualname"].as_str().unwrap())
        .collect();
    assert_eq!(lex_hits, vec!["run_lex"], "{found_lex:#?}");
}
