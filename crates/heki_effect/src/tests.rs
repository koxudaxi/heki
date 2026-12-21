//! `heki_effect` tests. The five gates of the effect engine (milestone M4) are
//! marked `gate_1` .. `gate_5`; the rest pin the resolver and local-extraction rules.

use super::*;
use ExecEffectKind::*;
use heki_ast::parse_module;
use heki_env::{PythonVersion, RuntimeProfile};
use heki_ir::build_module_ir;
use heki_kb::EffectiveEcosystemKb;
use heki_semantic::analyze_module;
use std::path::Path;

struct Built {
    path: PathBuf,
    module_name: String,
    is_package: bool,
    semantic: SemanticModel,
    ir: ModuleIr,
    hash: String,
}

fn build(rel: &str, src: &str) -> Built {
    let (module_name, is_package) = module_name_for_path(Path::new(rel)).unwrap();
    let parsed = parse_module(src).expect("valid python");
    let profile = RuntimeProfile::from(PythonVersion::PY315);
    let semantic = analyze_module(&parsed, src, profile);
    let ir = build_module_ir(&parsed, src, &semantic, profile);
    Built {
        path: PathBuf::from(rel),
        module_name,
        is_package,
        semantic,
        ir,
        hash: format!("{}", src.len()),
    }
}

fn input(b: &Built) -> ModuleInput<'_> {
    ModuleInput {
        path: b.path.clone(),
        rel_path: b.path.to_string_lossy().replace('\\', "/"),
        module_name: b.module_name.clone(),
        source: "",
        is_package: b.is_package,
        root_package: None,
        test_module: false,
        content_hash: b.hash.clone(),
        semantic: &b.semantic,
        ir: &b.ir,
    }
}

fn kb() -> EffectiveEcosystemKb {
    EffectiveEcosystemKb::load_builtin(&[]).unwrap()
}

fn project(files: &[(&str, &str)]) -> ProjectIndex {
    let built: Vec<Built> = files.iter().map(|(rel, src)| build(rel, src)).collect();
    let inputs: Vec<ModuleInput<'_>> = built.iter().map(input).collect();
    analyze_project(&inputs, &kb())
}

fn key(module: &str, qualname: &str) -> FuncKey {
    FuncKey {
        module: module.into(),
        qualname: qualname.into(),
    }
}

fn summary<'a>(index: &'a ProjectIndex, module: &str, qualname: &str) -> &'a EffectSummary {
    index
        .summary(&key(module, qualname))
        .unwrap_or_else(|| panic!("no summary for {module}.{qualname}"))
}

fn chain_callees(s: &EffectSummary, e: ExecEffectKind) -> Vec<String> {
    s.exec_chains
        .get(&e)
        .unwrap_or_else(|| panic!("no chain for {e:?}: {:?}", s.exec_chains))
        .iter()
        .map(|h| h.callee.clone())
        .collect()
}

fn set<T: Ord + Clone>(items: &[T]) -> BTreeSet<T> {
    items.iter().cloned().collect()
}

// =================================================================== gate 1: 2-5 hop chains

const NET_PY: &str = r#"
import time
import requests

def fetch(url):
    return requests.get(url)

def nap():
    time.sleep(1)

def ping(n):
    if n:
        return pong(n - 1)

def pong(n):
    time.sleep(0.1)
    return ping(n)
"#;

const SVC_PY: &str = r#"
from pkg.net import fetch, nap
from . import net

def h1(u):
    return fetch(u)

def h2(u):
    return h1(u)

def h3(u):
    return h2(u)

def h4(u):
    nap()
    return h3(u)

def h5(u):
    return h4(u)

def both(u):
    h3(u)
    return net.fetch(u)
"#;

#[test]
fn gate_1_indirect_blocking_net_and_sleep_with_shortest_chains() {
    let index = project(&[
        ("pkg/__init__.py", ""),
        ("pkg/net.py", NET_PY),
        ("pkg/svc.py", SVC_PY),
    ]);

    let fetch = summary(&index, "pkg.net", "fetch");
    assert_eq!(
        fetch.direct_exec_effects,
        set(&[BlockingNet, UnpooledClientAlloc])
    );
    assert_eq!(chain_callees(fetch, BlockingNet), vec!["requests.get"]);

    // 2 hops (h1) .. 5 project hops (h5), across modules.
    for (name, hops) in [("h1", 1), ("h2", 2), ("h3", 3), ("h4", 4), ("h5", 5)] {
        let s = summary(&index, "pkg.svc", name);
        assert!(s.direct_exec_effects.is_empty(), "{name}");
        assert!(s.transitive_exec_effects.contains(&BlockingNet), "{name}");
        assert_eq!(chain_callees(s, BlockingNet).len(), hops + 1, "{name}");
    }
    let h5 = summary(&index, "pkg.svc", "h5");
    assert_eq!(
        chain_callees(h5, BlockingNet),
        vec![
            "pkg.svc.h4",
            "pkg.svc.h3",
            "pkg.svc.h2",
            "pkg.svc.h1",
            "pkg.net.fetch",
            "requests.get"
        ]
    );
    assert_eq!(
        chain_callees(h5, Sleep),
        vec!["pkg.svc.h4", "pkg.net.nap", "time.sleep"]
    );
    let chain = &h5.exec_chains[&Sleep];
    assert_eq!(chain[0].caller, key("pkg.svc", "h5"));
    assert_eq!(chain[0].path, PathBuf::from("pkg/svc.py"));
    assert_eq!(chain[2].path, PathBuf::from("pkg/net.py"));

    // The shortest of two chains wins (`net.fetch` via `from . import net`, not via h3).
    let both = summary(&index, "pkg.svc", "both");
    assert_eq!(
        chain_callees(both, BlockingNet),
        vec!["pkg.net.fetch", "requests.get"]
    );

    // Recursion (one SCC) converges and both members see the effect.
    let ping = summary(&index, "pkg.net", "ping");
    assert_eq!(
        chain_callees(ping, Sleep),
        vec!["pkg.net.pong", "time.sleep"]
    );
    assert!(
        summary(&index, "pkg.net", "pong")
            .direct_exec_effects
            .contains(&Sleep)
    );
}

// =================================================================== gate 2: offload wrappers

const OFFLOAD_PY: &str = r#"
import asyncio
import time

def blocking():
    time.sleep(1)

def in_thread(fn, *args):
    return asyncio.to_thread(fn, *args)

def in_thread_twice(func):
    return in_thread(func)

def submit(loop: asyncio.AbstractEventLoop, fn):
    return loop.run_in_executor(None, fn)

async def handler():
    await in_thread(blocking)
    await in_thread_twice(blocking)
    await asyncio.to_thread(blocking)

async def bad():
    blocking()
"#;

#[test]
fn gate_2_in_thread_wrapper_offload_blocks_propagation() {
    let index = project(&[("app.py", OFFLOAD_PY)]);
    assert_eq!(
        summary(&index, "app", "in_thread").offloads_blocking_params,
        0b1
    );
    // Propagated through the user wrapper's wrapper.
    assert_eq!(
        summary(&index, "app", "in_thread_twice").offloads_blocking_params,
        0b1
    );
    // `loop: asyncio.AbstractEventLoop` (Priority 2) -> `run_in_executor` offloads arg 1 = `fn`.
    assert_eq!(
        summary(&index, "app", "submit").offloads_blocking_params,
        0b10
    );

    let handler = summary(&index, "app", "handler");
    assert!(!handler.transitive_exec_effects.contains(&Sleep));
    assert!(handler.direct_exec_effects.is_empty());

    let reports = boundary_reports(&index);
    let funcs: Vec<&str> = reports
        .iter()
        .map(|r| r.function.qualname.as_str())
        .collect();
    assert_eq!(funcs, vec!["bad"]);
    assert_eq!(reports[0].root_cause, "time.sleep");
}

// =================================================================== gate 3: boundary-only

const BOUNDARY_PY: &str = r#"
import time

def c():
    time.sleep(1)

async def b():
    c()

async def a():
    await b()

async def d():
    b()
"#;

#[test]
fn gate_3_boundary_only_reports_first_sync_crossing() {
    let index = project(&[("flow.py", BOUNDARY_PY)]);
    let reports = boundary_reports(&index);
    assert_eq!(reports.len(), 1, "{reports:#?}");
    let r = &reports[0];
    assert_eq!(r.function, key("flow", "b"));
    assert_eq!(r.effect, Sleep);
    assert_eq!(r.root_cause, "time.sleep");
    let callees: Vec<&str> = r.chain.iter().map(|h| h.callee.as_str()).collect();
    assert_eq!(callees, vec!["flow.c", "time.sleep"]);

    // `a` does block transitively (it awaits `b`) but is not reported.
    assert!(
        summary(&index, "flow", "a")
            .transitive_exec_effects
            .contains(&Sleep)
    );
    // `d` only creates the coroutine: nothing runs there.
    assert!(
        !summary(&index, "flow", "d")
            .transitive_exec_effects
            .contains(&Sleep)
    );
}

const ASYNC_FILTERS_PY: &str = r#"
import asyncio
import time
import requests
from sqlalchemy.ext.asyncio import AsyncSession

async def awaited_sync_api(s: requests.Session):
    await s.get("u")

async def awaited_async_db(db: AsyncSession):
    await db.execute("select 1")

async def plain_blocking():
    requests.get("u")

async def fine():
    await asyncio.sleep(1)

async def _drive_me():
    time.sleep(1)

def runner():
    coro = _drive_me()
    try:
        coro.send(None)
    except StopIteration:
        pass

async def drive_public():
    time.sleep(1)

def public_runner():
    coro = drive_public()
    coro.send(None)
"#;

#[test]
fn awaited_filter_keeps_loop_effects_and_sync_driven_only_relaxes() {
    let index = project(&[("af.py", ASYNC_FILTERS_PY)]);
    // Awaited calls drop blocking effects ...
    assert!(
        summary(&index, "af", "awaited_sync_api")
            .direct_exec_effects
            .is_empty()
    );
    // ... but keep loop-sensitive ones.
    assert_eq!(
        summary(&index, "af", "awaited_async_db").direct_exec_effects,
        set(&[DbQuery])
    );
    assert!(summary(&index, "af", "fine").direct_exec_effects.is_empty());

    let drive = summary(&index, "af", "_drive_me");
    assert!(drive.sync_driven_only);
    assert!(!summary(&index, "af", "drive_public").sync_driven_only);
    // The manual driver really runs the coroutine body.
    assert!(
        summary(&index, "af", "runner")
            .transitive_exec_effects
            .contains(&Sleep)
    );

    let funcs: BTreeSet<String> = boundary_reports(&index)
        .into_iter()
        .map(|r| r.function.qualname)
        .collect();
    assert_eq!(
        funcs,
        set(&["drive_public".to_owned(), "plain_blocking".to_owned()])
    );
}

// =================================================================== gate 4: param paths

const MODEL_PY: &str = r#"
class DataModel:
    def __init__(self):
        self.fields: list[str] = []

    def add(self, name):
        _sneaky_helper(self.fields, name)

def _sneaky_helper(items, name):
    items.append(name)

def _attr_helper(model, name):
    model.fields.append(name)

def forward(xs, name):
    _sneaky_helper(xs, name)
"#;

const USE_PY: &str = r#"
from pkg.model import DataModel, _attr_helper, _sneaky_helper

def outer(model: DataModel):
    _sneaky_helper(model.fields, "c")

def outer2(model: DataModel):
    _attr_helper(model, "c")

def outer3(holder):
    _sneaky_helper(holder.fields, "c")

def outer4(model: DataModel):
    _sneaky_helper(items=model.fields, name="c")
"#;

#[test]
fn gate_4_mutated_param_paths_cross_function_container_mutation() {
    let index = project(&[
        ("pkg/__init__.py", ""),
        ("pkg/model.py", MODEL_PY),
        ("pkg/use.py", USE_PY),
    ]);
    let helper = summary(&index, "pkg.model", "_sneaky_helper");
    assert_eq!(
        helper.mutated_param_paths,
        BTreeMap::from([(0, set(&[String::new()]))])
    );
    assert_eq!(helper.mutates_params, 0b1);
    assert_eq!(helper.escapes_params, 0b10);

    let forward = summary(&index, "pkg.model", "forward");
    assert_eq!(
        forward.mutated_param_paths,
        BTreeMap::from([(0, set(&[String::new()]))])
    );
    assert_eq!(forward.mutates_params, 0b1);
    assert_eq!(forward.escapes_params, 0b10);

    let attr_helper = summary(&index, "pkg.model", "_attr_helper");
    assert_eq!(
        attr_helper.mutated_param_paths,
        BTreeMap::from([(0, set(&["fields".to_owned()]))])
    );

    let indirect = |s: &EffectSummary| -> Vec<(String, String, Vec<String>)> {
        s.typed_field_write_sites
            .own
            .iter()
            .filter(|t| t.kind == WriteKind::IndirectHelper)
            .map(|t| {
                (
                    t.class_qualname.clone(),
                    t.attr.clone(),
                    t.via_chain.iter().map(|h| h.callee.clone()).collect(),
                )
            })
            .collect()
    };
    let expected = |helper: &str| {
        vec![(
            "pkg.model.DataModel".to_owned(),
            "fields".to_owned(),
            vec![format!("pkg.model.{helper}")],
        )]
    };
    let outer = summary(&index, "pkg.use", "outer");
    assert_eq!(indirect(outer), expected("_sneaky_helper"));
    assert_eq!(
        outer.mutated_param_paths,
        BTreeMap::from([(0, set(&["fields".to_owned()]))])
    );
    assert_eq!(
        indirect(summary(&index, "pkg.use", "outer2")),
        expected("_attr_helper")
    );
    // Keyword arguments bind by parameter name.
    assert_eq!(
        indirect(summary(&index, "pkg.use", "outer4")),
        expected("_sneaky_helper")
    );

    let outer3 = summary(&index, "pkg.use", "outer3");
    assert_eq!(
        outer3.mutated_param_paths,
        BTreeMap::from([(0, set(&["fields".to_owned()]))])
    );
    assert!(outer3.typed_field_write_sites.is_empty());

    let add = summary(&index, "pkg.model", "DataModel.add");
    assert!(add.mutates_self_attrs.contains(&AttrKeyPath {
        attr: "fields".into(),
        const_key: None
    }));
}

const HANDS_PY: &str = r#"
class Model:
    def __init__(self):
        self.fields: list[str] = []

def _private_writer(model: Model):
    model.fields = []

def public_writer(model: Model):
    model.fields = []

def top(model: Model):
    _private_writer(model)
    public_writer(model)

def untyped(model):
    model.fields.append("x")

def hands_over(model: Model):
    untyped(model)

def above(model: Model):
    hands_over(model)
"#;

#[test]
fn private_callees_hand_write_sites_to_callers_public_ones_keep_them() {
    let index = project(&[("hands.py", HANDS_PY)]);
    let sites = |q: &str| -> Vec<(WriteKind, Vec<String>)> {
        let s = &summary(&index, "hands", q).typed_field_write_sites;
        let ch = |c: &[std::sync::Arc<CallHop>]| c.iter().map(|h| h.callee.clone()).collect();
        let own = s.own.iter().map(|t| (t.kind, ch(&t.via_chain)));
        let del = s.delegated.iter().map(|t| (t.kind, ch(&t.via_chain)));
        own.chain(del).collect()
    };
    // The private helper's write reaches `top`; the public function reports its own.
    assert_eq!(
        sites("top"),
        vec![(WriteKind::DirectAttr, vec!["hands._private_writer".into()])]
    );
    assert_eq!(
        sites("public_writer"),
        vec![(WriteKind::DirectAttr, vec![])]
    );
    // The facts of both writes reach `top` all the same.
    let top = summary(&index, "hands", "top");
    assert_eq!(top.typed_field_writes.len(), 1);
    assert!(top.typed_field_writes.iter().all(|t| t.attr == "fields"));
    // An untyped helper's change is the caller's `IndirectHelper` write; a caller above it
    // knows the field is written (no second `IndirectHelper`) but gets no site from a public
    // callee.
    assert_eq!(
        sites("hands_over"),
        vec![(WriteKind::IndirectHelper, vec!["hands.untyped".into()])]
    );
    assert!(sites("above").is_empty());
    assert!(
        summary(&index, "hands", "above")
            .typed_field_writes
            .iter()
            .any(|t| t.kind == WriteKind::IndirectHelper)
    );
}

const CYCLE_PY: &str = r#"
class Model:
    def __init__(self):
        self.fields: list[str] = []


def _ping(m: Model, n):
    m.fields = []
    if n:
        _pong(m, n - 1)


def _pong(m: Model, n):
    _ping(m, n)


def entry(m: Model):
    _ping(m, 1)
"#;

