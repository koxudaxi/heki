//! The wall and CPU time of each phase of a run (`HEKI_TIMING`), for measuring heki itself.

/// Set (to any value but empty), the commands [`timed`] runs print to stderr the wall and
/// CPU time of each phase of the run: for measuring heki itself, not a setting.
const TIMING_ENV: &str = "HEKI_TIMING";

/// `run()` as the phase `command`, followed by the table of its phases when [`TIMING_ENV`] asks.
pub(crate) fn timed<T>(command: &'static str, run: impl FnOnce() -> T) -> T {
    let timing = std::env::var_os(TIMING_ENV).is_some_and(|v| !v.is_empty());
    if timing {
        heki_ir::walk::record_phases();
    }
    let done = {
        let _phase = heki_ir::walk::phase(command);
        run()
    };
    if timing {
        eprint!("{}", phase_table(&heki_ir::walk::recorded_phases()));
    }
    done
}

/// One line per phase of `phases`, indented by its depth: the name, the wall time, the CPU time
/// of every thread in it (`-` where unknown), and their ratio, which is near 1 for a phase that
/// runs on one thread.
fn phase_table(phases: &[heki_ir::walk::PhaseRecord]) -> String {
    phases
        .iter()
        .map(|p| {
            let wall = p.wall.as_secs_f64();
            let cpu = p.cpu.map(|cpu| cpu.as_secs_f64());
            let ratio =
                cpu.map_or_else(|| "-".to_owned(), |c| format!("{:.1}", c / wall.max(1e-9)));
            let cpu = cpu.map_or_else(|| "-".to_owned(), |c| format!("{c:.3}"));
            let name = format!("{}{}", "  ".repeat(p.depth), p.name);
            format!(
                "heki timing: {name:<16} wall {wall:>8.3} s  cpu {cpu:>8} s  cpu/wall {ratio}\n"
            )
        })
        .collect()
}
