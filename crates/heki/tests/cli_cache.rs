//! The cache of `heki check` and `heki recommend`: where it is, what turns it off, what a damaged
//! or foreign pack does, how many packs stay, and `heki clean`. That a warm run prints what a cold
//! run does is checked by every end-to-end test through `common::Project::heki`.

mod common;

use common::{Project, heki_command, output, packs};
use std::path::Path;

/// A waiting call on the event loop: one `EFF101` report, which fails the run.
const BLOCKS: &str = "import time\n\n\nasync def handler():\n    time.sleep(1)\n";

/// `heki check <args>` in `dir` with the cache on, and the environment `env`.
fn check(dir: &Path, args: &[&str], env: &[(&str, &str)]) -> (i32, String, String) {
    let mut command = heki_command();
    command
        .arg("check")
        .args(args)
        .current_dir(dir)
        .env_remove("HEKI_NO_CACHE")
        .envs(env.iter().copied());
    output(&mut command)
}

fn project() -> Project {
    let p = Project::new("cache");
    p.write("pkg/__init__.py", "").write("pkg/mod.py", BLOCKS);
    p
}

#[test]
fn the_cache_is_in_the_project_root_marked_and_ignored_by_git() {
    let p = project();
    let cold = check(&p.dir, &[], &[]);
    assert!(cold.1.contains("EFF101"), "{cold:?}");
    let cache = p.dir.join(".heki_cache");
    assert_eq!(
        p.read(".heki_cache/.gitignore"),
        "# Automatically created by heki.\n*\n"
    );
    assert!(
        p.read(".heki_cache/CACHEDIR.TAG")
            .starts_with("Signature: 8a477f597d28d172789f06886806bc55")
    );
    assert_eq!(packs(&cache).len(), 1);
    // From a subdirectory the project root is the same, and so is the folder.
    let below = check(&p.dir.join("pkg"), &["."], &[]);
    assert_eq!(below.0, 1, "{below:?}");
    assert_eq!(packs(&cache).len(), 2, "another PATHS keeps its own pack");
}

#[test]
fn a_changed_file_is_analyzed_again() {
    let p = project();
    let cold = check(&p.dir, &[], &[]);
    assert_eq!(cold.0, 1, "{cold:?}");
    p.write(
        "pkg/mod.py",
        "import time\n\n\ndef handler():\n    time.sleep(1)\n",
    );
    let edited = check(&p.dir, &[], &[]);
    assert_eq!(edited.0, 0, "{edited:?}");
    assert!(!edited.1.contains("EFF101"), "{edited:?}");
    p.write("pkg/mod.py", BLOCKS);
    assert_eq!(check(&p.dir, &[], &[]), cold);
    assert_eq!(
        packs(&p.dir.join(".heki_cache")).len(),
        1,
        "one pack per configuration and PATHS"
    );
}

#[test]
fn no_cache_reads_and_writes_none() {
    let p = project();
    for (args, env) in [
        (&["--no-cache"][..], &[][..]),
        (&["-n"][..], &[][..]),
        (&[][..], &[("HEKI_NO_CACHE", "true")][..]),
    ] {
        let run = check(&p.dir, args, env);
        assert_eq!(run.0, 1, "{run:?}");
        assert!(!p.dir.join(".heki_cache").exists(), "{args:?} {env:?}");
    }
}