#[test]
fn a_write_handed_around_a_cycle_of_private_helpers_stays_with_its_writer() {
    let index = project(&[("cycle.py", CYCLE_PY)]);
    let chains = |q: &str| -> Vec<Vec<String>> {
        let s = &summary(&index, "cycle", q).typed_field_write_sites;
        let ch = |c: &[std::sync::Arc<CallHop>]| c.iter().map(|h| h.callee.clone()).collect();
        let own = s.own.iter().map(|t| ch(&t.via_chain));
        let del = s.delegated.iter().map(|t| ch(&t.via_chain));
        own.chain(del).collect()
    };
    // `_ping` keeps its own write once; `_pong` and `entry` get it through the cycle.
    assert_eq!(chains("_ping"), vec![Vec::<String>::new()]);
    assert_eq!(chains("_pong"), vec![vec!["cycle._ping".to_owned()]]);
    assert_eq!(chains("entry"), vec![vec!["cycle._ping".to_owned()]]);
}

// =================================================================== gate 5: Early Cutoff

const B_PY: &str = r#"
from pkg.a import helper

def caller():
    return helper()

def top():
    return caller()
"#;

fn reanalyze(index: &mut ProjectIndex, rel: &str, src: &str) -> IncrementalUpdate {
    let b = build(rel, src);
    index.reanalyze_module(&input(&b), &kb(), None)
}

/// The import graph changes with a file's import sites, not with where they are written: an
/// edit moving them keeps it (Early Cutoff); a new import, a module appearing or leaving with
/// its imports, changes it.
#[test]
fn import_facts_change_with_the_sites_not_their_positions() {
    let mut index = project(&[("pkg/__init__.py", ""), ("pkg/a.py", "import json\n")]);
    let moved = reanalyze(&mut index, "pkg/a.py", "# shifted\n\nimport json\n");
    assert!(!moved.imports_changed);
    let added = reanalyze(&mut index, "pkg/a.py", "import json\nimport csv\n");
    assert!(added.imports_changed);
    let changed = reanalyze(&mut index, "pkg/a.py", "import json\nimport pickle\n");
    assert!(changed.imports_changed);
    let created = reanalyze(&mut index, "pkg/b.py", "");
    assert!(created.imports_changed);
    let removed = index.remove_file(Path::new("pkg/b.py"));
    assert!(removed.imports_changed);
    assert!(!index.remove_file(Path::new("pkg/none.py")).imports_changed);
}

#[test]
fn gate_5_update_file_early_cutoff() {
    let mut index = project(&[
        ("pkg/__init__.py", ""),
        ("pkg/a.py", "def helper():\n    return 1\n"),
        ("pkg/b.py", B_PY),
    ]);
    assert!(
        summary(&index, "pkg.b", "top")
            .transitive_exec_effects
            .is_empty()
    );

    // Edit that moves code but keeps every summary: Early Cutoff.
    let res = reanalyze(
        &mut index,
        "pkg/a.py",
        "# a comment shifting every offset\n\n\ndef helper():\n    return 1\n",
    );
    assert!(!res.summary_changed);
    assert!(res.affected_callers.is_empty());

    // Summary change: only then are reverse-call-graph callers notified and re-propagated.
    let res = reanalyze(
        &mut index,
        "pkg/a.py",
        "import time\n\ndef helper():\n    time.sleep(1)\n    return 1\n",
    );
    assert!(res.summary_changed);
    assert_eq!(
        res.affected_callers,
        vec![key("pkg.b", "caller"), key("pkg.b", "top")]
    );
    assert_eq!(
        chain_callees(summary(&index, "pkg.b", "top"), Sleep),
        vec!["pkg.b.caller", "pkg.a.helper", "time.sleep"]
    );

    // Removing the effect again also reaches the callers (summaries may shrink).
    let res = reanalyze(&mut index, "pkg/a.py", "def helper():\n    return 2\n");
    assert!(res.summary_changed);
    assert_eq!(
        res.affected_callers,
        vec![key("pkg.b", "caller"), key("pkg.b", "top")]
    );
    assert!(
        summary(&index, "pkg.b", "top")
            .transitive_exec_effects
            .is_empty()
    );
}

/// A module with the declarations that hold places: a name a class body binds twice, a
/// construction through `__new__`, special methods bound after a class body (through the class
/// and through a parameter), a module `__getattr__` with `__all__`, and a `__dir__` listing.
const DECLARED_PLACES: &str = r#"from functools import cached_property

__all__ = ["Picked", "blank"]


class Picked:
    def __init__(self) -> None:
        self.raw: dict[str, object] = {}

    @property
    def size(self) -> int:
        return len(self.raw)

    @size.setter
    def size(self, value: int) -> None:
        self.raw["size"] = value

    @cached_property
    def features(self) -> int:
        return len(self.raw)


def blank() -> Picked:
    p = Picked.__new__(Picked)
    p.raw = {}
    return p


def hook(target):
    target.__delattr__ = object.__delattr__


Picked.__setattr__ = object.__setattr__
hook(Picked)

_LAZY = {"extra": ".extra"}


def __getattr__(name):
    if name in _LAZY:
        return name
    raise AttributeError(name)


def __dir__():
    return sorted([*globals(), *_LAZY])


def parse(flag: bool | int) -> int:
    if flag:
        return 1
    return 0
"#;

/// Modules holding many shapes of facts and declarations: the semantic fixtures, the
/// counterexamples of the differential tests, and [`DECLARED_PLACES`].
const MOVED_SOURCES: [(&str, &str); 16] = [
    ("declared.py", DECLARED_PLACES),
    (
        "fixtures.py",
        include_str!("../../../tests/semantic/fixtures.py"),
    ),
    (
        "cached.py",
        include_str!("../../../tests/difftest/cached_result_counterexamples.py"),
    ),
    (
        "abcs.py",
        include_str!("../../../tests/difftest/container_abc_counterexamples.py"),
    ),
    (
        "counter.py",
        include_str!("../../../tests/difftest/counterexamples.py"),
    ),
    (
        "ir.py",
        include_str!("../../../tests/difftest/ir_counterexamples.py"),
    ),
    (
        "lazy.py",
        include_str!("../../../tests/difftest/lazy_listing_counterexamples.py"),
    ),
    (
        "locks.py",
        include_str!("../../../tests/difftest/lock_retaken_counterexamples.py"),
    ),
    (
        "never.py",
        include_str!("../../../tests/difftest/never_iterated_counterexamples.py"),
    ),
    (
        "rewrites.py",
        include_str!("../../../tests/difftest/opt_rewrites.py"),
    ),
    (
        "accumulate.py",
        include_str!("../../../tests/difftest/soundness_e2e_accumulate.py"),
    ),
    (
        "soundness.py",
        include_str!("../../../tests/difftest/soundness_e2e_counterexamples.py"),
    ),
    (
        "deque.py",
        include_str!("../../../tests/difftest/soundness_e2e_deque.py"),
    ),
    (
        "hoist.py",
        include_str!("../../../tests/difftest/soundness_e2e_hoist.py"),
    ),
    (
        "interp.py",
        include_str!("../../../tests/difftest/soundness_e2e_interp.py"),
    ),
    (
        "suppress.py",
        include_str!("../../../tests/difftest/suppression_fix_counterexamples.py"),
    ),
];

/// A line put above a module moves every place its local facts and declarations hold by the
/// line's length and changes nothing else ([`FileSummary::relocation_from`]): the final facts
/// propagated from them are the ones of the module without the line, moved the same way, which
/// [`ProjectIndex::update_file`] installs without solving them again. An offset kept in another
/// form than a place would leave the facts unequal.
#[test]
fn a_line_above_a_module_moves_its_places_and_its_final_facts_alike() {
    const NOTE: &str = "# a note\n";
    let by = u32::try_from(NOTE.len()).unwrap();
    for (rel, src) in MOVED_SOURCES {
        let (before, after) = (
            project(&[(rel, src)]),
            project(&[(rel, &format!("{NOTE}{src}"))]),
        );
        let path = Path::new(rel);
        let (old, new) = (&before.files[path], &after.files[path]);
        let relocation = (new.relocation_from(old))
            .unwrap_or_else(|| panic!("{rel}: the local facts differ in more than their places"));
        for place in old.places() {
            let moved = Span {
                start: place.start + by,
                end: place.end + by,
            };
            assert_eq!(relocation.span(place), Some(moved), "{rel}");
        }
        for (func, held) in &old.functions {
            let moved = positions::relocated(&**held, path, path, &relocation)
                .unwrap_or_else(|| panic!("{rel}: {func:?} holds an offset the facts do not"));
            let moved = moved.as_ref().unwrap_or(&**held);
            assert_eq!(moved, &*new.functions[func], "{rel}: {func:?}");
        }
    }
}

/// A module handing a queue to a function that waits on it is solved again when it only moves,
/// since the capacities of queues are computed with the calls they reach. The callers in other
/// modules that copied its places take them where they went, and nothing changed.
#[test]
fn a_queue_module_that_only_moves_moves_the_places_its_callers_copied() {
    const DRAIN: &str = "import queue\n\n\ndef drain(q: queue.Queue):\n    q.put(1)\n";
    const RUN: &str = "import queue\nimport time\n\nfrom pkg.drain import drain\n\n\ndef run():\n    time.sleep(1)\n    drain(queue.Queue(5))\n";
    const MAIN: &str = "from pkg.q import run\n\n\ndef main():\n    run()\n";
    let moved = format!("# a note\n{RUN}");
    let files = |q: &str| {
        project(&[
            ("pkg/__init__.py", ""),
            ("pkg/drain.py", DRAIN),
            ("pkg/q.py", q),
            ("pkg/main.py", MAIN),
        ])
    };
    let mut index = files(RUN);
    let q = &index.files[Path::new("pkg/q.py")];
    assert!(index.param_capacities.touched_by([q]));
    let before = summary(&index, "pkg.main", "main").clone();
    let update = reanalyze(&mut index, "pkg/q.py", &moved);
    assert!(
        update.relocated.is_some() && update.changed.is_empty(),
        "{update:?}"
    );
    let main = summary(&index, "pkg.main", "main");
    assert_ne!(main, &before);
    assert_eq!(main, summary(&files(&moved), "pkg.main", "main"));
}

/// A coroutine only another module's sync function drives by hand keeps that fact, which its
/// callers decide, when an edit of its own module changes its facts.
#[test]
fn a_coroutine_driven_from_another_module_stays_driven_after_an_edit_of_its_own() {
    const DRIVE_A: &str = "from pkg.drive_b import _cb\n\n\nasync def _ca():\n    return 1\n\n\ndef drive_b():\n    _cb().send(None)\n";
    const DRIVE_B: &str = "from pkg.drive_a import _ca\n\n\nasync def _cb():\n    return 1\n\n\ndef drive_a():\n    _ca().send(None)\n";
    let mut index = project(&[
        ("pkg/__init__.py", ""),
        ("pkg/drive_a.py", DRIVE_A),
        ("pkg/drive_b.py", DRIVE_B),
    ]);
    assert!(summary(&index, "pkg.drive_a", "_ca").sync_driven_only);
    let edited = DRIVE_A.replace("    return 1", "    print()\n    return 1");
    let update = reanalyze(&mut index, "pkg/drive_a.py", &edited);
    assert!(update.summary_changed, "{update:?}");
    assert!(summary(&index, "pkg.drive_a", "_ca").sync_driven_only);
}

/// Every place a final summary holds, moved: the facts are the same ones, for the callers too,
/// so an edit that only moves code reaches no caller ([`EffectSummary::same_facts_for_callers`]).
/// The places are moved through the summary's serialized form, so a field holding one that
/// the comparison does not clear fails here.
#[test]
fn a_summary_with_every_place_moved_has_the_same_facts() {
    for (rel, src) in MOVED_SOURCES {
        let index = project(&[(rel, src)]);
        let file = &index.files[Path::new(rel)];
        for (func, s) in &file.functions {
            let moved: EffectSummary = positions::shifted(&**s, 7)
                .unwrap_or_else(|| panic!("{rel}: {func:?} does not read back"));
            assert!(s.same_facts(&moved), "{rel}: {func:?}");
            assert!(s.same_facts_for_callers(&moved), "{rel}: {func:?}");
        }
    }
}

/// The registration facts (`EffectSummary::dispatch`) are read by the join over the whole index,
/// never by callers: an edit changing only them changes the function's own record, and its
/// callers are not propagated again.
#[test]
fn an_edit_of_registration_facts_alone_reaches_no_caller() {
    let files = [
        ("pkg/__init__.py", ""),
        (
            "pkg/a.py",
            "def helper():\n    key = \"first\"\n    return None\n",
        ),
        (
            "pkg/b.py",
            "from .a import helper\n\n\ndef caller():\n    return helper()\n",
        ),
    ];
    let built: Vec<Built> = files.iter().map(|(rel, src)| build(rel, src)).collect();
    let inputs: Vec<ModuleInput<'_>> = built.iter().map(input).collect();
    let opt_in = OptInFacts {
        dispatch: true,
        ..OptInFacts::ALL
    };
    let mut index = analyze_project_for(
        &inputs,
        &[],
        &kb(),
        None,
        None,
        TypedWrites::default(),
        opt_in,
    );
    let edited = "def helper():\n    key = \"second\"\n    return None\n";
    let res = reanalyze(&mut index, "pkg/a.py", edited);
    assert_eq!(res.changed, vec![key("pkg.a", "helper")]);
    assert!(res.affected_callers.is_empty(), "{res:?}");
    assert!(!res.summary_changed);
    // Without the registration facts the same edit changes nothing.
    let mut index = project(&files);
    let res = reanalyze(&mut index, "pkg/a.py", edited);
    assert!(res.changed.is_empty(), "{res:?}");
}

/// `sync_driven_only` is decided by a function's callers: re-propagating a function after an
/// edit of a callee or of its own module keeps what they decided, and an edit that decides it
/// again unchanged is no change.
#[test]
fn gate_5_edits_keep_what_callers_decided_about_a_coroutine() {
    let leaf = "import time\n\ndef block():\n    time.sleep(1)\n";
    let worker = "from pkg.leaf import block\n\nasync def _work():\n    block()\n";
    let mut index = project(&[
        ("pkg/__init__.py", ""),
        ("pkg/leaf.py", leaf),
        ("pkg/worker.py", worker),
        (
            "pkg/driver.py",
            "from pkg.worker import _work\n\ndef drive():\n    _work().send(None)\n",
        ),
    ]);
    assert!(summary(&index, "pkg.worker", "_work").sync_driven_only);
    // The callee's blocking call moves: the coroutine copies the new position.
    let res = reanalyze(
        &mut index,
        "pkg/leaf.py",
        &leaf.replace("    time.sleep", "\n    time.sleep"),
    );
    assert!(!res.summary_changed);
    assert!(summary(&index, "pkg.worker", "_work").sync_driven_only);
    let res = reanalyze(&mut index, "pkg/worker.py", &format!("# workers\n{worker}"));
    assert!(!res.summary_changed);
    assert!(res.changed.is_empty());
    assert!(summary(&index, "pkg.worker", "_work").sync_driven_only);
}

#[test]
fn gate_5_cross_file_cycle_does_not_keep_stale_effects() {
    let mut index = project(&[
        ("pkg/__init__.py", ""),
        (
            "pkg/a.py",
            "import time\nfrom pkg import b\n\ndef helper(n):\n    time.sleep(1)\n    return b.caller(n)\n",
        ),
        (
            "pkg/b.py",
            "from pkg import a\n\ndef caller(n):\n    return a.helper(n)\n",
        ),
    ]);
    assert!(
        summary(&index, "pkg.b", "caller")
            .transitive_exec_effects
            .contains(&Sleep)
    );
    let res = reanalyze(
        &mut index,
        "pkg/a.py",
        "from pkg import b\n\ndef helper(n):\n    return b.caller(n)\n",
    );
    assert!(res.summary_changed);
    assert!(
        summary(&index, "pkg.a", "helper")
            .transitive_exec_effects
            .is_empty()
    );
    assert!(
        summary(&index, "pkg.b", "caller")
            .transitive_exec_effects
            .is_empty()
    );
}

