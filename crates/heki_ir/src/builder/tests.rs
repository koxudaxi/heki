use super::*;
use heki_ast::parse_module;
use heki_env::PythonVersion;

/// Invariant guard: replacement chains are acyclic by construction, but a corrupted map
/// (a self-loop or a cycle) must still terminate instead of hanging the build.
#[test]
fn resolve_replacement_terminates_on_corrupted_maps() {
    let self_loop: FxHashMap<VarId, VarId> = [(VarId(1), VarId(1))].into_iter().collect();
    assert_eq!(resolve_replacement(&self_loop, VarId(1)), VarId(1));

    let cycle: FxHashMap<VarId, VarId> = [(VarId(1), VarId(2)), (VarId(2), VarId(1))]
        .into_iter()
        .collect();
    let end = resolve_replacement(&cycle, VarId(1));
    assert!(end == VarId(1) || end == VarId(2), "{end:?}");
}

/// The blocks of [`ModuleIr::star_imports`] are the module body's: a star import in another body,
/// which Python refuses, is none of them.
#[test]
fn star_imports_are_those_of_the_module_body() {
    let src = "\
if flag:
    from shapes import *
def load(path):
    with open(path) as file:
        from shapes import *
class Loader:
    for name in names:
        from shapes import *
";
    let parsed = parse_module(src).unwrap();
    let profile = RuntimeProfile::from(PythonVersion::PY315);
    let semantic = heki_semantic::analyze_module(&parsed, src, profile);
    let ir = build_module_ir(&parsed, src, &semantic, profile);
    assert_eq!(semantic.star_imports.len(), 3);
    let start = src.find("from").unwrap() as u32;
    let recorded: Vec<u32> = ir.star_imports.iter().map(|(_, span)| span.start).collect();
    assert_eq!(recorded, [start]);
    assert!(ir.has_star_import);
}