#[test]
fn the_folder_is_the_command_line_s_then_the_environment_s_then_the_configuration_s() {
    let p = project();
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki]\ncache-dir = \"from-config\"\n",
    );
    check(&p.dir.join("pkg"), &[".."], &[]);
    assert_eq!(
        packs(&p.dir.join("from-config")).len(),
        1,
        "relative to the project root"
    );
    check(&p.dir, &[], &[("HEKI_CACHE_DIR", "from-env")]);
    assert_eq!(packs(&p.dir.join("from-env")).len(), 1);
    check(
        &p.dir,
        &["--cache-dir", "from-cli"],
        &[("HEKI_CACHE_DIR", "from-env-2")],
    );
    assert_eq!(packs(&p.dir.join("from-cli")).len(), 1);
    assert!(!p.dir.join("from-env-2").exists());
    // A folder that exists gets no `.gitignore` or `CACHEDIR.TAG`: its own files stay visible
    // to Git and to the next run.
    for _ in 0..2 {
        let run = check(&p.dir, &["--cache-dir", "."], &[]);
        assert!(run.1.contains("EFF101"), "{run:?}");
    }
    assert_eq!(packs(&p.dir).len(), 1);
    assert!(!p.dir.join(".gitignore").exists());
    assert!(!p.dir.join("CACHEDIR.TAG").exists());
    assert!(!p.dir.join(".heki_cache").exists());
}

#[test]
fn a_damaged_or_foreign_pack_is_ignored_and_written_again() {
    let p = project();
    let cold = check(&p.dir, &[], &[]);
    let pack = packs(&p.dir.join(".heki_cache")).remove(0);
    let good = std::fs::read(&pack).unwrap();
    // The body is still JSON, of another report: only the checksum tells.
    let at = good.windows(6).position(|w| w == b"EFF101").unwrap();
    let mut changed = good.clone();
    changed[at..at + 6].copy_from_slice(b"EFF102");
    let mut foreign = good.clone();
    foreign[..9].copy_from_slice(b"OTHERFILE");
    let damaged: [&[u8]; 5] = [
        &[],
        &good[..20],
        &good[..good.len() - 1],
        &changed,
        &foreign,
    ];
    for bytes in damaged {
        std::fs::write(&pack, bytes).unwrap();
        assert_eq!(check(&p.dir, &[], &[]), cold);
        assert_eq!(std::fs::read(&pack).unwrap(), good);
    }
}

#[test]
fn a_cache_that_cannot_be_written_leaves_the_output_as_it_is() {
    let p = project();
    let cold = check(&p.dir, &[], &[]);
    let pack = packs(&p.dir.join(".heki_cache")).remove(0);
    std::fs::remove_file(&pack).unwrap();
    std::fs::create_dir(&pack).unwrap();
    let blocked = check(&p.dir, &[], &[]);
    assert_eq!((blocked.0, &blocked.1), (cold.0, &cold.1));
    assert!(
        blocked
            .2
            .contains("warning: heki could not write its cache at"),
        "{blocked:?}"
    );
    let folder = pack.parent().unwrap();
    let left: Vec<_> = std::fs::read_dir(folder)
        .unwrap()
        .flatten()
        .map(|e| e.file_name())
        .collect();
    assert_eq!(left.len(), 1, "no file left aside: {left:?}");
    p.write("file", "");
    let under_a_file = check(&p.dir, &["--cache-dir", "file/cache"], &[]);
    assert_eq!((under_a_file.0, &under_a_file.1), (cold.0, &cold.1));
    assert!(
        under_a_file.2.contains("could not write its cache"),
        "{under_a_file:?}"
    );
}

#[test]
fn a_version_folder_keeps_the_most_recent_packs() {
    let p = project();
    let rules = [
        "MUT101", "MUT112", "MUT115", "MUT118", "EFF101", "EFF102", "EFF103", "EFF105", "EFF106",
        "OPT101",
    ];
    for rule in rules {
        check(&p.dir, &["--select", rule], &[]);
    }
    assert_eq!(packs(&p.dir.join(".heki_cache")).len(), 8);
}