#[test]
fn gate_5_handbuilt_file_summaries() {
    let f_helper = key("a", "helper");
    let f_caller = key("b", "caller");
    let mut file_a = FileSummary {
        path: PathBuf::from("a.py"),
        module_name: "a".into(),
        content_hash: "h1".into(),
        ..Default::default()
    };
    file_a
        .local_functions
        .insert(f_helper.clone(), EffectSummary::default().into());
    let mut index = ProjectIndex::build(vec![file_a.clone()]);

    let mut file_b = FileSummary {
        path: PathBuf::from("b.py"),
        module_name: "b".into(),
        content_hash: "h2".into(),
        ..Default::default()
    };
    file_b
        .local_functions
        .insert(f_caller.clone(), EffectSummary::default().into());
    let span = Span { start: 0, end: 1 };
    file_b.call_sites.push(CallSite {
        caller: f_caller.clone(),
        target: CallTarget::Project(vec![BoundCallee {
            callee: f_helper.clone(),
            params: Vec::new(),
        }]),
        is_awaited: false,
        span,
        loop_depth: 0,
        recv_is_self: false,
        recv_is_super: false,
        drives_coroutine_manually: false,
        enters_result: false,
        constructs: None,
        role: crate::SiteRole::Call,
        returned: None,
        returned_flows: None,
        gives: None,
        flow: None,
        guards: Vec::new(),
        once_per: None,
        forced: crate::MayGiven::default(),
        once_loops: 0,
        drops_last: false,
        kept: Vec::new(),
        kept_drops: Vec::new(),
        caught_in_loops: 0,
        runner: crate::Runner::Caller,
        offloads_to: heki_kb::OffloadsTo::Thread,
        worker_unstarted: false,
        binds_recv: false,
        handed_callable: None,
        handed_by: None,
        per_item: None,
        dispatch: None,
        result_discarded: false,
        queues: None,
        result_held: false,
        after: None,
        is_base: false,
        is_read: false,
        into_wrapper: false,
        state_tests: None,
        locks: crate::LockHeld::None,
        held_locks: None,
        shield: crate::ShieldAt::Unshielded,
        complete: false,
        unlocked: false,
        under_patch: false,
        on_every_return: crate::OnEveryReturn::default(),
        made_by: None,
        module_member: None,
        one_of: None,
        left_out: false,
        cleanup: false,
        off_windows: false,
    });
    index.update_file(file_b);

    // Re-edit file_a without changing helper's EffectSummary -> Early Cutoff!
    file_a.content_hash = "h1_edited".into();
    let res = index.update_file(file_a.clone());
    assert!(!res.summary_changed);
    assert!(res.affected_callers.is_empty());

    // Now add a BlockingNet effect to helper -> caller is affected!
    let mut sum = EffectSummary::default();
    sum.direct_exec_effects.insert(BlockingNet);
    file_a.local_functions.insert(f_helper, sum.into());
    let res2 = index.update_file(file_a);
    assert!(res2.summary_changed);
    assert_eq!(res2.affected_callers, vec![f_caller.clone()]);
    assert!(
        index
            .summary(&f_caller)
            .unwrap()
            .transitive_exec_effects
            .contains(&BlockingNet)
    );
}

// =================================================================== local extraction (2.5)

const STATE_PY: &str = r#"
import functools

class Config:
    def __init__(self):
        self.params = {}
        self.cache = {}

    @functools.cached_property
    def proxy(self):
        return self.params["proxy"]

    def set_proxy(self, url):
        self.params["proxy"] = url

    def reset(self):
        del self.proxy

    def reset_dict(self):
        self.__dict__.pop("proxy", None)

    def reset_all(self):
        self.__dict__.clear()

    def bump(self):
        alias = self.cache
        alias.update(a=1)

    def via_helper(self):
        self.set_proxy("x")

class Model:
    def __init__(self):
        self.fields = []

def writes(m: Model, other: Model):
    m.fields = []
    del m.fields
    m.fields.append(1)
    alias = m.fields
    alias.append(2)
    setattr(m, "fields", [])
    object.__setattr__(other, "fields", [])
    m.__dict__["fields"] = []
"#;

#[test]
fn self_attr_reads_mutations_and_cache_invalidations() {
    let index = project(&[("state.py", STATE_PY)]);
    let path = |attr: &str, k: Option<&str>| AttrKeyPath {
        attr: attr.into(),
        const_key: k.map(str::to_owned),
    };
    let proxy = summary(&index, "state", "Config.proxy");
    assert!(proxy.is_cached_property);
    assert_eq!(
        proxy.reads_self_attrs,
        set(&[path("params", Some("proxy"))])
    );
    assert_eq!(
        summary(&index, "state", "Config.set_proxy").mutates_self_attrs,
        set(&[path("params", Some("proxy"))])
    );
    assert_eq!(
        summary(&index, "state", "Config.reset").invalidates_cached,
        set(&["proxy".to_owned()])
    );
    assert_eq!(
        summary(&index, "state", "Config.reset_dict").invalidates_cached,
        set(&["proxy".to_owned()])
    );
    assert_eq!(
        summary(&index, "state", "Config.reset_all").invalidates_cached,
        set(&["*".to_owned()])
    );
    assert_eq!(
        summary(&index, "state", "Config.bump").mutates_self_attrs,
        set(&[path("cache", None)])
    );
    // `self.helper()` merges the helper's self-attribute effects.
    assert!(
        summary(&index, "state", "Config.via_helper")
            .mutates_self_attrs
            .contains(&path("params", Some("proxy")))
    );
}

#[test]
fn typed_field_write_kinds() {
    let index = project(&[("state.py", STATE_PY)]);
    let writes = summary(&index, "state", "writes");
    let kinds: BTreeSet<WriteKind> = writes
        .typed_field_write_sites
        .own
        .iter()
        .inspect(|t| {
            assert_eq!(t.class_qualname, "state.Model");
            assert_eq!(t.attr, "fields");
        })
        .map(|t| t.kind)
        .collect();
    assert_eq!(
        kinds,
        set(&[
            WriteKind::DirectAttr,
            WriteKind::AttrDelete,
            WriteKind::ContainerMut,
            WriteKind::AliasContainerMut,
            WriteKind::SetAttr,
            WriteKind::DictDirect,
        ])
    );
    assert_eq!(writes.mutated_param_paths[&0], set(&["fields".to_owned()]));
    assert_eq!(writes.mutated_param_paths[&1], set(&["fields".to_owned()]));
    assert!(
        writes
            .typed_field_writes
            .iter()
            .any(|t| t.kind == WriteKind::SetAttr && t.class_qualname == "state.Model")
    );
}

// =================================================================== receiver resolution (2.3)

const TYPES_PY: &str = r#"
from typing import TYPE_CHECKING, Optional
import httpx
import requests

if TYPE_CHECKING:
    import pymongo

CLIENT = httpx.Client()

def make():
    return requests.Session()

class Repo:
    def __init__(self):
        self.http = httpx.Client()
        self.s: requests.Session = make()

    def load(self):
        return self.http.get("u")

    def save(self):
        self.s.post("u")

def optional_param(c: Optional[httpx.Client]):
    c.get("u")

def union_param(c: "httpx.Client | None"):
    c.get("u")

def tc_only(m: "pymongo.MongoClient"):
    m.close()

def module_global():
    CLIENT.get("u")

def local_ann():
    c: httpx.Client = make()
    c.get("u")

def with_block():
    with httpx.Client() as c:
        c.get("u")

def returns_repo() -> Repo:
    return Repo()

def via_return():
    returns_repo().load()
"#;

#[test]
fn receiver_types_priorities_1_to_3() {
    let index = project(&[("types_mod.py", TYPES_PY)]);
    let net = |q: &str| {
        let s = summary(&index, "types_mod", q);
        s.direct_exec_effects
            .iter()
            .chain(&s.transitive_exec_effects)
            .any(|e| *e == BlockingNet)
    };
    for q in [
        "Repo.load",
        "Repo.save",
        "optional_param",
        "union_param",
        "module_global",
        "local_ann",
        "with_block",
        "via_return",
    ] {
        assert!(net(q), "{q}");
    }
    let init = summary(&index, "types_mod", "Repo.__init__");
    assert!(init.direct_exec_effects.contains(&UnpooledClientAlloc));
    // `pymongo` imported only under TYPE_CHECKING still resolves the annotation;
    // `MongoClient.close` is not catalogued, so no effect and no unknown call.
    assert!(!summary(&index, "types_mod", "tc_only").unknown_calls);
}

fn cha_source(subclasses: usize) -> String {
    let mut src = String::from(
        "import time\n\nclass Base:\n    def run(self):\n        return 0\n\n    def __init__(self):\n        self.x = 1\n",
    );
    for i in 0..subclasses {
        let body = if i == 0 { "time.sleep(1)" } else { "return 1" };
        src.push_str(&format!(
            "\nclass Sub{i}(Base):\n    def run(self):\n        {body}\n"
        ));
    }
    src.push_str(
        "\ndef call(b: Base):\n    b.run()\n\nclass Child(Base):\n    def __init__(self):\n        super().__init__()\n",
    );
    src
}

#[test]
fn cha_priority_4_limit() {
    // Base + 7 overriding subclasses = 8 candidates: all get edges.
    let index = project(&[("cha.py", &cha_source(7))]);
    let call = summary(&index, "cha", "call");
    assert!(!call.unknown_calls);
    assert!(call.transitive_exec_effects.contains(&Sleep));
    let file = &index.files[&PathBuf::from("cha.py")];
    let edges = file
        .call_edges()
        .filter(|(caller, _, _)| caller.qualname == "call")
        .count();
    assert_eq!(edges, 8);
    // `super().__init__()` binds to `Base.__init__` with the caller's `self`.
    let child = summary(&index, "cha", "Child.__init__");
    assert!(child.mutates_self_attrs.iter().any(|p| p.attr == "x"));

    // 9 candidates exceed the limit: unresolved, no edges.
    let index = project(&[("cha.py", &cha_source(8))]);
    let call = summary(&index, "cha", "call");
    assert!(call.unknown_calls);
    assert!(!call.transitive_exec_effects.contains(&Sleep));
}

// =================================================================== module names (2.2)

#[test]
fn a_name_resolves_into_the_longest_module_it_is_or_is_below() {
    let modules: rustc_hash::FxHashSet<&str> =
        ["config", "config.env", "app"].into_iter().collect();
    for (name, module) in [
        ("config.env", Some("config.env")),
        ("config.env.load", Some("config.env")),
        ("config", Some("config")),
        ("config.envs", Some("config")),
        ("app.models.Order", Some("app")),
        ("application", None),
        ("settings.env", None),
    ] {
        assert_eq!(
            module_prefix(name, |p| modules.contains(p)),
            module,
            "{name}"
        );
    }
}

#[test]
fn module_names_and_relative_imports() {
    let name = |p: &str, roots: &[&str]| {
        let layout = ModuleLayout {
            source_roots: roots.iter().map(|r| (*r).to_owned()).collect(),
            member_packages: vec!["packages/b/beta".to_owned()],
            root_package: None,
            build_script: false,
            ..ModuleLayout::default()
        };
        layout.module_name(Path::new(p))
    };
    assert_eq!(name("pkg/mod.py", &[]), Some(("pkg.mod".into(), false)));
    assert_eq!(name("pkg/__init__.py", &[]), Some(("pkg".into(), true)));
    assert_eq!(
        name("src/pkg/mod.py", &["src"]),
        Some(("pkg.mod".into(), false))
    );
    assert_eq!(
        name("src/pkg/mod.py", &[]),
        Some(("src.pkg.mod".into(), false))
    );
    // The deepest source root holding the file names it; a file below none keeps its path.
    assert_eq!(
        name("src/plugins/x/mod.py", &["src/plugins", "src"]),
        Some(("x.mod".into(), false))
    );
    assert_eq!(
        name("srcs/pkg/mod.py", &["src"]),
        Some(("srcs.pkg.mod".into(), false))
    );
    // A member's package is named below the member, the member's other files below the root.
    assert_eq!(
        name("packages/b/beta/io.py", &[]),
        Some(("beta.io".into(), false))
    );
    assert_eq!(
        name("packages/b/main.py", &[]),
        Some(("packages.b.main".into(), false))
    );
    assert_eq!(
        name("packages/b/beta_x/io.py", &[]),
        Some(("packages.b.beta_x.io".into(), false))
    );
    assert_eq!(name("pkg/data.txt", &[]), None);
    // `heki_rules::project::rel_posix` keeps normal components only; others are refused.
    assert_eq!(name("../escape.py", &[]), None);
    // A root `__init__.py` names no module.
    assert_eq!(name("__init__.py", &[]), None);

    let rel = |m: &str, pkg, level, module| resolve_relative_module(m, pkg, level, module, false);
    assert_eq!(rel("pkg.a", false, 1, Some("sub")), Some("pkg.sub".into()));
    assert_eq!(rel("pkg", true, 1, Some("sub")), Some("pkg.sub".into()));
    assert_eq!(rel("pkg", true, 1, None), Some("pkg".into()));
    assert_eq!(rel("pkg.sub.mod", false, 2, None), Some("pkg".into()));
    assert_eq!(rel("pkg.a", false, 3, Some("x")), None);
    // Past the top-level package (`from ..time import sleep` in `pkg/mod.py`), or with no
    // package at all: `ImportError`.
    assert_eq!(rel("pkg.mod", false, 2, Some("time")), None);
    assert_eq!(rel("pkg", true, 2, None), None);
    assert_eq!(rel("mod", false, 1, Some("x")), None);
    assert_eq!(rel("pkg.a", false, 0, Some("os")), Some("os".into()));
    // A project root that is a package: one more level reaches it (its modules are top-level).
    let in_root =
        |m: &str, pkg, level, module| resolve_relative_module(m, pkg, level, module, true);
    assert_eq!(in_root("api", false, 1, Some("util")), Some("util".into()));
    assert_eq!(in_root("api", false, 1, None), Some(String::new()));
    assert_eq!(
        in_root("pkg.mod", false, 2, Some("time")),
        Some("time".into())
    );
    assert_eq!(in_root("pkg.mod", false, 3, Some("time")), None);
}

#[test]
fn source_root_detection() {
    let root = std::env::temp_dir().join(format!("heki_effect_src_layout_{}", std::process::id()));
    let detected = |name: Option<&str>| detect_source_roots(&root, name);
    let python_file = |rel: &str| {
        let path = root.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "").unwrap();
    };
    assert!(detected(None).is_empty());
    // A `src/` of other sources (a mixed project's Rust crate) holds no Python file.
    std::fs::create_dir_all(root.join("src/pkg")).unwrap();
    std::fs::write(root.join("src/lib.rs"), "").unwrap();
    assert!(detected(None).is_empty());
    // A namespace package (no `__init__.py`) under `src/` is laid out like a regular one.
    python_file("src/pkg/mod.py");
    assert_eq!(detected(None), ["src"]);
    std::fs::write(root.join("src/pkg/__init__.py"), "").unwrap();
    assert_eq!(detected(None), ["src"]);
    // `src` itself a package: imported as `src.pkg`.
    std::fs::write(root.join("src/__init__.py"), "").unwrap();
    assert!(detected(None).is_empty());
    // `python/` (maturin), and `<project-name>/` holding `<project-name>/`, in ty's order.
    python_file("python/acme/mod.pyi");
    python_file("acme/acme/mod.py");
    assert_eq!(detected(None), ["python"]);
    assert_eq!(detected(Some("acme")), ["acme", "python"]);
    std::fs::write(root.join("acme/__init__.py"), "").unwrap();
    assert_eq!(detected(Some("acme")), ["python"]);
    // Without `project.name`, the project is named after its root.
    let own = root.file_name().unwrap().to_str().unwrap();
    std::fs::create_dir_all(root.join(own).join(own)).unwrap();
    assert_eq!(detected(None), ["python"]);
    python_file(&format!("{own}/{own}/mod.py"));
    assert_eq!(detected(None), [own, "python"]);
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn relative_imports_resolve_in_src_layout_projects() {
    let index = project(&[
        ("pkg/__init__.py", "from .net import fetch\n"),
        ("pkg/net.py", NET_PY),
        (
            "pkg/app.py",
            "from . import fetch\n\ndef go(u):\n    return fetch(u)\n",
        ),
    ]);
    // `from . import fetch` -> `pkg.fetch` -> re-export -> `pkg.net.fetch`.
    assert_eq!(
        chain_callees(summary(&index, "pkg.app", "go"), BlockingNet),
        vec!["pkg.net.fetch", "requests.get"]
    );
}

#[test]
fn annotation_normalization() {
    let decls = ModuleDecls {
        module_name: "m".into(),
        imports: BTreeMap::from([
            ("httpx".into(), "httpx".into()),
            ("Client".into(), "httpx.Client".into()),
            ("t".into(), "typing".into()),
            ("List".into(), "typing.List".into()),
        ]),
        type_checking_imports: BTreeMap::from([("Repo".into(), "pkg.repo.Repo".into())]),
        classes: BTreeMap::from([("Local".into(), Box::default())]),
        ..ModuleDecls::default()
    };
    let r = |a: &str| {
        decls
            .resolve_annotation_ty(a)
            .and_then(|t| t.obj().map(|o| o.class.clone()))
    };
    assert_eq!(r("httpx.Client").as_deref(), Some("httpx.Client"));
    assert_eq!(r("Optional[Client]").as_deref(), Some("httpx.Client"));
    assert_eq!(r("t.Optional[Client]").as_deref(), Some("httpx.Client"));
    assert_eq!(r("Client | None").as_deref(), Some("httpx.Client"));
    assert_eq!(r("None | Client").as_deref(), Some("httpx.Client"));
    assert_eq!(r("'Client'").as_deref(), Some("httpx.Client"));
    assert_eq!(
        r("Annotated[Client, 'meta']").as_deref(),
        Some("httpx.Client")
    );
    assert_eq!(r("list[int]").as_deref(), Some("builtins.list"));
    assert_eq!(r("List[int]").as_deref(), Some("builtins.list"));
    assert_eq!(r("Local").as_deref(), Some("m.Local"));
    assert_eq!(r("Repo").as_deref(), Some("pkg.repo.Repo"));
    assert_eq!(r("Client | int"), None);
    assert_eq!(r("Unknown"), None);
}

