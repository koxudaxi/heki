//! Incremental LSP server for `heki server` / `heki lsp`, and the engine behind
//! `heki check --watch`.
//!
//! - The background workspace index keeps `heki_effect::ProjectIndex` (lightweight
//!   `FileSummary` + reverse call graph) and drops IR bodies.
//! - `didChange` (250 ms debounce) re-analyzes only the edited file; `ProjectIndex::update_file`
//!   reports Early Cutoff, and the affected files are re-analyzed on `didSave`.
//! - Call-chain hops become `DiagnosticRelatedInformation`; `OPT` edits become `quickfix` /
//!   `refactor.rewrite.heki` code actions; every diagnostic offers `# heki: ignore[CODE]`.

mod contract_reach;
pub mod convert;
pub mod engine;
mod pending;
pub mod server;
mod watch;

pub use engine::{
    CONFIG_FILES, EditOutcome, EngineError, EngineStats, Selectors, Source, Workspace,
};
pub use server::run_stdio;

#[cfg(test)]
mod invariant_tests {
    /// The types that hold IR, a parsed module, or a semantic model.
    const IR_TYPES: [&str; 10] = [
        "ModuleIr",
        "IrFunction",
        "BasicBlock",
        "InstKind",
        "ParsedFile",
        "ParsedModule",
        "ModuleUnit",
        "SemanticModel",
        "TypeCtx",
        "Project",
    ];

    /// The resident state (`Workspace`, the server's `State`, and the index they keep:
    /// `ProjectIndex`, its `FileSummary` per file, and the `EffectSummary` per function) never
    /// holds IR or semantic models, only summaries, metadata, and open documents' text. The
    /// test reads the fields of each struct, not the types they name in turn.
    #[test]
    fn resident_state_holds_no_ir() {
        for (file, structs) in [
            (
                include_str!("engine.rs"),
                &["pub struct Workspace", "struct FileMeta"][..],
            ),
            (
                include_str!("server.rs"),
                &["struct State", "struct Doc"][..],
            ),
            (
                include_str!("../../heki_effect/src/lib.rs"),
                &[
                    "pub struct ProjectIndex",
                    "pub struct FileSummary",
                    "pub struct EffectSummary",
                ][..],
            ),
        ] {
            for name in structs {
                let start = file.find(&format!("{name} {{")).expect(name);
                let body = &file[start..start + file[start..].find("\n}").unwrap()];
                let fields = body.lines().filter(|l| !l.trim_start().starts_with("//"));
                let names: Vec<&str> = fields
                    .flat_map(|l| l.split(|c: char| !c.is_alphanumeric() && c != '_'))
                    .collect();
                for forbidden in IR_TYPES {
                    assert!(
                        !names.contains(&forbidden),
                        "ARCHITECTURE VIOLATION: `{name}` keeps `{forbidden}` resident"
                    );
                }
            }
        }
    }
}