#[test]
fn clean_removes_every_cache_folder_below_the_working_directory() {
    let p = project();
    check(&p.dir, &[], &[]);
    std::fs::create_dir_all(p.dir.join("pkg/.heki_cache/1")).unwrap();
    p.write("pkg/.heki_cache/1/inner/.heki_cache/x", "");
    std::fs::create_dir(p.dir.join("plain")).unwrap();
    let (code, stdout, stderr) = p.heki(&["clean"]);
    assert_eq!((code, stdout.as_str()), (0, ""));
    assert_eq!(
        stderr,
        "Removing cache at: .heki_cache\nRemoving cache at: pkg/.heki_cache\n"
    );
    assert!(!p.dir.join(".heki_cache").exists());
    assert!(!p.dir.join("pkg/.heki_cache").exists());
    assert!(p.dir.join("pkg/mod.py").exists());
    assert!(p.dir.join("plain").is_dir());
}

#[test]
fn a_fix_with_nothing_to_fix_writes_the_pack_a_later_check_takes() {
    let p = project();
    let preview = check(&p.dir, &["--diff"], &[]);
    assert!(!p.dir.join(".heki_cache").exists(), "{preview:?}");
    let fixed = check(&p.dir, &["--fix"], &[]);
    assert_eq!(fixed.0, 1, "{fixed:?}");
    let written = packs(&p.dir.join(".heki_cache"));
    assert_eq!(written.len(), 1, "{fixed:?}");
    // A check that analyzed again would write the pack anew, with the time of now.
    let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1 << 30);
    let pack = std::fs::File::options().write(true).open(&written[0]);
    pack.unwrap().set_modified(old).unwrap();
    let warm = check(&p.dir, &[], &[]);
    let modified = std::fs::metadata(&written[0]).unwrap().modified().unwrap();
    assert_eq!(modified, old, "the check analyzed again: {warm:?}");
    assert_eq!(warm, check(&p.dir, &["--no-cache"], &[]));
    assert_eq!(fixed.1, warm.1);
    assert_eq!(
        fixed.2.strip_prefix("Fixed 0 issue(s) in 0 file(s).\n"),
        Some(warm.2.as_str()),
        "{fixed:?}"
    );
}

/// A run of `heki recommend`: stdout as bytes, since a diff keeps each file's encoding.
#[derive(PartialEq)]
struct Run {
    code: i32,
    stdout: Vec<u8>,
    stderr: String,
}

impl std::fmt::Debug for Run {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let stdout = String::from_utf8_lossy(&self.stdout);
        write!(f, "exit {}\n{stdout}\n{}", self.code, self.stderr)
    }
}

/// `heki recommend <args>` in `dir` with the cache on, and the environment `env`.
fn recommend(dir: &Path, args: &[&str], env: &[(&str, &str)]) -> Run {
    let out = heki_command()
        .arg("recommend")
        .args(args)
        .current_dir(dir)
        .env_remove("HEKI_NO_CACHE")
        .envs(env.iter().copied())
        .output()
        .unwrap();
    Run {
        code: out.status.code().unwrap(),
        stdout: out.stdout,
        stderr: String::from_utf8(out.stderr).unwrap(),
    }
}

/// A project with a report, exact type suggestions, and a file in Latin-1 (PEP 263).
fn advised() -> Project {
    let p = project();
    p.write(
        "pkg/lookup.py",
        "def lookup(table: dict[str, int]) -> int:\n    return table['a']\n\n\ndef run() -> int:\n    return lookup({'a': 1})\n",
    );
    let latin1 = b"# coding: latin-1\n# caf\xe9\ndef first(items: list[int]) -> int:\n    return items[0]\n\n\ndef go() -> int:\n    return first([1])\n";
    std::fs::write(p.dir.join("pkg/legacy.py"), latin1).unwrap();
    p
}

/// Set the time `packs` were written to long ago: a run that analyzes again writes its pack anew.
fn age(packs: &[std::path::PathBuf]) -> std::time::SystemTime {
    let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1 << 30);
    for pack in packs {
        let file = std::fs::File::options().write(true).open(pack).unwrap();
        file.set_modified(old).unwrap();
    }
    old
}