/// A resolver mapping the first dotted component like a module's imports (`MUT108` parsing).
fn mut108_resolve(name: &str) -> Option<String> {
    let (first, rest) = name
        .split_once('.')
        .map_or((name, None), |(f, r)| (f, Some(r)));
    let base = match first {
        "Final"
        | "ClassVar"
        | "Annotated"
        | "Optional"
        | "Union"
        | "Required"
        | "NotRequired"
        | "MutableSequence"
        | "Mapping"
        | "AbstractSet"
        | "dataclass_transform" => format!("typing.{first}"),
        "te" => "typing_extensions".into(),
        "other" => "pkg.other".into(),
        "ReadOnly" => "typing_extensions.ReadOnly".into(),
        "InitVar" | "KW_ONLY" | "dataclass" => format!("dataclasses.{first}"),
        "Sequence" => "collections.abc.Sequence".into(),
        "abc" => "collections.abc".into(),
        "deque" => "collections.deque".into(),
        "list" | "dict" | "int" => format!("builtins.{first}"),
        "t" => "typing".into(),
        "dc" => "dataclasses".into(),
        "attrs" => "attrs".into(),
        "Box" => "pkg.Box".into(),
        _ => return None,
    };
    Some(rest.map_or(base.clone(), |r| format!("{base}.{r}")))
}

#[test]
fn mut108_attribute_qualifiers() {
    use crate::resolver::{Qualifiers, qualifiers};
    let q = |a: &'static str| qualifiers(a, &mut108_resolve);
    let none = Qualifiers::default();
    let fin = Qualifiers {
        is_final: true,
        ..none
    };
    let pseudo = Qualifiers {
        pseudo_field: true,
        ..none
    };
    let ro = Qualifiers {
        read_only: true,
        ..none
    };
    let class_var = Qualifiers {
        class_var: true,
        ..none
    };
    assert_eq!(q("int"), (none, Some("int")));
    assert_eq!(q("Final"), (fin, None));
    assert_eq!(q("Final[list[int]]"), (fin, Some("list[int]")));
    assert_eq!(q("t.Final[int]"), (fin, Some("int")));
    assert_eq!(
        q("ClassVar[Final[list[int]]]"),
        (
            Qualifiers {
                class_var: true,
                ..fin
            },
            Some("list[int]")
        )
    );
    assert_eq!(
        q("'ReadOnly[NotRequired[list[str]]]'"),
        (ro, Some("list[str]"))
    );
    assert_eq!(q("Required[ReadOnly[list[str]]]"), (ro, Some("list[str]")));
    assert_eq!(
        q("Annotated[Final[dict[str, int]], 'doc']"),
        (fin, Some("dict[str, int]"))
    );
    assert_eq!(q("InitVar[list[int]]"), (pseudo, None));
    assert_eq!(q("KW_ONLY"), (pseudo, None));
    // `typing` names that are no qualifiers, and names of other modules.
    assert_eq!(q("t.List[int]"), (none, Some("t.List[int]")));
    assert_eq!(q("Box"), (none, Some("Box")));
    // Unresolved names: only the ones that take protection away count.
    assert_eq!(q("x.Final[list[int]]"), (none, Some("x.Final[list[int]]")));
    assert_eq!(q("x.ClassVar[list[int]]"), (class_var, Some("list[int]")));
}

#[test]
fn mut108_parameter_access() {
    use crate::resolver::{ParamAccess, param_access};
    let a = |t: &str| param_access(t, &mut108_resolve);
    let ro = Some(ParamAccess::ReadOnly);
    let mutable = Some(ParamAccess::Mutable);
    assert_eq!(a("Sequence[int]"), ro);
    assert_eq!(a("Sequence"), ro);
    assert_eq!(a("Mapping[str, int] | None"), ro);
    assert_eq!(a("None | Mapping[str, int]"), ro);
    assert_eq!(a("Optional[Sequence[int]]"), ro);
    assert_eq!(a("Union[Sequence[int], None]"), ro);
    assert_eq!(a("Annotated[Mapping[str, int], 'doc']"), ro);
    assert_eq!(a("'ReadOnly[list[int]]'"), ro);
    assert_eq!(a("t.Sequence[int]"), ro);
    // The abstract set, in every spelling the sequence and the mapping take.
    assert_eq!(a("AbstractSet[int]"), ro);
    assert_eq!(a("AbstractSet"), ro);
    assert_eq!(a("abc.Set[int]"), ro);
    assert_eq!(a("abc.Set"), ro);
    assert_eq!(a("t.AbstractSet[int] | None"), ro);
    assert_eq!(a("Optional['abc.Set[int]']"), ro);
    assert_eq!(a("Annotated[AbstractSet[int], 'doc']"), ro);
    // `typing.Set` is the builtin `set`, and `MutableSet` a mutable one.
    assert_eq!(a("t.Set[int]"), mutable);
    assert_eq!(a("abc.MutableSet[int]"), mutable);
    assert_eq!(a("AbstractSet[int] | set[int]"), None);
    assert_eq!(a("te.AbstractSet[int]"), a("te.Mapping[str, int]"));
    assert_eq!(a("list[int]"), mutable);
    assert_eq!(a("dict[str, int] | None"), mutable);
    assert_eq!(a("MutableSequence[int]"), mutable);
    assert_eq!(a("deque[int]"), mutable);
    // Unresolved names: only the mutable ones count.
    assert_eq!(a("List[int]"), mutable);
    assert_eq!(a("Iterable[int]"), None);
    assert_eq!(a("Box"), None);
    assert_eq!(a("int"), None);
    assert_eq!(a("Optional"), None);
    // Unions of several types promise nothing.
    assert_eq!(a("Union[Sequence[int], str]"), None);
    assert_eq!(a("Sequence[int] | list[int]"), None);
}

#[test]
fn mut108_dataclass_decorators() {
    use crate::resolver::dataclass_args;
    // The `frozen` flag and whether `slots=True` is passed, when it is a dataclass decorator.
    let f = |d: &str| {
        dataclass_args(d, &mut108_resolve, &Default::default())
            .map(|a| (a.flag("frozen", false), a.slots()))
    };
    let flags = |frozen: Option<bool>, slots: Option<bool>| Some((frozen, slots));
    assert_eq!(f("dataclass"), flags(Some(false), Some(false)));
    assert_eq!(f("dataclass()"), flags(Some(false), Some(false)));
    assert_eq!(f("dataclass(frozen=True)"), flags(Some(true), Some(false)));
    assert_eq!(
        f("dataclass(slots=True, frozen = True)"),
        flags(Some(true), Some(true))
    );
    assert_eq!(
        f("dataclass(\n    frozen=True,\n)"),
        flags(Some(true), Some(false))
    );
    assert_eq!(
        f("dc.dataclass(frozen=True)"),
        flags(Some(true), Some(false))
    );
    assert_eq!(f("dataclass(frozen=FROZEN)"), flags(None, Some(false)));
    assert_eq!(
        f("dataclass(frozen=True, **opts)"),
        flags(Some(true), Some(false))
    );
    assert_eq!(f("dataclass(slots=SLOTS)"), flags(Some(false), Some(false)));
    // A keyword written inside a string passes nothing.
    assert_eq!(
        f("dataclass(**{'repr': 'x, frozen=True, z'})"),
        flags(None, Some(false))
    );
    assert_eq!(f("attrs.frozen"), None);
    assert_eq!(f("unknown(frozen=True)"), None);
    // A conditional decorator is a dataclass one when every branch is, with the flags every
    // branch passes alike, however each spells them.
    let same =
        "dataclass(frozen=True, slots=True) if C else dc.dataclass(slots=True, frozen = True)";
    assert_eq!(f(same), flags(Some(true), Some(true)));
    let one_more = "dataclass(frozen=True, slots=True) if C else dataclass(frozen=True)";
    assert_eq!(f(one_more), flags(Some(true), None));
    let other_value = "dataclass(frozen=True) if C else dataclass(frozen=False, eq=False)";
    assert_eq!(f(other_value), flags(None, Some(false)));
    let bare = "dataclass if C else dataclass(frozen=True)";
    assert_eq!(f(bare), flags(None, Some(false)));
    let default = "dataclass if C else dataclass(frozen=False)";
    assert_eq!(f(default), flags(Some(false), Some(false)));
    let mapping = "dataclass(frozen=True, **opts) if C else dataclass(frozen=True)";
    assert_eq!(f(mapping), flags(Some(true), Some(false)));
    let mapping_slots = "dataclass(**opts) if C else dataclass(slots=True)";
    assert_eq!(f(mapping_slots), flags(None, None));
    let nested = "dataclass(frozen=True) if C else (dataclass(frozen=True) if D else dataclass)";
    assert_eq!(f(nested), flags(None, Some(false)));
    assert_eq!(f("dataclass(frozen=True) if C else attrs.frozen"), None);
    assert_eq!(f("dataclass(frozen=True) if C else unknown"), None);
    assert_eq!(
        f("dataclass(frozen=True) if C else (lambda cls: cls)"),
        None
    );
}

#[test]
fn mut108_dataclass_transform_decorators() {
    use crate::resolver::transform_decorator;
    let f = |d: &str| {
        transform_decorator(d, &mut108_resolve, &Default::default())
            .map(|t| (t.frozen_default, t.kw_only_default))
    };
    assert_eq!(
        f("dataclass_transform(frozen_default=True, field_specifiers=(field,))"),
        Some((true, Some(false)))
    );
    assert_eq!(
        f("te.dataclass_transform(frozen_default = True)"),
        Some((true, Some(false)))
    );
    assert_eq!(
        f("dataclass_transform(frozen_default=False)"),
        Some((false, Some(false)))
    );
    assert_eq!(
        f("dataclass_transform(field_specifiers=(field,))"),
        Some((false, Some(false)))
    );
    assert_eq!(f("dataclass_transform"), Some((false, Some(false))));
    assert_eq!(
        f("dataclass_transform(kw_only_default=True)"),
        Some((false, Some(true)))
    );
    assert_eq!(
        f("dataclass_transform(kw_only_default=KW)"),
        Some((false, None))
    );
    assert_eq!(f("dataclass_transform(**OPTIONS)"), Some((false, None)));
    assert_eq!(f("other.dataclass_transform(frozen_default=True)"), None);
    assert_eq!(f("dataclass(frozen=True)"), None);
    assert_eq!(f("unknown.dataclass_transform(frozen_default=True)"), None);
}

#[test]
fn dataclass_transform_field_specifiers() {
    use crate::resolver::transform_decorator;
    let f = |d: &str| {
        transform_decorator(d, &mut108_resolve, &Default::default())
            .map(|t| t.field_specifiers.into_vec())
    };
    let none: Vec<String> = Vec::new();
    assert_eq!(
        f("dataclass_transform(field_specifiers=(dc.field,))"),
        Some(vec!["dataclasses.field".to_owned()])
    );
    assert_eq!(
        f(
            "dataclass_transform(field_specifiers=(other.b, dc.field, other.b), frozen_default=True)"
        ),
        Some(vec![
            "dataclasses.field".to_owned(),
            "pkg.other.b".to_owned()
        ])
    );
    assert_eq!(
        f("dataclass_transform(field_specifiers=(unknown, Box))"),
        Some(vec!["pkg.Box".to_owned()])
    );
    assert_eq!(
        f("dataclass_transform(field_specifiers=())"),
        Some(none.clone())
    );
    assert_eq!(
        f("dataclass_transform(field_specifiers=SPECS)"),
        Some(none.clone())
    );
    assert_eq!(
        f("dataclass_transform(field_specifiers=(Box,), **OPTIONS)"),
        Some(none.clone())
    );
    assert_eq!(f("dataclass_transform()"), Some(none));
}

// =================================================================== limits and invariant guards

/// A cycle of `n` methods, each writing its own `self` attribute and calling the next.
fn method_cycle(n: usize) -> String {
    let mut src = String::from("class C:\n");
    for i in 0..n {
        src.push_str(&format!(
            "    def m{i}(self):\n        self.a{i} = 1\n        self.m{}()\n\n",
            (i + 1) % n
        ));
    }
    src
}

#[test]
fn non_converged_sccs_are_marked_unknown() {
    // Even a long simple cycle converges in two rounds because Tarjan pops components callee-first.
    let mut index = project(&[("big.py", &method_cycle(24))]);
    for i in 0..24 {
        let s = summary(&index, "big", &format!("C.m{i}"));
        assert!(!s.unknown_calls, "C.m{i}");
        assert_eq!(s.mutates_self_attrs.len(), 24, "C.m{i}");
    }
    // When an SCC still exceeds its iteration budget (abnormal guard), propagation stops and
    // marks every member as not fully known.
    let all: FxHashSet<FuncKey> = index.all_functions().collect();
    crate::callgraph::reset_to_local(&mut index, &all);
    crate::callgraph::propagate_with_budget(&mut index, &all, 1);
    for i in 0..24 {
        assert!(
            summary(&index, "big", &format!("C.m{i}")).unknown_calls,
            "C.m{i}"
        );
    }
}

/// A cycle of `n` functions handing their list on: none changes or keeps it, so the greatest
/// fixpoint establishes that each only reads it, until the cycle passes its iteration budget.
#[test]
fn a_cycle_past_its_iteration_budget_establishes_no_only_read_parameter() {
    let mut src = String::new();
    for i in 0..24 {
        src.push_str(&format!(
            "def f{i}(xs: list[int], n: int) -> int:\n    return f{}(xs, n - 1) if n else xs[0]\n\n",
            (i + 1) % 24
        ));
    }
    let mut index = project(&[("ring.py", &src)]);
    for i in 0..24 {
        let s = summary(&index, "ring", &format!("f{i}"));
        assert_eq!(s.only_read_containers(), 1, "f{i}");
    }
    let all: FxHashSet<FuncKey> = index.all_functions().collect();
    crate::callgraph::reset_to_local(&mut index, &all);
    crate::callgraph::propagate_with_budget(&mut index, &all, 1);
    for i in 0..24 {
        let s = summary(&index, "ring", &format!("f{i}"));
        assert_eq!(s.only_read_params, 0, "f{i}");
    }
}

