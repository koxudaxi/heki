//! Files heki writes into a project (`--fix`, `--update-baseline`) are replaced whole or left
//! as they were.
#![cfg(unix)]

mod common;

use common::Project;

/// `count` functions with an `OPT101` fix each, which a run selecting the rule applies.
fn fixable(count: usize) -> String {
    (0..count)
        .map(|n| format!("def f_{n}(items):\n    x = []\n    for i in items:\n        x = x + [i]\n    return x\n\n\n"))
        .collect()
}

/// `count` coroutines with an `EFF101` report each.
fn blocking(count: usize) -> String {
    let handlers: String = (0..count)
        .map(|n| format!("async def handler_{n}():\n    time.sleep(1)\n\n\n"))
        .collect();
    format!("import time\n\n\n{handlers}")
}

#[cfg(target_os = "linux")]
mod write_limit {
    use super::common::{Project, heki_command, output};
    use super::{blocking, fixable};
    use std::process::Command;

    /// `heki check --heuristic --fail-on warning <args>` in `p` with every file it writes limited
    /// to one block of the shell (512 or 1024 bytes) and `SIGXFSZ` ignored, so that a write past
    /// the limit fails with an error instead of ending the process. An instrumented build writes
    /// its coverage profile when the process exits, and the limit would cut that file, so the
    /// profile of this run goes to `/dev/null`: the save's lines are covered by the runs without
    /// a limit.
    fn small_files(p: &Project, args: &[&str]) -> Command {
        let heki = heki_command();
        let mut command = Command::new("sh");
        command
            .args(["-c", "ulimit -f 1 && trap '' XFSZ && exec \"$0\" \"$@\""])
            .arg(heki.get_program())
            .args(["check", "--heuristic", "--fail-on", "warning"])
            .args(args)
            .current_dir(&p.dir);
        command.env("LLVM_PROFILE_FILE", "/dev/null");
        for (key, value) in heki.get_envs() {
            match value {
                Some(value) => command.env(key, value),
                None => command.env_remove(key),
            };
        }
        command
    }

    fn check_with_small_files(p: &Project, args: &[&str]) -> (i32, String, String) {
        output(&mut small_files(p, args))
    }

    fn names(p: &Project) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(&p.dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    /// The write that meets the limit is a short one, and only the next one fails.
    #[test]
    fn a_report_past_the_file_size_limit_is_an_error() {
        let p = Project::new("save_report_limit");
        p.write("a.py", &fixable(40));
        let report = std::fs::File::create(p.dir.join("report.json")).unwrap();
        let mut check = small_files(&p, &["--select", "OPT101", "--output-format", "json"]);
        let (code, _, stderr) = output(check.stdout(report));
        assert_eq!(code, 2, "{stderr}");
        let lost = "error: cannot write the output: File too large";
        assert!(stderr.contains(lost), "{stderr}");
    }

    #[test]
    fn a_fix_past_the_file_size_limit_leaves_the_source_whole() {
        let p = Project::new("save_fix_limit");
        let src = fixable(40);
        p.write("a.py", &src);
        let before = names(&p);
        let (code, _, stderr) = check_with_small_files(&p, &["--fix", "--extend-select", "OPT101"]);
        assert_eq!(code, 2, "{stderr}");
        assert!(stderr.contains("File too large"), "{stderr}");
        assert_eq!(p.read("a.py"), src);
        assert_eq!(names(&p), before);
    }

    #[test]
    fn a_baseline_past_the_file_size_limit_leaves_the_old_baseline_whole() {
        let p = Project::new("save_baseline_limit");
        p.write("a.py", &blocking(41));
        let update = ["--baseline", "b.toml", "--update-baseline"];
        let (code, _, stderr) = p.check(&update);
        assert_eq!(code, 0, "{stderr}");
        let baseline = p.read("b.toml");
        assert!(baseline.len() > 1024, "{baseline}");
        // A baseline only shrinks.
        p.write("a.py", &blocking(40));
        let before = names(&p);
        let (code, _, stderr) = check_with_small_files(&p, &update);
        assert_eq!(code, 2, "{stderr}");
        assert!(stderr.contains("File too large"), "{stderr}");
        assert_eq!(p.read("b.toml"), baseline);
        assert_eq!(names(&p), before);
    }
}

#[cfg(unix)]
mod unix {
    use super::{Project, blocking, fixable};
    use std::os::unix::fs::PermissionsExt;

    fn set_mode(p: &Project, rel: &str, mode: u32) {
        std::fs::set_permissions(p.dir.join(rel), std::fs::Permissions::from_mode(mode)).unwrap();
    }

    fn mode(p: &Project, rel: &str) -> u32 {
        std::fs::metadata(p.dir.join(rel))
            .unwrap()
            .permissions()
            .mode()
            & 0o7777
    }

    #[test]
    fn a_fixed_file_keeps_its_permissions() {
        let p = Project::new("save_fix_mode");
        p.write("a.py", &fixable(1));
        set_mode(&p, "a.py", 0o754);
        let (code, _, stderr) = p.check(&["--fix", "--extend-select", "OPT101"]);
        assert_eq!(code, 0, "{stderr}");
        assert!(p.read("a.py").contains("x.append(i)"));
        assert_eq!(mode(&p, "a.py"), 0o754);
    }

    #[test]
    fn a_file_with_a_name_near_the_length_limit_is_fixed() {
        let p = Project::new("save_fix_long_name");
        let name = format!("{}.py", "a".repeat(235));
        p.write(&name, &fixable(1));
        let (code, _, stderr) = p.check(&["--fix", "--extend-select", "OPT101"]);
        assert_eq!(code, 0, "{stderr}");
        assert!(p.read(&name).contains("x.append(i)"));
    }

    /// Renaming over the file would succeed in a writable directory; a file that cannot be written
    /// is left as it is.
    #[test]
    fn a_read_only_file_is_not_fixed() {
        let p = Project::new("save_fix_read_only");
        let src = fixable(1);
        p.write("a.py", &src);
        set_mode(&p, "a.py", 0o444);
        let (code, _, stderr) = p.check(&["--fix", "--extend-select", "OPT101"]);
        assert_eq!(code, 2, "{stderr}");
        assert!(stderr.contains("cannot write the file"), "{stderr}");
        assert_eq!(p.read("a.py"), src);
        assert_eq!(mode(&p, "a.py"), 0o444);
    }

    #[test]
    fn a_baseline_behind_a_link_is_written_through_it() {
        let p = Project::new("save_baseline_link");
        p.write("a.py", &blocking(2));
        std::fs::create_dir(p.dir.join("kept")).unwrap();
        let (code, _, stderr) = p.check(&["--baseline", "kept/b.toml", "--update-baseline"]);
        assert_eq!(code, 0, "{stderr}");
        std::os::unix::fs::symlink("kept/b.toml", p.dir.join("b.toml")).unwrap();
        p.write("a.py", &blocking(1));
        let (code, _, stderr) = p.check(&["--baseline", "b.toml", "--update-baseline"]);
        assert_eq!(code, 0, "{stderr}");
        let link = std::fs::symlink_metadata(p.dir.join("b.toml")).unwrap();
        assert!(link.file_type().is_symlink());
        let baseline = p.read("kept/b.toml");
        assert!(
            baseline.contains("handler_0") && !baseline.contains("handler_1"),
            "{baseline}"
        );
    }
}