#[test]
fn a_warm_recommend_prints_the_bytes_of_the_cold_one() {
    let p = advised();
    let cache = p.dir.join(".heki_cache");
    let variants: [&[&str]; 5] = [
        &[],
        &["--all"],
        &["--output-format", "json"],
        &["--focus", "types"],
        &["--focus", "types", "--diff"],
    ];
    for config in [None, Some("[lint]\nheuristic = true\n")] {
        if let Some(text) = config {
            p.write("heki.toml", text);
            // A version folder keeps 8 packs.
            std::fs::remove_dir_all(&cache).unwrap();
        }
        for args in variants {
            let before = packs(&cache).len();
            let cold = recommend(&p.dir, args, &[]);
            assert_eq!(cold.code, 0, "{args:?} {cold:?}");
            assert!(!cold.stdout.is_empty(), "{args:?} {cold:?}");
            let written = packs(&cache);
            assert_eq!(
                written.len(),
                before + 1,
                "{args:?}: one pack per option set"
            );
            let old = age(&written);
            let warm = recommend(&p.dir, args, &[]);
            assert_eq!(warm, cold, "{config:?} {args:?}");
            for pack in &written {
                let modified = std::fs::metadata(pack).unwrap().modified().unwrap();
                assert_eq!(
                    modified, old,
                    "{args:?} analyzed again instead of taking {pack:?}"
                );
            }
            assert_eq!(warm, recommend(&p.dir, args, &[("HEKI_NO_CACHE", "true")]));
        }
    }
    let diff = recommend(&p.dir, &["--focus", "types", "--diff"], &[]);
    assert!(diff.stdout.windows(4).any(|w| w == b"caf\xe9"), "{diff:?}");
}

#[test]
fn recommend_analyzes_again_after_a_change_of_what_its_report_reads() {
    let p = advised();
    let both = |args: &[&str]| {
        let cached = recommend(&p.dir, args, &[]);
        assert_eq!(cached, recommend(&p.dir, args, &[]), "{args:?}: warm");
        let fresh = recommend(&p.dir, args, &[("HEKI_NO_CACHE", "true")]);
        assert_eq!(cached, fresh, "{args:?}: the cache kept an older report");
        cached
    };
    // Each change changes the report of `args`, and a run with the cache prints the new one.
    let changes = |what: &str, args: &[&str], change: &dyn Fn()| {
        let before = both(args);
        change();
        assert_ne!(both(args), before, "{what} changes the report");
    };
    let json = ["--output-format", "json"];
    changes("a configuration file", &json, &|| {
        p.write("heki.toml", "");
    });
    changes("a catalog entry of the configuration", &[], &|| {
        p.write(
            "heki.toml",
            "[[ecosystem]]\nsymbol = \"time.sleep\"\nexcluded = true\n",
        );
    });
    p.write("heki.toml", "");
    let before = both(&[]);
    assert_ne!(both(&["--select", "EFF101"]), before, "an option");
    changes("a type checker's configuration", &json, &|| {
        p.write("mypy.ini", "[mypy]\n");
    });
    changes("a Python file the paths leave out", &["pkg"], &|| {
        p.write("other.py", "");
    });
    changes("a saved summary snapshot", &[], &|| {
        let (code, _, err) = p.heki(&["snapshot", "--write"]);
        assert_eq!(code, 0, "{err}");
    });
    changes("a file", &[], &|| {
        p.write(
            "pkg/mod.py",
            "import time\n\n\ndef handler():\n    time.sleep(1)\n",
        );
    });
    p.write("pkg/mod.py", BLOCKS);
    let baseline = ["--baseline", "b.toml"];
    let (code, _, err) = p.heki(&["check", "--update-baseline", "--baseline", "b.toml"]);
    assert_eq!(code, 0, "{err}");
    changes("the baseline's entries", &baseline, &|| {
        p.write("b.toml", &p.read("b.toml").replace("EFF101", "EFF102"));
    });
}