#[test]
fn callers_left_without_a_defining_file_are_skipped() {
    // Two `.py` files share one module name: `b_alt.py` defines `b.caller`, and the call edges
    // of `b.py` (hand-built: a summarized file defines its callers) name it as a caller of
    // `a.helper`. When `b_alt.py` drops `caller`, no file defines it any more (a file that
    // still did would take it over).
    let helper = key("a", "_helper");
    let caller = key("b", "caller");
    let span = Span { start: 0, end: 1 };
    let file = |path: &str, module: &str, funcs: &[&FuncKey]| {
        let mut f = FileSummary {
            path: PathBuf::from(path),
            module_name: module.into(),
            ..Default::default()
        };
        for k in funcs {
            f.local_functions
                .insert((*k).clone(), EffectSummary::default().into());
        }
        f
    };
    let file_a = file("a.py", "a", &[&helper]);
    let mut file_b = file("b.py", "b", &[]);
    file_b.call_sites.push(CallSite {
        caller: caller.clone(),
        target: CallTarget::Project(vec![BoundCallee {
            callee: helper.clone(),
            params: Vec::new(),
        }]),
        is_awaited: false,
        span,
        loop_depth: 0,
        recv_is_self: false,
        recv_is_super: false,
        drives_coroutine_manually: false,
        enters_result: false,
        constructs: None,
        role: crate::SiteRole::Call,
        returned: None,
        returned_flows: None,
        gives: None,
        flow: None,
        guards: Vec::new(),
        once_per: None,
        forced: crate::MayGiven::default(),
        once_loops: 0,
        drops_last: false,
        kept: Vec::new(),
        kept_drops: Vec::new(),
        caught_in_loops: 0,
        runner: crate::Runner::Caller,
        offloads_to: heki_kb::OffloadsTo::Thread,
        worker_unstarted: false,
        binds_recv: false,
        handed_callable: None,
        handed_by: None,
        per_item: None,
        dispatch: None,
        result_discarded: false,
        queues: None,
        result_held: false,
        after: None,
        is_base: false,
        is_read: false,
        into_wrapper: false,
        state_tests: None,
        locks: crate::LockHeld::None,
        held_locks: None,
        shield: crate::ShieldAt::Unshielded,
        complete: false,
        unlocked: false,
        under_patch: false,
        on_every_return: crate::OnEveryReturn::default(),
        made_by: None,
        module_member: None,
        one_of: None,
        left_out: false,
        cleanup: false,
        off_windows: false,
    });
    let live = key("c", "live");
    let mut file_c = file("c.py", "c", &[&live]);
    file_c.call_sites.push(CallSite {
        caller: live.clone(),
        target: CallTarget::Project(vec![BoundCallee {
            callee: helper.clone(),
            params: Vec::new(),
        }]),
        is_awaited: false,
        span,
        loop_depth: 0,
        recv_is_self: false,
        recv_is_super: false,
        drives_coroutine_manually: true,
        enters_result: false,
        constructs: None,
        role: crate::SiteRole::Call,
        returned: None,
        returned_flows: None,
        gives: None,
        flow: None,
        guards: Vec::new(),
        once_per: None,
        forced: crate::MayGiven::default(),
        once_loops: 0,
        drops_last: false,
        kept: Vec::new(),
        kept_drops: Vec::new(),
        caught_in_loops: 0,
        runner: crate::Runner::Caller,
        offloads_to: heki_kb::OffloadsTo::Thread,
        worker_unstarted: false,
        binds_recv: false,
        handed_callable: None,
        handed_by: None,
        per_item: None,
        dispatch: None,
        result_discarded: false,
        queues: None,
        result_held: false,
        after: None,
        is_base: false,
        is_read: false,
        into_wrapper: false,
        state_tests: None,
        locks: crate::LockHeld::None,
        held_locks: None,
        shield: crate::ShieldAt::Unshielded,
        complete: false,
        unlocked: false,
        under_patch: false,
        on_every_return: crate::OnEveryReturn::default(),
        made_by: None,
        module_member: None,
        one_of: None,
        left_out: false,
        cleanup: false,
        off_windows: false,
    });
    file_c.call_sites.push(CallSite {
        caller: live.clone(),
        target: CallTarget::Project(vec![BoundCallee {
            callee: live.clone(),
            params: Vec::new(),
        }]),
        is_awaited: false,
        span,
        loop_depth: 0,
        recv_is_self: false,
        recv_is_super: false,
        drives_coroutine_manually: false,
        enters_result: false,
        constructs: None,
        role: crate::SiteRole::Call,
        returned: None,
        returned_flows: None,
        gives: None,
        flow: None,
        guards: Vec::new(),
        once_per: None,
        forced: crate::MayGiven::default(),
        once_loops: 0,
        drops_last: false,
        kept: Vec::new(),
        kept_drops: Vec::new(),
        caught_in_loops: 0,
        runner: crate::Runner::Caller,
        offloads_to: heki_kb::OffloadsTo::Thread,
        worker_unstarted: false,
        binds_recv: false,
        handed_callable: None,
        handed_by: None,
        per_item: None,
        dispatch: None,
        result_discarded: false,
        queues: None,
        result_held: false,
        after: None,
        is_base: false,
        is_read: false,
        into_wrapper: false,
        state_tests: None,
        locks: crate::LockHeld::None,
        held_locks: None,
        shield: crate::ShieldAt::Unshielded,
        complete: false,
        unlocked: false,
        under_patch: false,
        on_every_return: crate::OnEveryReturn::default(),
        made_by: None,
        module_member: None,
        one_of: None,
        left_out: false,
        cleanup: false,
        off_windows: false,
    });
    let dup = file("b_alt.py", "b", &[&caller]);
    let mut index = ProjectIndex::build(vec![file_a.clone(), file_b, file_c, dup]);
    assert_eq!(index.file_of(&caller), Some(Path::new("b_alt.py")));
    index.update_file(file("b_alt.py", "b", &[]));
    assert_eq!(index.file_of(&caller), None);

    // `helper` starts blocking (and async): the stale caller is reported as affected, but
    // propagation and the `sync_driven_only` pass skip it (it has no summary to update).
    let mut blocking = file_a;
    let mut s = EffectSummary {
        is_async: true,
        ..EffectSummary::default()
    };
    s.direct_exec_effects.insert(BlockingNet);
    blocking.local_functions.insert(helper.clone(), s.into());
    let res = index.update_file(blocking);
    assert!(res.summary_changed);
    assert_eq!(res.affected_callers, vec![caller.clone(), live]);
    assert!(index.summary(&caller).is_none());
    assert!(
        index
            .summary(&helper)
            .unwrap()
            .direct_exec_effects
            .contains(&BlockingNet)
    );
}

#[test]
fn py_implementation_takes_precedence_over_sibling_pyi_stub() {
    let mut index = project(&[
        (
            "pkg/util.py",
            "import time\n\ndef helper():\n    time.sleep(1)\n",
        ),
        ("pkg/util.pyi", "def helper() -> None: ...\n"),
        (
            "pkg/api.py",
            "from pkg.util import helper\n\nasync def handler():\n    helper()\n",
        ),
        ("pkg/api.pyi", "async def handler() -> None: ...\n"),
    ]);
    assert_eq!(
        index.file_of(&key("pkg.util", "helper")),
        Some(Path::new("pkg/util.py"))
    );
    assert!(
        index
            .module_decls("pkg.util")
            .unwrap()
            .imports
            .contains_key("time")
    );
    assert!(
        summary(&index, "pkg.api", "handler")
            .transitive_exec_effects
            .contains(&Sleep)
    );
    // Editing the sibling `.pyi` stub leaves the `.py` implementation's decls and effects intact.
    let kb = EffectiveEcosystemKb::load_builtin(&[]).unwrap();
    let mut decls = DeclPasses::new(index.preferred_decls());
    let stub_src = "def helper() -> None: ...\ndef extra() -> None: ...\n";
    let stub_parsed = heki_ast::parse_module(stub_src).unwrap();
    let profile = RuntimeProfile::from(PythonVersion::PY315);
    let stub_sem = heki_semantic::analyze_module(&stub_parsed, stub_src, profile);
    let stub_ir = heki_ir::build_module_ir(&stub_parsed, stub_src, &stub_sem, profile);
    let stub_input = ModuleInput {
        path: PathBuf::from("pkg/util.pyi"),
        rel_path: "pkg/util.pyi".into(),
        module_name: "pkg.util".into(),
        source: "",
        is_package: false,
        root_package: None,
        test_module: false,
        content_hash: String::new(),
        semantic: &stub_sem,
        ir: &stub_ir,
    };
    let (_upd, decls_changed, _) =
        index.reanalyze_module_cached(&stub_input, &kb, None, &mut decls);
    assert!(decls_changed.is_empty());
    assert_eq!(
        index.file_of(&key("pkg.util", "helper")),
        Some(Path::new("pkg/util.py"))
    );
    assert!(
        summary(&index, "pkg.util", "helper")
            .direct_exec_effects
            .contains(&Sleep)
    );
    // The stub keeps its own declarations (`extra`, no `time` import).
    let stub_decls = index.files[Path::new("pkg/util.pyi")].decls.clone();
    assert!(stub_decls.functions.contains_key("extra"));
    assert!(!stub_decls.imports.contains_key("time"));
    // Removing the `.py` file falls back to the remaining stub: its declarations, and its
    // functions, which no longer block (the caller's effect goes away).
    let update = index.remove_file(Path::new("pkg/util.py"));
    assert_eq!(update.affected_callers, vec![key("pkg.api", "handler")]);
    assert_eq!(index.module_decls("pkg.util"), Some(stub_decls));
    assert_eq!(
        index.file_of(&key("pkg.util", "helper")),
        Some(Path::new("pkg/util.pyi"))
    );
    assert!(
        summary(&index, "pkg.api", "handler")
            .transitive_exec_effects
            .is_empty()
    );
    index.remove_file(Path::new("pkg/util.pyi"));
    assert!(index.module_decls("pkg.util").is_none());
}

#[test]
fn classes_missing_from_the_semantic_model_keep_their_methods_summarized() {
    // The semantic model and the IR come from one AST, so every IR class body has a
    // semantic class. Without one, the class gets no declaration (no attribute types), but
    // its methods are still summarized.
    let mut b = build(
        "m.py",
        "import time\n\n\nclass Late:\n    field: int\n\n    def __init__(self):\n        self.x = 1\n\n    def __post_init__(self):\n        self.x = 2\n\n    def run(self):\n        time.sleep(1)\n",
    );
    b.semantic.classes.clear();
    let index = analyze_project(&[input(&b)], &kb());
    assert!(index.files[Path::new("m.py")].decls.classes.is_empty());
    assert!(
        summary(&index, "m", "Late.run")
            .direct_exec_effects
            .contains(&Sleep)
    );
}

// ================================================================ shared state (inspect)

/// The module globals a summary's own body changes, by name.
fn changed_globals(s: &EffectSummary) -> Vec<&str> {
    s.changed_state()
        .iter()
        .filter_map(|(k, _)| match k {
            SharedState::Global(name) => Some(name.as_str()),
            SharedState::Cell(_) => None,
        })
        .collect()
}

#[test]
fn module_globals_changed_directly_and_through_calls() {
    let index = project(&[(
        "m.py",
        "import os\n\nCACHE = {}\nREGISTRY = []\nn = 0\n\n\ndef clear():\n    CACHE.clear()\n\n\ndef register(x):\n    REGISTRY.append(x)\n\n\ndef bump():\n    global n\n    n += 1\n\n\ndef drop():\n    global n\n    del n\n\n\ndef set_env():\n    os.environ[\"X\"] = \"1\"\n\n\ndef rename(settings):\n    settings.debug = True\n\n\ndef read():\n    return CACHE.get(\"k\")\n\n\ndef caller():\n    clear()\n\n\ndef rows():\n    yield REGISTRY.pop()\n\n\ndef walks():\n    for _ in rows():\n        pass\n\n\ndef hands_out():\n    return rows()\n",
    )]);
    for (f, name) in [
        ("clear", "CACHE"),
        ("register", "REGISTRY"),
        ("bump", "n"),
        ("drop", "n"),
        ("set_env", "os"),
        ("rows", "REGISTRY"),
    ] {
        let s = summary(&index, "m", f);
        assert_eq!(changed_globals(s), [name], "{f}");
        assert!(s.changes_globals(), "{f}");
    }
    for f in ["rename", "read"] {
        let s = summary(&index, "m", f);
        assert!(s.changed_state().is_empty() && !s.changes_globals(), "{f}");
    }
    // Through a call: the bool, not the names.
    for f in ["caller", "walks"] {
        let s = summary(&index, "m", f);
        assert!(s.changed_state().is_empty(), "{f}");
        assert!(s.changes_globals(), "{f}");
    }
    // A generator returned but not iterated changes nothing until its caller's result is.
    let hands_out = summary(&index, "m", "hands_out");
    assert!(!hands_out.changes_globals());
    assert!(hands_out.iterated.as_ref().unwrap().changes_globals());
    // A rebinding at the global, and the first of the changes of one name.
    let bump = summary(&index, "m", "bump");
    assert_eq!(bump.changed_state().len(), 1);
}

#[test]
fn closure_cells_count_except_where_their_owner_keeps_them_inside_its_call() {
    let index = project(&[(
        "m.py",
        "def accumulate(items):\n    out = []\n\n    def add(x):\n        out.append(x)\n\n    for i in items:\n        add(i)\n    return out\n\n\ndef counter():\n    n = 0\n\n    def inc():\n        nonlocal n\n        n += 1\n\n    inc()\n    return n\n\n\ndef fill(target):\n    out = target\n\n    def add(x):\n        out.append(x)\n\n    add(1)\n\n\ndef outer():\n    seen = []\n\n    def mid():\n        def add(x):\n            seen.append(x)\n\n        add(1)\n\n    mid()\n    return seen\n",
    )]);
    let cell = |owner: &str, name: &str, rebinds: bool| CellChange {
        owner: owner.into(),
        name: name.into(),
        rebinds,
    };
    let add = summary(&index, "m", "accumulate.<locals>.add");
    assert_eq!(add.changes_cells(), [cell("accumulate", "out", false)]);
    assert!(
        add.changed_state()
            .iter()
            .any(|(k, _)| *k == SharedState::Cell(cell("accumulate", "out", false)))
    );
    let accumulate = summary(&index, "m", "accumulate");
    assert_eq!(accumulate.new_cells(), ["out".to_owned()]);
    assert!(accumulate.changes_cells().is_empty());
    let inc = summary(&index, "m", "counter.<locals>.inc");
    assert_eq!(inc.changes_cells(), [cell("counter", "n", true)]);
    assert!(summary(&index, "m", "counter").changes_cells().is_empty());
    // `out` is the caller's parameter: changing it in place changes the caller's argument.
    let fill = summary(&index, "m", "fill");
    assert!(fill.new_cells().is_empty());
    assert_eq!(fill.changes_cells(), [cell("fill", "out", false)]);
    // A function nested in the owner changes the owner's cell: a cell of another function to it.
    let mid = summary(&index, "m", "outer.<locals>.mid");
    assert_eq!(mid.changes_cells(), [cell("outer", "seen", false)]);
    assert!(summary(&index, "m", "outer").changes_cells().is_empty());
    assert!(!summary(&index, "m", "outer").changes_globals());
}

#[test]
fn global_changes_of_every_definition_and_of_class_bodies_run_in_a_function() {
    let index = project(&[(
        "m.py",
        "import sys\n\nif sys.version_info >= (3, 12):\n    def f():\n        global A\n        A = 1\n\n    def g():\n        out = []\n\n        def add():\n            out.append(1)\n\n        add()\nelse:\n    def f():\n        global B\n        B = 1\n\n    def g():\n        out = sys.argv\n\n        def add():\n            out.append(1)\n\n        add()\n\n\ndef make():\n    class Local:\n        global C\n        C = 1\n\n    return Local\n",
    )]);
    assert_eq!(changed_globals(summary(&index, "m", "f")), ["A", "B"]);
    // New in one definition only: the change of `out` leaves `g`.
    let g = summary(&index, "m", "g");
    assert!(g.new_cells().is_empty());
    assert_eq!(g.changes_cells().len(), 1);
    assert_eq!(changed_globals(summary(&index, "m", "make")), ["C"]);
}

#[test]
fn the_first_change_of_a_global_and_cells_without_an_owner() {
    let src = "REGISTRY = []\n\n\ndef make():\n    class Early:\n        REGISTRY.append(1)\n\n    REGISTRY.append(2)\n    return Early\n\n\nclass Counted:\n    count = 0\n\n    def bump(self):\n        __class__.count += 1\n";
    let index = project(&[("m.py", src)]);
    // The class body runs before the function's own change: its change is the first.
    let make = summary(&index, "m", "make");
    let first = make.changed_state()[0].1;
    assert_eq!(
        make.changed_state()[0].0,
        SharedState::Global("REGISTRY".to_owned())
    );
    let line = |offset: u32| src[..offset as usize].matches('\n').count() + 1;
    assert_eq!(line(first.start), 6);
    // The implicit `__class__` cell of a method has no enclosing function: it counts as a
    // module global.
    assert_eq!(
        changed_globals(summary(&index, "m", "Counted.bump")),
        ["__class__"]
    );
}

#[test]
fn the_code_run_at_import_defines_the_module_names() {
    let index = project(&[(
        "m.py",
        "import os\n\nREGISTRY = []\nLIMIT = 3\ndel LIMIT\n\n\ndef helper():\n    return 1\n\n\nREGISTRY.append(helper)\nos.environ[\"X\"] = \"1\"\n",
    )]);
    // Binding and deleting its names defines the module; changing objects in place, its own
    // or another module's, changes them.
    assert_eq!(
        changed_globals(summary(&index, "m", "<module>")),
        ["REGISTRY", "os"]
    );
}

#[test]
fn shared_state_handed_to_a_callee_that_changes_it() {
    let index = project(&[(
        "m.py",
        "CACHE = []\n\n\nclass Registry:\n    def __init__(self):\n        self.items = []\n\n    def add(self, x):\n        self.items.append(x)\n\n    def get(self, i):\n        return self.items[i]\n\n\nREGISTRY = Registry()\n\n\ndef append(xs):\n    xs.append(1)\n\n\ndef size(xs):\n    return len(xs)\n\n\ndef update():\n    append(CACHE)\n\n\ndef measure():\n    return size(CACHE)\n\n\ndef register(x):\n    REGISTRY.add(x)\n\n\ndef lookup(i):\n    return REGISTRY.get(i)\n\n\ndef collect(items):\n    def add(x):\n        append(items)\n\n    add(1)\n\n\ndef fresh():\n    return append([])\n",
    )]);
    // An argument or a receiver the callee changes.
    for f in ["update", "register"] {
        let s = summary(&index, "m", f);
        assert!(s.changes_globals(), "{f}");
        assert!(s.changed_state().is_empty(), "{f}");
    }
    // A callee that only reads it, and a new object.
    for f in ["measure", "lookup", "fresh"] {
        assert!(!summary(&index, "m", f).changes_globals(), "{f}");
    }
    // Early Cutoff compares the facts without their positions, and `globals` reaches callers.
    let update = summary(&index, "m", "update");
    let facts = update.without_locations().shared_state.unwrap();
    assert!(
        facts
            .handed
            .iter()
            .all(|h| h.site == Span { start: 0, end: 0 })
    );
    assert!(!update.same_for_callers(&EffectSummary {
        shared_state: None,
        ..update.clone()
    }));
    // A closure cell bound to the owner's parameter, handed to a callee changing it.
    let add = summary(&index, "m", "collect.<locals>.add");
    assert_eq!(
        add.changes_cells(),
        [CellChange {
            owner: "collect".into(),
            name: "items".into(),
            rebinds: false,
        }]
    );
}

#[test]
fn every_root_of_a_merged_value_and_deleted_cells_count() {
    let index = project(&[(
        "m.py",
        "A = []\nB = []\n\n\ndef either(flag):\n    target = A if flag else B\n    target.clear()\n\n\ndef outer(flag):\n    out = []\n\n    def add():\n        t = out if flag else A\n        t.append(1)\n\n    add()\n    return out\n\n\ndef keeper():\n    value = 1\n\n    def drop():\n        nonlocal value\n        del value\n\n    drop()\n",
    )]);
    assert_eq!(changed_globals(summary(&index, "m", "either")), ["A", "B"]);
    // A value chosen among ten globals changes each of them, and so does one chosen among
    // thousands. Past the function's budget, which the walk of the globals the value holds
    // spends when a call hands it on, the value changes a global whose name is not known.
    let choice = |n: usize, handed: &str| {
        (0..n).map(|i| format!("G{i} = []\n")).collect::<String>()
            + "\n\ndef keep(xs):\n    return xs\n\n\ndef choose(k):\n    x = G0\n"
            + &(1..n)
                .map(|i| format!("    if k == {i}:\n        x = G{i}\n"))
                .collect::<String>()
            + handed
            + "    x.append(1)\n"
    };
    let ten = project(&[("ten.py", &choice(10, "    keep(x)\n"))]);
    let names = changed_globals(summary(&ten, "ten", "choose"));
    assert_eq!(names.len(), 10);
    assert!(!names.contains(&""));
    let wide = project(&[("wide.py", &choice(2_000, ""))]);
    let names = changed_globals(summary(&wide, "wide", "choose"));
    assert_eq!(names.len(), 2_000);
    assert!(!names.contains(&""));
    let handed = project(&[("handed.py", &choice(2_000, "    keep(x)\n"))]);
    let choose = summary(&handed, "handed", "choose");
    assert!(choose.changes_globals());
    assert_eq!(changed_globals(choose), [""]);
    // A change recorded before the budget is spent keeps the state it was found to reach: a
    // named global keeps its name, and a fresh list reaches no global.
    let earlier = |first: &str| {
        (0..2_000)
            .map(|i| format!("G{i} = []\n"))
            .collect::<String>()
            + "AUDIT = []\n\n\ndef keep(xs):\n    return xs\n\n\ndef choose(k):\n"
            + first
            + "    x = G0\n"
            + &(1..2_000)
                .map(|i| format!("    if k == {i}:\n        x = G{i}\n"))
                .collect::<String>()
            + "    keep(x)\n"
    };
    let audited = project(&[("audited.py", &earlier("    AUDIT.append(k)\n"))]);
    let choose = summary(&audited, "audited", "choose");
    assert!(choose.changes_globals());
    assert_eq!(changed_globals(choose), ["AUDIT"]);
    let fresh = "    fresh = []\n    fresh.append(k)\n";
    let fresh = project(&[("fresh.py", &earlier(fresh))]);
    let choose = summary(&fresh, "fresh", "choose");
    assert!(!choose.changes_globals());
    assert!(changed_globals(choose).is_empty());
    // The owner keeps its new list inside its call, but the global still changes.
    let outer = summary(&index, "m", "outer");
    assert!(outer.changes_cells().is_empty());
    assert!(outer.changes_globals());
    let drop = summary(&index, "m", "keeper.<locals>.drop");
    assert_eq!(
        drop.changes_cells(),
        [CellChange {
            owner: "keeper".into(),
            name: "value".into(),
            rebinds: true,
        }]
    );
    assert!(summary(&index, "m", "keeper").changes_cells().is_empty());
}

#[test]
fn a1_hazards_are_calls_heki_cannot_follow() {
    let index = project(&[(
        "m.py",
        "import sys\n\n\ndef run(code):\n    exec(code)\n\n\ndef frame():\n    return sys._getframe(1)\n\n\ndef names():\n    return locals()\n\n\ndef plain(x):\n    return x\n",
    )]);
    for f in ["run", "frame", "names"] {
        assert!(summary(&index, "m", f).unknown_calls, "{f}");
    }
    assert!(!summary(&index, "m", "plain").unknown_calls);
}

// ============================================================ MUT101: kept-value facts

const KEPT_READS_PY: &str = r#"
import abc
from functools import cached_property

FLAG = True


class Base:
    def __init__(self, raw: dict[str, str], flag: bool) -> None:
        self.raw = raw
        self.flag = flag
        self.params = {"a": "1", "b": "2"}
        self.other = ""

    @cached_property
    def every(self) -> str:
        return self.raw.get("k", "")

    def dynamic(self, key: str) -> str:
        return self.raw.get(key, "")

    def present(self) -> bool:
        return "k" in self.raw

    def different_keys(self) -> bool:
        if self.flag:
            return "k" in self.raw
        return "other" in self.raw

    @cached_property
    def some(self) -> str:
        if self.flag:
            return self.raw.get("k", "")
        return ""

    @cached_property
    def keyed(self) -> str:
        if self.flag:
            return self.params["a"] + self.params["b"]
        return self.params["a"]

    @cached_property
    def through_helper(self) -> str:
        return self._helper()

    @cached_property
    def helper_on_one_branch(self) -> str:
        if self.flag:
            return self._helper()
        return ""

    @cached_property
    def through_cached(self) -> str:
        return self.every

    @cached_property
    def through_static(self) -> str:
        return self._static(self.other)

    @cached_property
    def guarded(self) -> str:
        try:
            value = self.raw["k"]
        except KeyError:
            return ""
        return value

    @cached_property
    def dispatched(self) -> str:
        return self.hook()

    def _helper(self) -> str:
        return self.raw.get("k", "")

    @staticmethod
    def _static(value: str) -> str:
        return value

    def hook(self) -> str:
        return self.raw.get("k", "")


class Child(Base):
    def hook(self) -> str:
        return self.other


class Abstract(abc.ABC):
    def __init__(self) -> None:
        self.a = 1
        self.b = 2

    @cached_property
    def p(self) -> int:
        return self.hook()

    @abc.abstractmethod
    def hook(self) -> int: ...


class Concrete(Abstract):
    def hook(self) -> int:
        return self.a


class Viewed:
    def __init__(self, raw: dict[str, str]) -> None:
        self.raw = raw

    @property
    def key(self) -> str:
        return self.raw.get("k", "")

    @cached_property
    def p(self) -> str:
        return self.key


class Overridden(Viewed):
    @property
    def key(self) -> str:
        return ""


class Plain:
    def __init__(self, raw: dict[str, str]) -> None:
        self.raw = raw

    @property
    def key(self) -> str:
        return self.raw.get("k", "")

    @cached_property
    def p(self) -> str:
        return self.key


class Twice:
    def __init__(self) -> None:
        self.a = 1
        self.b = 2

    if FLAG:
        def get(self) -> int:
            return self.a
    else:
        def get(self) -> int:
            return self.a + self.b

    if FLAG:
        def via(self) -> int:
            return self._b()
    else:
        def via(self) -> int:
            return 0

    def _b(self) -> int:
        return self.b


class Loop:
    def __init__(self) -> None:
        self.a = 1

    @cached_property
    def p(self) -> int:
        return self._ping(3)

    def _ping(self, n: int) -> int:
        return self._pong(n) + self.a

    def _pong(self, n: int) -> int:
        return self._ping(n - 1) if n else self.a
"#;

#[test]
fn reads_on_every_path_are_the_loads_and_self_calls_every_normal_return_passes() {
    let index = project(&[("kept.py", KEPT_READS_PY)]);
    let must = |q: &str| -> BTreeSet<(String, Option<String>)> {
        summary(&index, "kept", q)
            .must_read_self_attrs()
            .iter()
            .map(|r| (r.attr.clone(), r.const_key.clone()))
            .collect()
    };
    let whole = |a: &str| (a.to_owned(), None);
    let keyed = |a: &str, k: &str| (a.to_owned(), Some(k.to_owned()));
    assert_eq!(must("Base.every"), set(&[keyed("raw", "k")]));
    assert_eq!(must("Base.dynamic"), set(&[whole("raw")]));
    assert_eq!(must("Base.present"), set(&[keyed("raw", "k")]));
    assert_eq!(must("Base.different_keys"), set(&[whole("flag")]));
    assert_eq!(must("Base.some"), set(&[whole("flag")]));
    // Key "a" is read on both paths, "b" on one.
    assert_eq!(
        must("Base.keyed"),
        set(&[whole("flag"), keyed("params", "a")])
    );
    assert_eq!(must("Base.through_helper"), set(&[keyed("raw", "k")]));
    assert_eq!(must("Base.helper_on_one_branch"), set(&[whole("flag")]));
    // A cached property may hand out what an earlier read computed: its own reads do not
    // count, only the read of the property.
    assert_eq!(must("Base.through_cached"), set(&[whole("every")]));
    // A static method's first parameter is no instance.
    assert_eq!(must("Base.through_static"), set(&[whole("other")]));
    // A load that may raise into a handler that returns is no read on that path.
    assert_eq!(must("Base.guarded"), set(&[]));
    // `Child.hook` reads `other`, `Base.hook` reads `raw`: neither on every implementation.
    assert_eq!(must("Base.dispatched"), set(&[]));
    // A callee of the function's own call-graph component adds nothing: `_pong` reads `a` on
    // one branch, and `_ping` on its other.
    assert_eq!(must("Loop._ping"), set(&[whole("a")]));
    assert_eq!(must("Loop._pong"), set(&[]));
    assert_eq!(must("Loop.p"), set(&[whole("a")]));
    // An abstract method never runs: what its overrides read counts.
    assert_eq!(must("Abstract.p"), set(&[whole("a")]));
    // Plain.key consults the same key on every path. Overridden.key never reads
    // the dictionary, so Viewed.p can only count the property read itself.
    assert_eq!(must("Plain.p"), set(&[whole("key"), keyed("raw", "k")]));
    assert_eq!(must("Viewed.p"), set(&[whole("key")]));
    // Both definitions of a name defined twice read `a`; only one reads `b`.
    assert_eq!(must("Twice.get"), set(&[whole("a")]));
    // A helper one definition calls on every path is not the other's: a name bound twice takes
    // nothing from its calls.
    assert_eq!(must("Twice.via"), set(&[]));
}

const KEPT_REMOVALS_PY: &str = r#"
import asyncio
import functools
import json


class Holder:
    def __init__(self) -> None:
        self.items: list[str] = []

    @functools.cached_property
    def size(self) -> int:
        return len(self.items)


def drop(h: Holder) -> None:
    del h.size


def pop(h: Holder) -> None:
    h.__dict__.pop("size", None)


def clear(h: Holder) -> None:
    h.__dict__.clear()


def calls_drop(h: Holder) -> None:
    drop(h)


def unknown(callback) -> None:
    callback()


def library_only(names: list[str]) -> int:
    parts = []
    parts.append("x")
    parts.append(",".join(names))
    parts.append(f"{len(names)}".strip())
    return len(parts) + len("abc")


def shown(names: list[str]) -> str:
    return f"{names}"


def handed_unknown(value) -> int:
    return len(value)


def class_check(value: Holder) -> bool:
    return isinstance(value, Holder)


async def waits(h: Holder) -> None:
    await h.items_ready()


class Row:
    def __init__(self, raw: str) -> None:
        self.raw = raw


class Ranker:
    def __call__(self, name: str) -> int:
        return len(name)


def dumps(h: Holder) -> str:
    return json.dumps(h.__dict__)


def copied(names: list[str] | tuple[str, ...]) -> list[str]:
    out: list[str] = []
    for name in names:
        out.append(name)
    return out


def ordered(names: list[str] | tuple[str, ...]) -> list[str]:
    return sorted(names)


def checks(value: Holder, cls: type[Holder]) -> bool:
    return isinstance(value, cls)


def checks_any(value: object, cls: type[Holder]) -> bool:
    return isinstance(value, cls)


def present(first: str, last: str) -> list[str]:
    out: list[str] = []
    for part in filter(None, [first, last]):
        out.append(part)
    return out


def built_rows(cls: type[Row], raws: list[str]) -> int:
    total = 0
    for _ in map(cls, raws):
        total += 1
    return total


def by_len(first: str, last: str) -> list[str]:
    return sorted([first, last], key=len)


def by_partial(first: str, last: str, key: functools.partial[int]) -> list[str]:
    return sorted([first, last], key=key)


def by_ranker(first: str, last: str, ranker: Ranker) -> list[str]:
    return sorted([first, last], key=ranker)


def by_unknown(first: str, last: str, key) -> list[str]:
    return sorted([first, last], key=key)


def appended(h: Holder) -> bool:
    found = []
    found.append(h)
    return any(found)


def copied_list(h: Holder) -> bool:
    return any(list((h,)))


def generated(names: list[str]) -> bool:
    return any(name for name in names)


def keyed(first: str, last: str) -> list[str]:
    return sorted({first: 1, last: 2})


def merged(first: str, extra: dict[str, int]) -> list[str]:
    return sorted({first: 1, **extra})


async def locked(h: Holder, lock: asyncio.Lock) -> None:
    async with lock:
        h.items.append("x")


class Feed:
    def __init__(self) -> None:
        self.items: list[str] = []

    @functools.cached_property
    def count(self) -> int:
        return len(self.items)

    def rows(self):
        del self.count
        yield 1

    def make(self) -> list[int]:
        return [1]

    def refill(self) -> int:
        self.items.append("x")
        total = 0
        for _ in self.rows():
            total += 1
        return total

    def from_factory(self, h: Holder) -> int:
        total = 0
        for _ in self.make():
            total += 1
        for _ in factory(h):
            total += 1
        return total


def factory(h: Holder):
    return h
"#;

#[test]
fn removals_of_kept_values_by_name_and_by_unknown_code() {
    let index = project(&[("rm.py", KEPT_REMOVALS_PY)]);
    let removes = |q: &str| summary(&index, "rm", q).removes_kept().clone();
    let named = |n: &str| KeptRemoval::Named(Box::new(set(&[n.to_owned()])));
    assert_eq!(removes("drop"), named("size"));
    assert_eq!(removes("pop"), named("size"));
    assert_eq!(removes("clear"), KeptRemoval::Any);
    assert_eq!(removes("calls_drop"), named("size"));
    assert_eq!(removes("unknown"), KeptRemoval::Any);
    // `list.append` and `len` of a builtin list or string run no code of the project; a list's
    // string shows its items' `repr()`, of classes heki does not know.
    assert_eq!(removes("library_only"), KeptRemoval::Nothing);
    assert_eq!(removes("shown"), KeptRemoval::Any);
    // `len` of a value of a class heki does not know runs its `__len__`.
    assert_eq!(removes("handed_unknown"), KeptRemoval::Any);
    // `isinstance` looks up `__class__` on its first argument, and runs the metaclass's
    // `__instancecheck__` of its second, which a class without a metaclass of its own does not
    // define in the project.
    assert_eq!(removes("class_check"), KeptRemoval::Nothing);
    // Other tasks run while a coroutine waits.
    assert_eq!(removes("waits"), KeptRemoval::Any);
    // A call handed an object's `__dict__` may change it.
    assert_eq!(removes("dumps"), KeptRemoval::Any);
    // Iterating builtin containers runs their own iteration; the items `sorted` compares are of
    // classes heki does not know.
    assert_eq!(removes("copied"), KeptRemoval::Nothing);
    assert_eq!(removes("ordered"), KeptRemoval::Any);
    // A class object's `__instancecheck__` is its metaclass's; a value annotated `object` may
    // be of any class, whose `__class__` lookup may run its code.
    assert_eq!(removes("checks"), KeptRemoval::Nothing);
    assert_eq!(removes("checks_any"), KeptRemoval::Any);
    // `filter(None, ...)` calls nothing; `map` calls a project class while it is iterated.
    assert_eq!(removes("present"), KeptRemoval::Nothing);
    assert_eq!(removes("built_rows"), KeptRemoval::Any);
    // A key function: a builtin runs no project code; a `functools.partial`, an instance whose
    // class defines `__call__`, and a value of unknown type may.
    assert_eq!(removes("by_len"), KeptRemoval::Nothing);
    assert_eq!(removes("by_partial"), KeptRemoval::Any);
    assert_eq!(removes("by_ranker"), KeptRemoval::Any);
    assert_eq!(removes("by_unknown"), KeptRemoval::Any);
    // Items heki does not know: a display changed after it is built, what a builtin call or a
    // generator expression returns.
    assert_eq!(removes("appended"), KeptRemoval::Any);
    assert_eq!(removes("copied_list"), KeptRemoval::Any);
    assert_eq!(removes("generated"), KeptRemoval::Any);
    // A dict display used once hands on its keys; a `**` unpacking adds keys of another value.
    assert_eq!(removes("keyed"), KeptRemoval::Nothing);
    assert_eq!(removes("merged"), KeptRemoval::Any);
    // Leaving an `async with` awaits `__aexit__`: other tasks run then, whatever the manager.
    assert_eq!(removes("locked"), KeptRemoval::Any);
    // A generator runs its body while what it returns is iterated: each step of the loop is a
    // point of the generator's removals (its summary's), after the write before the loop.
    assert_eq!(removes("Feed.refill"), named("count"));
    let file = &index.files[&PathBuf::from("rm.py")];
    let refill = &file.cache_flows[&key("rm", "Feed.refill")][0];
    let rows_call = file
        .call_sites
        .iter()
        .find(|s| s.caller == key("rm", "Feed.refill") && s.recv_is_self)
        .map(|s| s.span)
        .unwrap();
    let steps = refill
        .blocks
        .iter()
        .flat_map(|b| &b.events)
        .filter(|(_, e)| *e == CacheEvent::Calls(rows_call))
        .count();
    assert!(steps > 0, "the loop's steps run the generator: {refill:#?}");
    // A builtin list a project method declares it returns iterates as a builtin; what another
    // project call returns runs its class's iteration, which may be anything.
    assert_eq!(removes("Feed.from_factory"), KeptRemoval::Any);
}