/// What a left-out file imports decides whether a source root keeps every module it resolves, so
/// the key holds the file's contents, not only its name.
#[test]
fn recommend_analyzes_again_after_an_edit_of_a_file_the_paths_leave_out() {
    let p = Project::new("cache_left_out_contents");
    p.write("backend/config/env.py", BLOCKS)
        .write("backend/app.py", "import config.env\n")
        .write("tools.py", "x = 1\n");
    let args = ["backend", "--output-format", "json"];
    let fresh = || recommend(&p.dir, &args, &[("HEKI_NO_CACHE", "true")]);
    let before = recommend(&p.dir, &args, &[]);
    assert_eq!(before, recommend(&p.dir, &args, &[]), "warm");
    assert_eq!(before, fresh());
    assert!(
        String::from_utf8_lossy(&before.stdout).contains("\"backend\""),
        "the source root is suggested: {before:?}"
    );
    p.write("tools.py", "import backend.config.env\n");
    let after = recommend(&p.dir, &args, &[]);
    assert_eq!(
        after,
        fresh(),
        "the cache kept the report of the old tools.py"
    );
    assert_ne!(after, before, "the import changes the advice");
}

#[test]
fn recommend_with_no_cache_reads_and_writes_none() {
    let p = advised();
    let cache = p.dir.join(".heki_cache");
    for (args, env) in [
        (&["--no-cache"][..], &[][..]),
        (&["-n"][..], &[][..]),
        (&[][..], &[("HEKI_NO_CACHE", "true")][..]),
    ] {
        let run = recommend(&p.dir, args, env);
        assert_eq!(run.code, 0, "{run:?}");
        assert!(!cache.exists(), "{args:?} {env:?}");
    }
    let cold = recommend(&p.dir, &[], &[]);
    let written = packs(&cache);
    let old = age(&written);
    assert_eq!(recommend(&p.dir, &["-n"], &[]), cold);
    assert_eq!(packs(&cache), written);
    let modified = std::fs::metadata(&written[0]).unwrap().modified().unwrap();
    assert_eq!(modified, old);
}

#[test]
fn a_damaged_or_foreign_recommend_pack_is_ignored_and_written_again() {
    let p = advised();
    let cold = recommend(&p.dir, &[], &[]);
    let pack = packs(&p.dir.join(".heki_cache")).remove(0);
    let good = std::fs::read(&pack).unwrap();
    // The body is still JSON, of another report: only the checksum tells.
    let at = good.windows(10).position(|w| w == b"],\"stderr\"").unwrap() - 1;
    let mut changed = good.clone();
    changed[at] = if changed[at] == b'1' { b'2' } else { b'1' };
    let mut foreign = good.clone();
    foreign[..9].copy_from_slice(b"OTHERFILE");
    let damaged: [&[u8]; 5] = [
        &[],
        &good[..20],
        &good[..good.len() - 1],
        &changed,
        &foreign,
    ];
    for bytes in damaged {
        std::fs::write(&pack, bytes).unwrap();
        assert_eq!(recommend(&p.dir, &[], &[]), cold);
        assert_eq!(std::fs::read(&pack).unwrap(), good);
    }
}

#[test]
fn check_and_recommend_keep_their_own_packs_in_one_folder() {
    let p = advised();
    let cache = p.dir.join(".heki_cache");
    let checked = check(&p.dir, &[], &[]);
    let advice = recommend(&p.dir, &[], &[]);
    let written = packs(&cache);
    assert_eq!(written.len(), 2, "{written:?}");
    let old = age(&written);
    assert_eq!(check(&p.dir, &[], &[]), checked);
    assert_eq!(recommend(&p.dir, &[], &[]), advice);
    for pack in &written {
        let modified = std::fs::metadata(pack).unwrap().modified().unwrap();
        assert_eq!(modified, old, "{pack:?} was written again");
    }
}