const LISTED_CACHES_PY: &str = r#"
import functools
from functools import cached_property as cp

from mylib import cached_property
from werkzeug.utils import cached_property as wcp


class A:
    @functools.cached_property
    def by_module(self) -> int:
        return 1

    @cp
    def by_alias(self) -> int:
        return 1

    @cached_property
    def lookalike(self) -> int:
        return 1

    @wcp
    def in_slot(self) -> int:
        return 1
"#;

#[test]
fn cached_property_decorators_the_catalog_lists_keep_their_value_in_the_instance_dict() {
    let index = project(&[("lc.py", LISTED_CACHES_PY)]);
    let of = |q: &str| {
        let s = summary(&index, "lc", q);
        (s.is_cached_property, s.listed_cache())
    };
    let listed = |in_slot| Some(ListedCache { in_slot });
    assert_eq!(of("A.by_module"), (true, listed(false)));
    // An alias import names the decorator it imports.
    assert_eq!(of("A.by_alias"), (true, listed(false)));
    // A `cached_property` of a library the catalog does not list is one by its name only.
    assert_eq!(of("A.lookalike"), (true, None));
    // Werkzeug keeps the value of an instance without a `__dict__` in a slot.
    assert_eq!(of("A.in_slot"), (true, listed(true)));
}

/// A chain of catalog methods on a state resolves as the calls written on an instance do: by the
/// class each step returns (its receiver's for a fluent method), to nothing the catalog knows
/// where a step has no entry or no class, and to no answer where a case changes the class.
#[test]
fn state_calls_follow_the_classes_the_catalog_returns() {
    let entry = |symbol: &str, return_type: Option<&str>, effects: Vec<ExecEffectKind>| {
        heki_kb::EcosystemEntry {
            symbol: symbol.to_owned(),
            return_type: return_type.map(str::to_owned),
            effects,
            ..heki_kb::EcosystemEntry::default()
        }
    };
    let cased = heki_kb::EcosystemEntry {
        cases: vec![heki_kb::ArgCase {
            arg: Some(0),
            return_type: Some("S2".to_owned()),
            ..heki_kb::ArgCase::default()
        }],
        ..entry("S.cased", Some("S"), Vec::new())
    };
    let kb = EffectiveEcosystemKb::materialize(
        vec![
            entry("S.step", Some("S2"), Vec::new()),
            entry("S.fluent", Some(heki_kb::SELF_RETURN_TYPE), Vec::new()),
            entry("S.untyped", None, Vec::new()),
            entry("S2.last", None, vec![BlockingDb]),
            entry("S.last", None, Vec::new()),
            cased,
        ],
        Vec::new(),
    );
    let call = |methods: &[&str]| {
        let methods: Vec<String> = methods.iter().map(|m| (*m).to_owned()).collect();
        summary::state_call(&kb, "S", &methods).map(|c| c.may_have(BlockingDb))
    };
    assert_eq!(call(&["step", "last"]), Some(true));
    assert_eq!(call(&["fluent", "last"]), Some(false));
    assert_eq!(call(&["fluent", "step", "last"]), Some(true));
    assert_eq!(call(&["untyped", "last"]), Some(false));
    assert_eq!(call(&["missing", "last"]), Some(false));
    assert_eq!(call(&["step", "missing"]), Some(false));
    assert_eq!(call(&["cased", "last"]), None);
}

const SCOPES: &str = "\
import asyncio
from contextlib import asynccontextmanager, contextmanager

import anyio

_timeout = asyncio.timeout


@asynccontextmanager
async def scoped():
    async with asyncio.TaskGroup() as tg:
        yield tg


@asynccontextmanager
async def maybe(seconds):
    if seconds is None:
        yield
    else:
        async with asyncio.timeout(seconds):
            yield


@asynccontextmanager
async def plain():
    yield 1


@asynccontextmanager
async def through_local():
    t = asyncio.timeout(1)
    async with t:
        yield


@asynccontextmanager
async def through_alias():
    async with _timeout(1):
        yield


@contextmanager
def sync_scope():
    with anyio.CancelScope():
        yield


@asynccontextmanager
async def after_exit():
    async with asyncio.timeout(1):
        pass
    yield


@asynccontextmanager
async def made_elsewhere(tg: asyncio.TaskGroup):
    async with tg:
        yield


@asynccontextmanager
async def outer():
    async with scoped():
        yield


@asynccontextmanager
async def outer_of_maybe():
    async with maybe(1):
        yield


async def not_a_manager():
    async with asyncio.TaskGroup():
        yield


@asynccontextmanager
async def locked(lock: asyncio.Lock):
    async with lock:
        yield


def tagged(f):
    return f


@tagged
@asynccontextmanager
async def tagged_scope():
    async with asyncio.TaskGroup():
        yield


@asynccontextmanager
async def twice():
    async with asyncio.TaskGroup():
        yield


@asynccontextmanager
async def twice():
    yield
";

/// `EffectSummary::holds_task_scope` of context-manager generators: a catalog task scope made
/// in the function (a call, a local bound to one, a module alias), entered around every yield,
/// some, or none; a scope made elsewhere is none; a project context manager entered around a
/// yield counts when it holds one at every yield, across modules too.
#[test]
fn context_managers_hold_task_scopes_across_their_yields() {
    let index = project(&[
        ("pkg/__init__.py", ""),
        ("pkg/scopes.py", SCOPES),
        (
            "pkg/use.py",
            "from contextlib import asynccontextmanager\n\nfrom .scopes import outer, plain\n\n\n\
             @asynccontextmanager\nasync def wrapped():\n    async with outer():\n        yield\n\n\n\
             @asynccontextmanager\nasync def wrapped_plain():\n    async with plain():\n        yield\n",
        ),
    ]);
    let holds = |module: &str, name: &str| summary(&index, module, name).holds_task_scope;
    use crate::task_scopes::HoldsScope::{Every, None as Nothing, Some as Part};
    for (name, want) in [
        ("scoped", Every),
        ("maybe", Part),
        ("plain", Nothing),
        ("through_local", Every),
        ("through_alias", Every),
        ("sync_scope", Every),
        ("after_exit", Nothing),
        ("made_elsewhere", Nothing),
        ("outer", Every),
        ("outer_of_maybe", Nothing),
        ("not_a_manager", Nothing),
        ("locked", Nothing),
        ("tagged_scope", Nothing),
        ("twice", Nothing),
    ] {
        assert_eq!(holds("pkg.scopes", name), want, "{name}");
    }
    assert_eq!(holds("pkg.use", "wrapped"), Every);
    assert_eq!(holds("pkg.use", "wrapped_plain"), Nothing);
    // Only context-manager generators carry the local facts.
    for name in ["not_a_manager", "tagged_scope", "twice"] {
        let s = summary(&index, "pkg.scopes", name);
        assert!(s.task_scopes.is_none(), "{name}");
    }
    let maybe = summary(&index, "pkg.scopes", "maybe");
    let facts = maybe
        .task_scopes
        .as_deref()
        .expect("a context-manager generator");
    assert_eq!((facts.yields, facts.covered), (2, 1));
}

/// A context manager entered through a method holds a scope only when every implementation
/// the call can run does: a subclass overriding it with a plain one leaves the call open.
#[test]
fn a_method_context_manager_holds_a_scope_when_every_implementation_does() {
    let base = "\
import asyncio
from contextlib import asynccontextmanager


class Runner:
    @asynccontextmanager
    async def run(self):
        async with asyncio.TaskGroup():
            yield

    @asynccontextmanager
    async def session(self):
        async with self.run():
            yield

    @staticmethod
    @asynccontextmanager
    async def fixed():
        async with asyncio.TaskGroup():
            yield
";
    let index = project(&[("pkg/__init__.py", ""), ("pkg/base.py", base)]);
    let holds =
        |index: &ProjectIndex| summary(index, "pkg.base", "Runner.session").holds_task_scope;
    assert_eq!(holds(&index), crate::task_scopes::HoldsScope::Every);
    let fixed = summary(&index, "pkg.base", "Runner.fixed").holds_task_scope;
    assert_eq!(fixed, crate::task_scopes::HoldsScope::Every);
    let sub = "\
from contextlib import asynccontextmanager

from .base import Runner


class Quiet(Runner):
    @asynccontextmanager
    async def run(self):
        yield
";
    let index = project(&[
        ("pkg/__init__.py", ""),
        ("pkg/base.py", base),
        ("pkg/sub.py", sub),
    ]);
    assert_eq!(holds(&index), crate::task_scopes::HoldsScope::None);
}

/// An edit moving a project context manager's yield out of its task group reaches the managers
/// entering it in other modules, as a fresh index computes them.
#[test]
fn an_edit_of_a_context_manager_reaches_the_managers_entering_it() {
    let files = [
        ("pkg/__init__.py", ""),
        ("pkg/scopes.py", SCOPES),
        (
            "pkg/use.py",
            "from contextlib import asynccontextmanager\n\nfrom .scopes import outer\n\n\n\
             @asynccontextmanager\nasync def wrapped():\n    async with outer():\n        yield\n",
        ),
    ];
    let mut index = project(&files);
    let wrapped = |index: &ProjectIndex| summary(index, "pkg.use", "wrapped").holds_task_scope;
    assert_eq!(wrapped(&index), crate::task_scopes::HoldsScope::Every);
    let moved = SCOPES.replace(
        "    async with asyncio.TaskGroup() as tg:\n        yield tg\n",
        "    async with asyncio.TaskGroup() as tg:\n        pass\n    yield tg\n",
    );
    reanalyze(&mut index, "pkg/scopes.py", &moved);
    assert_eq!(wrapped(&index), crate::task_scopes::HoldsScope::None);
    let fresh = project(&[files[0], ("pkg/scopes.py", &moved), files[2]]);
    assert_eq!(wrapped(&fresh), crate::task_scopes::HoldsScope::None);
    reanalyze(&mut index, "pkg/scopes.py", SCOPES);
    assert_eq!(wrapped(&index), crate::task_scopes::HoldsScope::Every);
}

/// A cycle of context managers entering each other holds a scope only where one is made: the
/// least fixpoint. Past the pass limit none holds one.
#[test]
fn a_cycle_of_context_managers_holds_a_scope_made_on_it_until_its_pass_limit() {
    let mut src = String::from("import asyncio\nfrom contextlib import asynccontextmanager\n\n");
    src.push_str(
        "@asynccontextmanager\nasync def cm0(n):\n    async with asyncio.TaskGroup():\n        \
         if n:\n            async with cm23(n - 1):\n                yield\n        else:\n            \
         yield\n\n",
    );
    for i in 1..24 {
        src.push_str(&format!(
            "@asynccontextmanager\nasync def cm{i}(n):\n    async with cm{}(n):\n        yield\n\n",
            i - 1
        ));
    }
    src.push_str(
        "@asynccontextmanager\nasync def ring_a():\n    async with ring_b():\n        yield\n\n\
         @asynccontextmanager\nasync def ring_b():\n    async with ring_a():\n        yield\n",
    );
    let mut index = project(&[("cms.py", &src)]);
    for i in 0..24 {
        let s = summary(&index, "cms", &format!("cm{i}"));
        assert_eq!(
            s.holds_task_scope,
            crate::task_scopes::HoldsScope::Every,
            "cm{i}"
        );
    }
    for name in ["ring_a", "ring_b"] {
        let s = summary(&index, "cms", name);
        assert_eq!(
            s.holds_task_scope,
            crate::task_scopes::HoldsScope::None,
            "{name}"
        );
    }
    let all: FxHashSet<FuncKey> = index.all_functions().collect();
    crate::callgraph::reset_to_local(&mut index, &all);
    // Visited along the chain, one pass per member converges: only no pass at all stops short.
    crate::callgraph::propagate_with_budget(&mut index, &all, 0);
    for i in 0..24 {
        let s = summary(&index, "cms", &format!("cm{i}"));
        assert_eq!(
            s.holds_task_scope,
            crate::task_scopes::HoldsScope::None,
            "cm{i}"
        );
    }
}

/// The references handing a generator function on (`ProjectIndex::hand_ons`): to a call making
/// it a context manager (`fastapi.Depends`, `contextlib.asynccontextmanager` called by hand), or
/// elsewhere (a registry), across modules, one call handing both on at its span included; a
/// function only called has none.
#[test]
fn generator_functions_handed_to_wrappers_and_elsewhere() {
    let index = project(&[
        ("pkg/__init__.py", ""),
        (
            "pkg/gen.py",
            "from fastapi import Depends\n\n\nasync def stream():\n    yield 1\n\n\n\
             async def other():\n    yield 2\n\n\ndef tick():\n    yield 3\n\n\n\
             def run():\n    return list(tick())\n\n\ndef dependency():\n    return Depends(stream)\n",
        ),
        (
            "pkg/app.py",
            "import contextlib\n\nfrom fastapi import Depends\n\nfrom .gen import other, stream\n\n\n\
             def endpoint(dep=Depends(stream)):\n    return dep\n\n\n\
             managed = contextlib.asynccontextmanager(stream)\nregistry = {\"other\": other}\n\n\n\
             def register(table):\n    table.append(other)\n",
        ),
        (
            "pkg/main.py",
            "from fastapi import FastAPI\n\nfrom .gen import other, stream\n\n\
             app = FastAPI(lifespan=stream, on_startup=[other])\n",
        ),
    ]);
    let hand_ons = index.hand_ons();
    let of = |name: &str| match hand_ons.of(&key("pkg.gen", name)) {
        heki_ir::walk::Answer::Known(sites) => sites.iter().map(|h| h.into_wrapper).collect(),
        heki_ir::walk::Answer::Open => panic!("open"),
    };
    let stream: Vec<bool> = of("stream");
    assert!(
        !stream.is_empty() && stream.iter().all(|w| *w),
        "{stream:?}"
    );
    let other: Vec<bool> = of("other");
    assert!(!other.is_empty() && other.iter().all(|w| !w), "{other:?}");
    assert!(of("tick").is_empty());
    // The default argument, the call by hand, and the global a function of its module loads.
    assert!(stream.len() >= 3, "{stream:?}");
}

/// A module whose references passed their budget may hand any function on: the answer is open.
#[test]
fn hand_ons_are_open_where_a_module_lists_references_past_their_budget() {
    let mut index = project(&[
        ("pkg/__init__.py", ""),
        ("pkg/gen.py", "async def stream():\n    yield 1\n"),
    ]);
    let file = (index.files.get_mut(Path::new("pkg/__init__.py"))).expect("indexed");
    file.opt_in_tables_mut().references_open = true;
    let hand_ons = index.hand_ons();
    assert!(matches!(
        hand_ons.of(&key("pkg.gen", "stream")),
        heki_ir::walk::Answer::Open
    ));
}

/// The data value flows of `module.qualname` in a project whose ecosystem rows are `patches`,
/// one line per flow: its source and the ends it reaches.
fn data_flows(
    files: &[(&str, &str)],
    patches: &[heki_kb::EcosystemPatch],
    module: &str,
    qualname: &str,
) -> Vec<String> {
    use data_values::{DataEnd, DataSource, SiteKind};
    let built: Vec<Built> = files.iter().map(|(rel, src)| build(rel, src)).collect();
    let inputs: Vec<ModuleInput<'_>> = built.iter().map(input).collect();
    let kb = EffectiveEcosystemKb::load_builtin(patches).unwrap();
    let index = analyze_project_for(
        &inputs,
        &[],
        &kb,
        None,
        None,
        TypedWrites::default(),
        OptInFacts::ALL,
    );
    let Some(facts) = summary(&index, module, qualname).data_values.as_deref() else {
        return Vec::new();
    };
    (facts.flows.iter())
        .map(|flow| {
            let source = match &flow.source {
                DataSource::Load {
                    symbol, container, ..
                } => format!(
                    "load {symbol}{}",
                    if *container { " (container)" } else { "" }
                ),
                DataSource::Typed { holder, .. } => {
                    format!("typed{}", if *holder { " (holder)" } else { "" })
                }
                DataSource::Param(i) => format!("param {i}"),
                DataSource::Result { callees, .. } => format!("result {}", callees[0].qualname),
            };
            let ends: Vec<String> = (flow.ends.iter())
                .map(|end| match end {
                    DataEnd::Return(kind) => {
                        format!("return{}", if kind.is_holder() { " (holder)" } else { "" })
                    }
                    DataEnd::Arg { callee, param, .. } => {
                        format!("arg {}#{param}", callee.qualname)
                    }
                    DataEnd::Site(site) => {
                        let kind = match site.kind {
                            SiteKind::Hashed => "hashed",
                            SiteKind::Compared { literal: true } => "compared literal",
                            SiteKind::Compared { literal: false } => "compared",
                            SiteKind::Truth => "truth",
                        };
                        let holder = site.value.is_holder();
                        format!("{kind}{}", if holder { " (holder)" } else { "" })
                    }
                })
                .collect();
            format!("{source}: {}", ends.join(", "))
        })
        .collect()
}

/// A loader's result reaches hashing, equality, and truthiness sites through items, iteration,
/// and the sequences built of it; constants that cannot merge with a boolean are no site.
#[test]
fn data_values_flow_from_a_loader_to_its_sites() {
    let src = r#"import json
import tomllib


def sites(text):
    doc = json.loads(text)
    enum = doc["enum"]
    members = set(enum)
    zero = enum[0] == 0
    big = enum[0] == 200
    named = enum[1] in ("a", "b")
    flags = enum[1] in (True, 2)
    for v in enum:
        if v:
            pass
    shown = not doc.get("x")
    told = bool(doc["y"])
    return members, zero, big, named, flags, shown, told


def held(text):
    doc = tomllib.loads(text)
    pair = [doc["a"], 1]
    keys = {doc["a"]: 1}
    holder = {"k": doc["c"]}
    copied = list(doc["d"])
    return set(pair), keys, dict(holder), frozenset(copied), doc["e"] == doc["f"]


def returned(text):
    return json.loads(text)
"#;
    let files = [("pkg/__init__.py", ""), ("pkg/m.py", src)];
    let sites = data_flows(&files, &[], "pkg.m", "sites");
    let loaded: Vec<&String> = sites.iter().filter(|s| s.starts_with("load")).collect();
    assert_eq!(
        loaded,
        ["load json.loads: hashed, compared literal, compared literal, truth, truth, truth"],
        "{sites:#?}"
    );
    let held = data_flows(&files, &[], "pkg.m", "held");
    assert_eq!(
        held,
        ["load tomllib.loads: hashed, hashed (holder), hashed, hashed (holder), compared"],
        "{held:#?}"
    );
    let returned = data_flows(&files, &[], "pkg.m", "returned");
    assert!(
        returned.contains(&"load json.loads: return".to_owned()),
        "{returned:#?}"
    );
}

/// A test of the value's kind on every path to a site keeps the kinds apart, and so does a
/// function a row says keeps them apart; a declared attribute and a declared mixed union are
/// sources; a project function's result and parameters are resolved through its facts.
#[test]
fn data_values_end_at_kind_tests_and_key_functions_and_cross_calls() {
    let kinds = r#"import json
from typing import Any

Scalar = bool | int | float | str | None


class Schema:
    default: Any
    enum: list[Any]


def key(v):
    return (type(v).__name__, v)


def guarded(text):
    v = json.loads(text)
    a = not isinstance(v, bool) and v == 0
    b = type(v) is int and v == 1
    return a, b, {key(v)}


def declared(schema: Schema, x: Scalar, xs: list[Scalar], n: int | float):
    return schema.default or schema.enum, x == 1, set(xs), n == 1


def load(text):
    return json.loads(text)["enum"]


def ident(x):
    return x


def hashes(x):
    return {x}
"#;
    let use_ = r#"from pkg.kinds import load, ident, hashes
import json


def members(text):
    return set(load(text)), set(ident(json.loads(text))), hashes(json.loads(text))
"#;
    let files = [
        ("pkg/__init__.py", ""),
        ("pkg/kinds.py", kinds),
        ("pkg/use.py", use_),
    ];
    let patch = |symbol: &str| heki_kb::EcosystemPatch {
        symbol: symbol.into(),
        ..heki_kb::EcosystemPatch::default()
    };
    let patches = [
        heki_kb::EcosystemPatch {
            data_value: Some(Some(heki_kb::DataKind::Json)),
            ..patch("pkg.kinds.Schema.default")
        },
        heki_kb::EcosystemPatch {
            data_value: Some(Some(heki_kb::DataKind::Json)),
            ..patch("pkg.kinds.Schema.enum")
        },
        heki_kb::EcosystemPatch {
            data_key: Some(true),
            ..patch("pkg.kinds.key")
        },
    ];
    let guarded = data_flows(&files, &patches, "pkg.kinds", "guarded");
    assert!(
        guarded.iter().all(|f| !f.starts_with("load")),
        "{guarded:#?}"
    );
    let declared = data_flows(&files, &patches, "pkg.kinds", "declared");
    for flow in [
        "load pkg.kinds.Schema.default: return (holder), truth",
        "load pkg.kinds.Schema.enum (container): return (holder)",
        "typed: compared literal",
        "typed (holder): hashed (holder)",
    ] {
        assert!(declared.contains(&flow.to_owned()), "{flow}: {declared:#?}");
    }
    assert_eq!(
        declared.iter().filter(|f| f.starts_with("typed")).count(),
        2
    );
    let built: Vec<Built> = files.iter().map(|(rel, src)| build(rel, src)).collect();
    let inputs: Vec<ModuleInput<'_>> = built.iter().map(input).collect();
    let index = analyze_project_for(
        &inputs,
        &[],
        &kb(),
        None,
        None,
        TypedWrites::default(),
        OptInFacts::ALL,
    );
    let facts = |q: &str, m: &str| summary(&index, m, q).data_values.as_deref().unwrap();
    assert!(!facts("load", "pkg.kinds").returns.is_empty());
    let ident = facts("ident", "pkg.kinds");
    assert_eq!(ident.returns_params.len(), 1);
    assert!(!ident.returns_param(0).is_empty());
    let hashes = facts("hashes", "pkg.kinds");
    assert_eq!(
        hashes
            .hash_params
            .iter()
            .map(|(p, _)| *p)
            .collect::<Vec<_>>(),
        [0]
    );
    assert!(ident.returns.is_empty());
    let resolved = data_values::resolve(
        &|k| index.summary(k),
        facts("members", "pkg.use"),
        data_values::Live::Loaded,
    );
    assert_eq!(resolved.sites.len(), 2, "{resolved:#?}");
    assert!(resolved.args.iter().any(|a| !a.hashed.is_empty()));
    // Without the callee rows nothing is reached.
    let none = data_values::resolve(
        &|_| None,
        facts("members", "pkg.use"),
        data_values::Live::Loaded,
    );
    assert!(none.sites.is_empty() && none.args.is_empty(), "{none:#?}");
}

/// A kind test in the same block removes only the sites after it; a float constant merges with a boolean only
/// when it is `0.0` or `1.0`; a container with an element that is no constant is a plain
/// comparison.
#[test]
fn data_values_float_constants_container_elements_and_same_block_kind_tests() {
    let src = r#"import json


def floats(text, other):
    v = json.loads(text)
    return v == 1.0, v == 0.0, v == 2.5, v in (1, other), v in (2, 3)


def same_block(text):
    v = json.loads(text)
    before = v == 0
    tested = isinstance(v, bool)
    after = v == 1
    return before, tested, after
"#;
    let files = [("pkg/__init__.py", ""), ("pkg/m.py", src)];
    let patches = [];
    // `2.5` and `(2, 3)` merge with no boolean: no site.
    let floats: Vec<String> = data_flows(&files, &patches, "pkg.m", "floats")
        .into_iter()
        .filter(|f| f.starts_with("load"))
        .collect();
    assert_eq!(
        floats,
        ["load json.loads: compared literal, compared literal, compared"],
        "{floats:#?}"
    );
    let same_block = data_flows(&files, &patches, "pkg.m", "same_block");
    assert_eq!(
        same_block,
        ["load json.loads: compared literal"],
        "{same_block:#?}"
    );
}

/// An instance of a class whose `__init__` the project rebinds is an open value; the attribute
/// a row lists is still read on its class.
#[test]
fn data_values_read_the_attribute_of_an_open_instance() {
    let src = r#"class Schema:
    def __init__(self, raw):
        self.default = raw.get("default")


def wrap(f):
    return f


Schema.__init__ = wrap(Schema.__init__)


def opened():
    s = Schema({})
    return s.default
"#;
    let files = [("pkg/__init__.py", ""), ("pkg/m.py", src)];
    let patches = [heki_kb::EcosystemPatch {
        symbol: "pkg.m.Schema.default".into(),
        data_value: Some(Some(heki_kb::DataKind::Json)),
        ..heki_kb::EcosystemPatch::default()
    }];
    let opened = data_flows(&files, &patches, "pkg.m", "opened");
    assert_eq!(opened, ["load pkg.m.Schema.default: return"], "{opened:#?}");
}

#[test]
fn data_values_read_the_attribute_of_an_instance_a_rebound_method_returns() {
    let src = r#"class Schema:
    def __init__(self, raw):
        self.default = raw.get("default")

    def copy(self) -> "Schema":
        return self


def wrap(f):
    return f


Schema.copy = wrap(Schema.copy)


def rebound():
    s = Schema({}).copy()
    return s.default
"#;
    let files = [("pkg/__init__.py", ""), ("pkg/m.py", src)];
    let patches = [heki_kb::EcosystemPatch {
        symbol: "pkg.m.Schema.default".into(),
        data_value: Some(Some(heki_kb::DataKind::Json)),
        ..heki_kb::EcosystemPatch::default()
    }];
    let flows = data_flows(&files, &patches, "pkg.m", "rebound");
    assert_eq!(flows, ["load pkg.m.Schema.default: return"], "{flows:#?}");
}

/// An exception class of the project derives from its bases and their MROs in the class rows;
/// a library class has the MRO of its class row, `BaseException` none past itself; a class
/// placed nowhere is taken by `except BaseException` only.
#[test]
fn exception_classes_are_placed_through_the_project_and_the_class_rows() {
    use crate::exc_classes::ExcClasses;
    use crate::handlers::Takes;
    let index = project(&[(
        "errors.py",
        "import json\nfrom outside import Missing\n\nclass Bad(ValueError):\n    pass\n\n\
         class Worse(Bad, json.JSONDecodeError):\n    pass\n\nclass Lost(Missing):\n    pass\n\n\
         class Stop(BaseException):\n    pass\n",
    )]);
    let decls = index.project_decls();
    let kb = kb();
    let classes = ExcClasses::new(&decls, kb.stubs());
    let worse = classes.mro("errors.Worse").unwrap();
    assert_eq!(worse[0], "errors.Worse");
    assert_eq!(
        worse.iter().map(String::as_str).collect::<BTreeSet<_>>(),
        set(&[
            "errors.Worse",
            "errors.Bad",
            "builtins.ValueError",
            "builtins.Exception",
            "builtins.BaseException",
            "json.decoder.JSONDecodeError",
        ])
    );
    assert_eq!(
        classes.mro("json.JSONDecodeError").unwrap(),
        [
            "json.decoder.JSONDecodeError",
            "builtins.ValueError",
            "builtins.Exception",
            "builtins.BaseException",
        ]
    );
    assert_eq!(
        classes.mro("builtins.BaseException").unwrap(),
        ["builtins.BaseException"]
    );
    assert_eq!(
        classes.mro("errors.Stop").unwrap(),
        ["errors.Stop", "builtins.BaseException"]
    );
    assert_eq!(classes.mro("errors.Lost"), None);
    assert_eq!(classes.mro("outside.Missing"), None);
    let takes = |clause, raised| classes.takes(clause, raised);
    assert_eq!(takes("builtins.ValueError", "errors.Worse"), Takes::Yes);
    assert_eq!(takes("json.JSONDecodeError", "errors.Worse"), Takes::Yes);
    assert_eq!(takes("builtins.OSError", "errors.Bad"), Takes::No);
    assert_eq!(takes("builtins.Exception", "errors.Lost"), Takes::Unknown);
    assert_eq!(takes("builtins.BaseException", "errors.Lost"), Takes::Yes);
    assert_eq!(takes("errors.Stop", "errors.Stop"), Takes::Yes);
    assert_eq!(takes("builtins.Exception", "errors.Stop"), Takes::No);
}

/// A comment that moves the code changes no set-order fact (`EFF112`'s flows): Early Cutoff
/// compares them without their spans, whatever end a flow has (here a progress line).
#[test]
fn a_moved_line_changes_no_set_order_fact() {
    let src = "from pathlib import Path\n\n\ndef clean(names: set[str]) -> None:\n    for name in names:\n        print(\"removing \" + name)\n        Path(name).unlink()\n";
    let order = |src: &str| {
        let built = [build("tidy.py", src)];
        let inputs: Vec<ModuleInput<'_>> = built.iter().map(input).collect();
        let index = analyze_project_for(
            &inputs,
            &[],
            &kb(),
            None,
            None,
            TypedWrites::default(),
            OptInFacts::ALL,
        );
        let s = summary(&index, "tidy", "clean");
        (
            s.set_order.clone().unwrap(),
            s.without_locations().set_order.unwrap(),
        )
    };
    let (here, here_without) = order(src);
    let (moved, moved_without) = order(&format!("# moved\n{src}"));
    let ends = || here.flows.iter().flat_map(|f| &f.ends);
    assert!(
        ends().any(|e| matches!(e, crate::order_flow::OrderEnd::Progress { .. })),
        "{here:?}"
    );
    assert_ne!(here, moved);
    assert_eq!(here_without, moved_without);
}

/// A cycle past its iteration budget may raise more than its members say, also with the raise
/// facts opted in (as EFF121 reads them), where the cycle marks each member's fact open, and
/// the effects around its raises may be more than they list.
#[test]
fn a_cycle_past_its_iteration_budget_may_raise_anything() {
    let mut src = String::from("SEEN: list[int] = []\n\n");
    for i in 0..24 {
        src.push_str(&format!(
            "def f{i}(n: int) -> int:\n    SEEN.append(n)\n    if n == {i}:\n        raise ValueError(n)\n    return f{}(n - 1)\n\n",
            (i + 1) % 24
        ));
    }
    let built = [build("ring.py", &src)];
    let inputs: Vec<ModuleInput<'_>> = built.iter().map(input).collect();
    let opt_in = OptInFacts::ALL;
    assert!(opt_in.raises);
    let mut index = analyze_project_for(
        &inputs,
        &[],
        &kb(),
        None,
        None,
        TypedWrites::default(),
        opt_in,
    );
    let raises = |index: &ProjectIndex| summary(index, "ring", "f0").raises.clone().unwrap();
    assert!(!raises(&index).open);
    let before = |index: &ProjectIndex| raises(index).around["builtins.ValueError"].before.clone();
    assert!(before(&index).globals && !before(&index).open);
    let all: FxHashSet<FuncKey> = index.all_functions().collect();
    crate::callgraph::reset_to_local(&mut index, &all);
    crate::callgraph::propagate_with_budget(&mut index, &all, 1);
    assert!(raises(&index).open);
    assert!(before(&index).open);
    // With the raise facts off, the cycle past its budget leaves them unset.
    let opt_in = OptInFacts {
        raises: false,
        ..OptInFacts::ALL
    };
    let mut index = analyze_project_for(
        &inputs,
        &[],
        &kb(),
        None,
        None,
        TypedWrites::default(),
        opt_in,
    );
    crate::callgraph::reset_to_local(&mut index, &all);
    crate::callgraph::propagate_with_budget(&mut index, &all, 1);
    assert!(summary(&index, "ring", "f0").raises.is_none());
}

/// Early Cutoff reads the data-value facts without their spans: a comment that moves the truth
/// test of a parameter of a mixed union (`bool | int`, a typed source) down a line changes no
/// fact of the function.
#[test]
fn a_moved_truth_test_of_a_mixed_union_parameter_changes_no_fact() {
    let src = "def parse(flag: bool | int) -> int:\n    if flag:\n        return 1\n    return 0\n";
    let files = [("pkg/__init__.py", ""), ("pkg/m.py", src)];
    let built: Vec<Built> = files.iter().map(|(rel, src)| build(rel, src)).collect();
    let inputs: Vec<ModuleInput<'_>> = built.iter().map(input).collect();
    let mut index = analyze_project_for(
        &inputs,
        &[],
        &kb(),
        None,
        None,
        TypedWrites::default(),
        OptInFacts::ALL,
    );
    let typed = |index: &ProjectIndex| {
        let facts = summary(index, "pkg.m", "parse")
            .data_values
            .as_deref()
            .unwrap();
        (facts.flows.iter()).any(|f| matches!(f.source, data_values::DataSource::Typed { .. }))
    };
    assert!(typed(&index));
    let res = reanalyze(&mut index, "pkg/m.py", &format!("# moved\n{src}"));
    assert!(res.changed.is_empty(), "{res:?}");
    assert!(typed(&index));
}
