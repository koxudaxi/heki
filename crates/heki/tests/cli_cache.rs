//! The cache of `heki check` and `heki recommend`: where it is, what turns it off, what a damaged
//! or foreign pack does, how many packs stay, and `heki clean`. That a warm run prints what a cold
//! run does is checked by every end-to-end test through `common::Project::heki`.

mod common;

use common::{Project, heki_command, keep, output, packs, taken};
#[cfg(unix)]
use common::{fifo, from_fifo};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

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

/// The tag heki writes into a cache folder it makes.
const TAG: &str = "Signature: 8a477f597d28d172789f06886806bc55
# This file is a cache directory tag created by heki (cache layout 1).
# For information about cache directory tags, see https://bford.info/cachedir/
";

/// `heki clean <args>` in `dir` with the environment `env`.
fn clean(dir: &Path, args: &[&str], env: &[(&str, &str)]) -> (i32, String, String) {
    let mut command = heki_command();
    command
        .arg("clean")
        .args(args)
        .current_dir(dir)
        .env_remove("HEKI_CACHE_DIR")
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
    assert_eq!(p.read(".heki_cache/CACHEDIR.TAG"), TAG);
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
fn an_edit_of_the_same_size_and_modification_time_invalidates_the_pack() {
    let p = project();
    let path = p.dir.join("pkg/mod.py");
    let before = std::fs::metadata(&path).unwrap().modified().unwrap();
    assert_eq!(check(&p.dir, &[], &[]).0, 1);
    let edited = BLOCKS.replace("time.sleep(1)", "print(123456)");
    assert_eq!(edited.len(), BLOCKS.len());
    p.write("pkg/mod.py", &edited);
    std::fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(before)
        .unwrap();
    let warm = check(&p.dir, &[], &[]);
    assert_eq!(warm.0, 0, "{warm:?}");
    assert_eq!(warm, check(&p.dir, &["--no-cache"], &[]));
}

#[test]
fn syntax_and_decoding_errors_survive_a_hit_and_a_repaired_file_is_checked() {
    let p = project();
    p.write("a.py", "def bad(:\n")
        .write("z.py", "def broken(:\n");
    std::fs::write(p.dir.join("m.py"), [0xff]).unwrap();
    let cold = check(&p.dir, &["--output-format", "sarif"], &[]);
    assert_eq!(cold.0, 1);
    assert_eq!(
        cold.1.matches("\"ruleId\": \"invalid-syntax\"").count(),
        3,
        "{cold:?}"
    );
    assert_eq!(check(&p.dir, &["--output-format", "sarif"], &[]), cold);
    p.write("a.py", BLOCKS).write("m.py", "");
    let args = ["--touched", "a.py", "--output-format", "json"];
    let repaired = check(&p.dir, &args, &[]);
    assert_eq!(repaired.0, 1, "{repaired:?}");
    assert!(repaired.1.contains("EFF101"));
    assert_eq!(check(&p.dir, &args, &[]), repaired);
}

#[cfg(target_os = "linux")]
#[test]
fn a_syntax_error_in_a_file_whose_name_is_not_unicode_is_stored() {
    use std::os::unix::ffi::OsStrExt;
    let p = project();
    let name = std::ffi::OsStr::from_bytes(b"bad\xff.py");
    std::fs::write(p.dir.join(name), "def bad(:\n").unwrap();
    let cold = check(&p.dir, &[], &[]);
    assert_eq!(cold.0, 1, "{cold:?}");
    assert!(cold.1.contains("invalid-syntax"), "{cold:?}");
    assert_eq!(packs(&p.dir.join(".heki_cache")).len(), 1, "{cold:?}");
    assert_eq!(check(&p.dir, &[], &[]), cold);
    assert_eq!(cold, check(&p.dir, &["--no-cache"], &[]));
}

#[test]
fn syntax_and_decoding_errors_of_the_original_path_spellings_are_reported_alike_on_a_hit() {
    let p = project();
    p.write("z/broken.py", "def (:\n").write("a/odd.py", "");
    std::fs::write(p.dir.join("a/odd.py"), [0xff]).unwrap();
    let args = ["./z", "a"];
    let cold = check(&p.dir, &args, &[]);
    assert_eq!(cold.0, 1);
    // Reports in report order, by path.
    assert!(
        cold.1.find("a/odd.py:1:1: invalid-syntax").unwrap()
            < cold.1.find("z/broken.py:1:5: invalid-syntax").unwrap(),
        "{cold:?}"
    );
    assert_eq!(check(&p.dir, &args, &[]), cold);
}

#[test]
fn cached_imports_are_resolved_against_files_outside_the_checked_paths() {
    let p = project();
    p.write("pkg/mod.py", "import later\n")
        .write("other.py", "");
    let args = ["pkg"];
    let cold = check(&p.dir, &args, &[]);
    assert!(!cold.2.contains("later.py"), "{cold:?}");
    p.write("later.py", "");
    let warm = check(&p.dir, &args, &[]);
    assert!(warm.2.contains("later.py"), "{warm:?}");
    assert_eq!(warm, check(&p.dir, &["--no-cache", "pkg"], &[]));
}

/// The packs of the project's cache folder with their bytes: a run that writes one changes it.
fn stored(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    (packs(&root.join(".heki_cache")).into_iter())
        .map(|pack| {
            let bytes = std::fs::read(&pack).unwrap();
            (pack, bytes)
        })
        .collect()
}

/// Every input the analysis reads, changed one at a time: the next run of `heki check` and of
/// `heki recommend` misses the stored result (it writes a pack) and prints what a run without the
/// cache prints. Each change moves the output, so a stale hit would print something else. The
/// run after it takes the stored result, with the same syntax errors and exit code.
#[test]
fn a_change_of_any_analysis_input_misses_the_stored_result() {
    type Change = fn(&Project);
    let p = project();
    let pkg = p.dir.join("pkg");
    let pkg = pkg.to_str().unwrap();
    let steps: [(&str, Change, &[&str], &str); 21] = [
        ("the first run", |_| {}, &[], ""),
        (
            "a source file",
            |p| {
                _ = p.write(
                    "pkg/mod.py",
                    "import time\n\n\nasync def handler():\n    time.sleep(2)\n",
                )
            },
            &[],
            "",
        ),
        (
            "a new file",
            |p| _ = p.write("pkg/extra.py", BLOCKS),
            &[],
            "",
        ),
        (
            "a deleted file",
            |p| std::fs::remove_file(p.dir.join("pkg/extra.py")).unwrap(),
            &[],
            "",
        ),
        (
            "a file that does not decode",
            |p| std::fs::write(p.dir.join("pkg/bad.py"), [0xff]).unwrap(),
            &[],
            "",
        ),
        (
            "a syntax error",
            |p| _ = p.write("pkg/bad.py", "def (:\n"),
            &[],
            "",
        ),
        (
            "an ignore file",
            |p| _ = p.write(".hekiignore", "bad.py\n"),
            &[],
            "",
        ),
        (
            "the configuration",
            |p| {
                _ = p.write(
                    "pyproject.toml",
                    "[tool.heki.lint]\nignore = [\"EFF101\"]\n",
                )
            },
            &[],
            "",
        ),
        (
            "requires-python",
            |p| {
                _ = p.write(
                    "pyproject.toml",
                    "[project]\nname = \"cache\"\nrequires-python = \">=3.13\"\n",
                )
            },
            &[],
            "",
        ),
        (
            "the declared distributions",
            |p| {
                _ = p.write("pyproject.toml", "[project]\nname = \"cache\"\nrequires-python = \">=3.13\"\ndependencies = [\"pytest-asyncio\"]\n")
            },
            &[],
            "",
        ),
        (
            "pytest's test files",
            |p| {
                _ = p.write(
                    "pytest.ini",
                    "[pytest]\npython_files = mod.py\ntestpaths = suite\n",
                )
            },
            &[],
            "",
        ),
        (
            "a directory the testpaths of pytest name",
            |p| std::fs::create_dir(p.dir.join("suite")).unwrap(),
            &[],
            "",
        ),
        (
            "a pytest plugin",
            |p| _ = p.write("pytest.ini", "[pytest]\naddopts = -p custom_plugin\n"),
            &[],
            "",
        ),
        (
            "the Python version of the command line",
            |_| {},
            &["--target-version", "py311"],
            "",
        ),
        (
            "the rule selection of the command line",
            |_| {},
            &["--select", "EFF"],
            "",
        ),
        (
            "MUT103 selected without a snapshot",
            |_| {},
            &["--select", "MUT103"],
            "",
        ),
        (
            "a summary snapshot",
            |p| assert_eq!(p.heki(&["snapshot", "--write"]).0, 0),
            &["--select", "MUT103"],
            "",
        ),
        ("PATHS", |_| {}, &["pkg"], ""),
        (
            "the source roots",
            |p| _ = p.write("src/other/__init__.py", ""),
            &["pkg"],
            "",
        ),
        ("an absolute path", |_| {}, &[], "abs"),
        ("the working directory", |_| {}, &[], "pkg"),
    ];
    for (input, change, args, place) in steps {
        change(&p);
        let (dir, args): (PathBuf, Vec<&str>) = match place {
            "abs" => (p.dir.clone(), vec![pkg]),
            "pkg" => (p.dir.join("pkg"), vec![pkg]),
            _ => (p.dir.clone(), args.to_vec()),
        };
        let before = stored(&p.dir);
        let warm = check(&dir, &args, &[]);
        assert_ne!(
            stored(&p.dir),
            before,
            "{input}: the stored result answered"
        );
        let cold = check(&dir, &[args.as_slice(), &["--no-cache"]].concat(), &[]);
        assert_eq!(warm, cold, "{input}");
        let before = stored(&p.dir);
        let advised = recommend(&dir, &args, &[]);
        let written = stored(&p.dir);
        assert_ne!(
            written, before,
            "{input}: recommend's stored report answered"
        );
        assert_eq!(
            recommend(&dir, &args, &[]),
            advised,
            "{input}: recommend, warm"
        );
        assert_eq!(stored(&p.dir), written, "{input}: recommend analyzed again");
        let fresh = recommend(&dir, &args, &[("HEKI_NO_CACHE", "true")]);
        assert_eq!(advised, fresh, "{input}: recommend");
    }
}

#[test]
fn fix_and_diff_use_the_disk_result_and_never_cache_unwritten_edits() {
    let p = Project::new("cache_fix");
    let original = "def build(items):\n    result = []\n    for item in items:\n        result = result + [item]\n    return result\n";
    p.write("build.py", original);
    let run = |args: &[&str]| {
        check(
            &p.dir,
            &[&["--extend-select", "OPT101"][..], args].concat(),
            &[],
        )
    };
    let cold = run(&[]);
    assert!(cold.1.contains("OPT101"), "{cold:?}");
    let diff = run(&["--diff"]);
    assert_eq!(diff.0, 1, "{diff:?}");
    assert_eq!(p.read("build.py"), original);
    assert_eq!(run(&[]), cold);
    let fixed = run(&["--fix"]);
    assert_eq!(fixed.0, 0, "{fixed:?}");
    assert!(p.read("build.py").contains("result.append(item)"));
    let again = run(&["--fix"]);
    assert!(again.2.contains("Fixed 0 issue(s)"), "{again:?}");
    assert_eq!(again, run(&["--fix", "--no-cache"]));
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
    let entry = named(&pack).remove(0);
    for file in [pack, entry] {
        let good = std::fs::read(&file).unwrap();
        // The body is still JSON, of another report or key: only the checksum tells.
        let mut changed = good.clone();
        let at = (good.windows(6).position(|w| w == b"EFF101")).map_or(good.len() - 3, |at| at + 5);
        changed[at] ^= 1;
        let mut foreign = good.clone();
        foreign[..9].copy_from_slice(b"OTHERFILE");
        let mut other_version = good.clone();
        other_version[9] ^= 1;
        let damaged: [&[u8]; 6] = [
            &[],
            &good[..20],
            &good[..good.len() - 1],
            &changed,
            &foreign,
            &other_version,
        ];
        for bytes in damaged {
            std::fs::write(&file, bytes).unwrap();
            assert_eq!(check(&p.dir, &[], &[]), cold);
            assert_eq!(std::fs::read(&file).unwrap(), good, "{}", file.display());
        }
    }
}

/// The entries the pack at `pack` names, the result first, and the entry of the state its
/// analysis left.
fn named(pack: &Path) -> Vec<PathBuf> {
    let manifest = manifest(pack);
    let names = manifest["entries"].as_array().unwrap().iter();
    let folder = pack.parent().unwrap().join("entries");
    (names.map(|name| name.as_str().unwrap()))
        .map(|name| folder.join(&name[..2]).join(name))
        .collect()
}

/// The body of the pack at `pack`, after its header.
fn manifest(pack: &Path) -> serde_json::Value {
    let bytes = std::fs::read(pack).unwrap();
    serde_json::from_slice(&bytes[b"HEKICACHE".len() + 4 + 1 + 8 + 32..]).unwrap()
}

/// A run that analyzes keeps, besides its result, an entry for each file it indexed, one for
/// the indexes its declarations derive, and the state of its analysis naming them, before the
/// pack names them all.
#[test]
fn a_run_keeps_an_entry_per_file_and_the_state_naming_them() {
    let p = project();
    p.write("pkg/broken.py", "def f(:\n");
    let cold = check(&p.dir, &[], &[]);
    let pack = packs(&p.dir.join(".heki_cache")).remove(0);
    let kept = named(&pack);
    let state = manifest(&pack)["state"].as_str().unwrap().to_owned();
    assert_eq!(kept[1].file_name().unwrap(), state.as_str());
    // The result, the state, the three files of the index (the broken one too), and the
    // indexes the declarations derive.
    assert_eq!(kept.len(), 6, "{kept:?}");
    for entry in &kept {
        assert!(entry.is_file(), "{}", entry.display());
    }
    assert_eq!(check(&p.dir, &["--no-cache"], &[]), cold);
}

/// What the kept analysis of a file records it read of the declarations does not depend on which
/// file's analysis looked up a class's bases first. On one thread the files are analyzed in path
/// order: `pick` joins an instance of `Kind` it does not make, whose bases `pkg/a_maker.py`
/// looks up before `pkg/m_user.py` is analyzed and `pkg/z_maker.py` after it. The entry kept for
/// `pkg/m_user.py` is the same either way.
#[test]
fn the_kept_analysis_of_a_file_does_not_depend_on_the_order_files_are_analyzed_in() {
    let joins = |name: &str| {
        format!(
            "from pkg.kinds import Kind, Other\n\n\ndef {name}(flag: bool, k: Kind) -> object:\n    \
             other = Other()\n    if flag:\n        x = k\n    else:\n        x = other\n    return x\n"
        )
    };
    let p = Project::new("cache_analysis_order");
    p.write("pkg/__init__.py", "")
        .write("pkg/base.py", "class Base:\n    pass\n")
        .write(
            "pkg/kinds.py",
            "from pkg.base import Base\n\n\nclass Kind(Base):\n    pass\n\n\nclass Other:\n    pass\n",
        )
        .write("pkg/m_user.py", &joins("pick"))
        .write("pkg/a_maker.py", &joins("choose"));
    let kept = |folder: &str| {
        let cache = p.dir.join(folder);
        let env = [
            ("HEKI_CACHE_DIR", cache.to_str().unwrap()),
            ("RAYON_NUM_THREADS", "1"),
        ];
        let run = check(&p.dir, &[], &env);
        assert_eq!(run.0, 0, "{run:?}");
        // The state of the analysis names every file, and whether its compressed text spells a
        // name out depends on the digests around it.
        let state = manifest(&packs(&cache).remove(0))["state"].clone();
        (entries(&cache).into_iter())
            .filter(|entry| entry.file_name().unwrap() != state.as_str().unwrap())
            .map(|entry| std::fs::read(entry).unwrap())
            .filter(|bytes| bytes.windows(9).any(|w| w == b"m_user.py"))
            .collect::<Vec<_>>()
    };
    let first = kept("first");
    let found: Vec<_> = first.iter().map(|b| b.escape_ascii().to_string()).collect();
    assert_eq!(found.len(), 1, "{found:#?}");
    std::fs::rename(p.dir.join("pkg/a_maker.py"), p.dir.join("pkg/z_maker.py")).unwrap();
    let last = kept("last");
    assert!(first == last, "the entries of pkg/m_user.py differ");
}

/// The entries of the version folders of `cache`.
fn entries(cache: &Path) -> Vec<PathBuf> {
    let dir = |path: &Path| -> Vec<PathBuf> {
        (std::fs::read_dir(path).into_iter().flatten().flatten())
            .map(|entry| entry.path())
            .collect()
    };
    (dir(cache).iter())
        .flat_map(|version| dir(&version.join("entries")))
        .flat_map(|shard| dir(&shard))
        .collect()
}

/// A run with the cache prints what a run without it does after the baseline changes: the
/// baseline is part of the key, so the run analyzes again and writes a pack of its own.
#[test]
fn a_change_of_the_baseline_misses_the_stored_result() {
    let p = project();
    p.write("heki.toml", "baseline = \"base.toml\"\n");
    let no_cache = |p: &Project| check(&p.dir, &["--no-cache"], &[]);
    p.write("base.toml", "");
    assert_eq!(check(&p.dir, &[], &[]), no_cache(&p));
    // A Ratchet baseline only shrinks: the empty one is not updated, and the run fails.
    let refused = check(&p.dir, &["--update-baseline"], &[]);
    assert_eq!(refused.0, 1, "{refused:?}");
    assert!(refused.2.contains("not updated"), "{refused:?}");
    std::fs::remove_file(p.dir.join("base.toml")).unwrap();
    let recorded = check(&p.dir, &["--update-baseline"], &[]);
    assert_eq!(recorded.0, 0, "{recorded:?}");
    let recorded = p.read("base.toml");
    assert!(!recorded.is_empty());
    let before = packs(&p.dir.join(".heki_cache")).len();
    assert_eq!(check(&p.dir, &[], &[]), no_cache(&p));
    assert_eq!(packs(&p.dir.join(".heki_cache")).len(), before + 1);
    p.write("base.toml", "");
    assert_eq!(check(&p.dir, &[], &[]), no_cache(&p));
    // A baseline given as a FIFO or a pipe gives its bytes only to the first read: a run reads it
    // once, and compares with and keys on those bytes.
    #[cfg(unix)]
    {
        let fifo = fifo(&p.dir.join("base.fifo"));
        let checked = from_fifo(
            &p.dir,
            &["check", "--baseline", "base.fifo"],
            &fifo,
            &recorded,
        );
        assert_eq!(checked.0, 0, "{checked:?}");
        assert!(!checked.1.contains("EFF101"), "{checked:?}");
        let advised = from_fifo(
            &p.dir,
            &["recommend", "--baseline", "base.fifo"],
            &fifo,
            &recorded,
        );
        assert_eq!(advised.0, 0, "{advised:?}");
    }
}

/// Runs writing the same cache at once leave whole files: every pack and entry reads, and the
/// next run prints what a run without the cache does.
#[test]
fn runs_writing_one_cache_at_once_leave_files_that_read() {
    let p = project();
    p.write("pkg/other.py", BLOCKS);
    let spawn = |args: &[&str]| {
        let mut command = heki_command();
        command
            .arg("check")
            .args(args)
            .current_dir(&p.dir)
            .env_remove("HEKI_NO_CACHE")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        command.spawn().unwrap()
    };
    let runs: Vec<_> = (0..4)
        .map(|i| {
            spawn(if i % 2 == 0 {
                &[]
            } else {
                &["--select", "EFF101"]
            })
        })
        .collect();
    for mut run in runs {
        run.wait().unwrap();
    }
    let cache = p.dir.join(".heki_cache");
    assert!(!packs(&cache).is_empty() && !entries(&cache).is_empty());
    for file in packs(&cache).into_iter().chain(entries(&cache)) {
        let bytes = std::fs::read(&file).unwrap();
        assert!(bytes.starts_with(b"HEKICACHE"), "{}", file.display());
        // Only the owner reads what the checked files said, whatever the umask.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&file).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "{}", file.display());
        }
    }
    for args in [&[][..], &["--select", "EFF101"]] {
        let no_cache: Vec<&str> = args.iter().copied().chain(["--no-cache"]).collect();
        assert_eq!(check(&p.dir, args, &[]), check(&p.dir, &no_cache, &[]));
    }
}

/// `(exit code, stdout, stderr)` of a run with the cache that names the way it took
/// (`HEKI_CACHE_TRACE`), without that line, and the way.
fn traced(dir: &Path, args: &[&str]) -> ((i32, String, String), String) {
    let (code, out, err) = check(dir, args, &[("HEKI_CACHE_TRACE", "1")]);
    let (way, err): (Vec<&str>, Vec<&str>) =
        (err.split_inclusive('\n')).partition(|l| l.starts_with("heki cache: "));
    let way = way.concat().trim_end().to_owned();
    ((code, out, err.concat()), way)
}

/// A file heki does not read the encoding of may patch `builtins`, and one whose bytes are no
/// text cannot run. A run from the kept analysis tells them apart, also where the file was unread
/// before and is unread now, and where only another file changed.
#[test]
fn a_kept_run_knows_whether_an_unread_file_may_patch_builtins() {
    let p = project();
    p.write("pkg/build.py", "def build(items):\n    xs = list()\n    for item in items:\n        xs = xs + [item]\n    return xs\n");
    let other = p.dir.join("pkg/other.py");
    let legacy: &[u8] = b"# coding: cp1252\nx = 1\n";
    let args = ["--select", "OPT101"];
    std::fs::write(&other, legacy).unwrap();
    assert!(!check(&p.dir, &args, &[]).1.contains("OPT101"));
    for (bytes, module, reported) in [
        (legacy, "x = 1\n", false),
        (b"x = '\xff'\n", "x = 1\n", true),
        (b"x = '\xff'\n", "x = 2\n", true),
        (legacy, "x = 2\n", false),
    ] {
        std::fs::write(&other, bytes).unwrap();
        p.write("pkg/mod.py", module);
        let (found, way) = traced(&p.dir, &args);
        assert!(way.starts_with("heki cache: warm ("), "{way}");
        assert_eq!(found.1.contains("OPT101"), reported, "{found:?}");
        assert_eq!(
            found,
            check(&p.dir, &["--select", "OPT101", "--no-cache"], &[])
        );
    }
}

/// The module layout is part of the key: a run after a switch of it (an `__init__.py` at the
/// project root renames every module under it) restores nothing of a run before, and prints what
/// a run with no cache prints.
#[test]
fn a_switch_of_the_module_layout_misses_the_kept_analysis() {
    let p = project();
    assert_eq!(check(&p.dir, &[], &[]).0, 1);
    p.write("__init__.py", "");
    let (warm, way) = traced(&p.dir, &[]);
    assert_eq!(way, "heki cache: cold (no run with these settings)");
    assert_eq!(warm, check(&p.dir, &["--no-cache"], &[]));
}

/// A run whose files changed since a run of its settings restores that run's analysis. A
/// damaged manifest, state, or entry, an entry of another format version, or a cache an older
/// format version wrote reads as missing, and so does the manifest of another run in the place
/// of this run's: the run analyzes the whole project, prints what a run with no cache prints,
/// and writes what it keeps again, which the next run restores.
#[test]
fn a_damaged_kept_analysis_reads_as_missing_and_is_written_again() {
    let edited = "import time\n\n\ndef handler():\n    time.sleep(1)\n";
    let damages = [
        "manifest",
        "state",
        "entry",
        "decls",
        "version",
        "older format",
        "another run",
    ];
    for damage in damages {
        let p = project();
        p.write("pkg/other.py", BLOCKS);
        check(&p.dir, &[], &[]);
        let pack = packs(&p.dir.join(".heki_cache")).remove(0);
        if damage == "older format" {
            // The version folder of the cache, numbered as the format before.
            let folder = pack.parent().unwrap().to_path_buf();
            let version: u32 = (folder.file_name().unwrap().to_str().unwrap().parse()).unwrap();
            std::fs::rename(&folder, folder.with_file_name((version - 1).to_string())).unwrap();
        } else if damage == "another run" {
            check(&p.dir, &["--select", "EFF"], &[]);
            let other = (packs(&p.dir.join(".heki_cache")).into_iter())
                .find(|other| *other != pack)
                .unwrap();
            std::fs::copy(other, &pack).unwrap();
        } else {
            let kept = named(&pack);
            let (file, at) = match damage {
                "manifest" => (pack, None),
                "state" => (kept[1].clone(), None),
                "entry" => (kept[2].clone(), None),
                "decls" => (kept.last().unwrap().clone(), None),
                _ => (kept[3].clone(), Some(b"HEKICACHE".len())),
            };
            let mut bytes = std::fs::read(&file).unwrap();
            let at = at.unwrap_or(bytes.len() - 1);
            bytes[at] ^= 1;
            std::fs::write(&file, &bytes).unwrap();
        }
        p.write("pkg/mod.py", edited);
        let (found, way) = traced(&p.dir, &[]);
        assert!(way.starts_with("heki cache: cold ("), "{damage}: {way}");
        assert_eq!(found, check(&p.dir, &["--no-cache"], &[]), "{damage}");
        p.write("pkg/mod.py", BLOCKS);
        let (found, way) = traced(&p.dir, &[]);
        assert!(way.starts_with("heki cache: warm ("), "{damage}: {way}");
        assert_eq!(found, check(&p.dir, &["--no-cache"], &[]), "{damage}");
    }
}

/// Two runs restoring and writing one cache at once, one of them over a copy of the project
/// whose file changed otherwise: each restores its run's analysis and prints what a run with no
/// cache prints, every file of the cache reads whole, and the next runs over either tree print
/// what runs with no cache print.
#[test]
fn runs_restoring_one_cache_at_once_leave_files_that_read() {
    let p = project();
    p.write("pkg/other.py", BLOCKS);
    let copy = Project::new("cache_copy");
    copy.write("pkg/__init__.py", "")
        .write("pkg/mod.py", BLOCKS)
        .write("pkg/other.py", BLOCKS);
    let cache = p.dir.join("shared_cache");
    let cache_dir = cache.to_str().unwrap().to_owned();
    let args = ["--cache-dir", cache_dir.as_str()];
    for dir in [&p.dir, &copy.dir] {
        check(dir, &args, &[]);
    }
    p.write(
        "pkg/mod.py",
        "import time\n\n\ndef handler():\n    time.sleep(1)\n",
    );
    copy.write("pkg/other.py", "def handler():\n    return 1\n");
    let spawn = |dir: &Path| {
        let mut command = heki_command();
        command
            .arg("check")
            .args(args)
            .current_dir(dir)
            .env_remove("HEKI_NO_CACHE")
            .env("HEKI_CACHE_TRACE", "1")
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        command.spawn().unwrap()
    };
    let runs = [spawn(&p.dir), spawn(&copy.dir)];
    let outputs = runs.map(|run| run.wait_with_output().unwrap());
    for (dir, out) in [&p.dir, &copy.dir].into_iter().zip(outputs) {
        let err = String::from_utf8(out.stderr).unwrap();
        let (way, err): (Vec<&str>, Vec<&str>) =
            (err.split_inclusive('\n')).partition(|l| l.starts_with("heki cache: "));
        let way = way.concat();
        assert!(way.starts_with("heki cache: warm ("), "{way}");
        let stdout = String::from_utf8(out.stdout).unwrap();
        let found = (out.status.code().unwrap(), stdout, err.concat());
        assert_eq!(found, check(dir, &["--no-cache"], &[]), "{way}");
    }
    for file in packs(&cache).into_iter().chain(entries(&cache)) {
        let bytes = std::fs::read(&file).unwrap();
        let header = b"HEKICACHE".len() + 4 + 1;
        let len = u64::from_le_bytes(bytes[header..header + 8].try_into().unwrap());
        assert_eq!(
            bytes.len() as u64,
            header as u64 + 8 + 32 + len,
            "{}",
            file.display()
        );
    }
    for dir in [&p.dir, &copy.dir] {
        let no_cache = check(dir, &["--no-cache"], &[]);
        let (found, way) = traced(dir, &args);
        assert_eq!(found, no_cache, "{way}");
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
    let mut left: Vec<_> = std::fs::read_dir(folder)
        .unwrap()
        .flatten()
        .map(|e| e.file_name())
        .collect();
    left.sort();
    let mut kept = vec![pack.file_name().unwrap().to_owned(), "entries".into()];
    kept.sort();
    assert_eq!(left, kept, "no file left aside");
    let entries = entries(&p.dir.join(".heki_cache"));
    assert!(
        entries
            .iter()
            .all(|e| e.file_name().unwrap().len() == 64 && e.extension().is_none()),
        "no entry left aside: {entries:?}"
    );
    p.write("file", "");
    let under_a_file = check(&p.dir, &["--cache-dir", "file/cache"], &[]);
    assert_eq!((under_a_file.0, &under_a_file.1), (cold.0, &cold.1));
    assert!(
        under_a_file.2.contains("could not write its cache"),
        "{under_a_file:?}"
    );
}

#[cfg(unix)]
#[test]
fn a_read_only_cache_preserves_the_report_and_can_be_cleaned_after_repair() {
    use std::os::unix::fs::PermissionsExt;

    let p = project();
    let cold = check(&p.dir, &[], &[]);
    let pack = packs(&p.dir.join(".heki_cache")).remove(0);
    let folder = pack.parent().unwrap();
    // A pack of another key: the run misses and cannot write its own.
    std::fs::rename(&pack, folder.join(format!("{}.pack", "0".repeat(64)))).unwrap();
    let permissions = std::fs::metadata(folder).unwrap().permissions();
    std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o555)).unwrap();
    if std::fs::write(folder.join("probe"), "").is_ok() {
        // A privileged process can write through these permissions.
        std::fs::set_permissions(folder, permissions).unwrap();
        return;
    }

    let blocked = check(&p.dir, &[], &[]);
    let (code, _, error) = p.heki(&["clean"]);
    std::fs::set_permissions(folder, permissions).unwrap();
    assert_eq!((blocked.0, &blocked.1), (cold.0, &cold.1));
    assert!(
        blocked.2.contains("could not write its cache"),
        "{blocked:?}"
    );
    assert_eq!(code, 2, "{error}");
    assert_eq!(packs(&p.dir.join(".heki_cache")).len(), 1);
    assert_eq!(p.heki(&["clean"]).0, 0);
    assert!(!p.dir.join(".heki_cache").exists());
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
fn clean_removes_the_project_s_cache_and_no_folder_found_by_its_name() {
    let p = project();
    p.write("asset/.heki_cache/notes.txt", "mine")
        .write("pkg/.heki_cache/CACHEDIR.TAG", TAG);
    check(&p.dir, &[], &[]);
    // From a subdirectory the folder is the project's, as for `heki check`.
    let (code, stdout, stderr) = clean(&p.dir.join("pkg"), &[], &[]);
    assert_eq!((code, stdout.as_str()), (0, ""));
    let shown = stderr.strip_prefix("Removing cache at: ");
    assert!(shown.is_some_and(|s| s.ends_with("/.heki_cache\n") && s.lines().count() == 1));
    assert!(!p.dir.join(".heki_cache").exists());
    assert_eq!(p.read("asset/.heki_cache/notes.txt"), "mine");
    assert_eq!(p.read("pkg/.heki_cache/CACHEDIR.TAG"), TAG);
    assert_eq!(clean(&p.dir, &[], &[]), (0, String::new(), String::new()));
}

#[test]
fn clean_removes_the_configured_cache_dir() {
    let p = project();
    p.write("heki.toml", "cache-dir = \".cache/heki\"\n")
        .write(".cache/other.txt", "mine")
        .write(".heki_cache/notes.txt", "mine");
    check(&p.dir, &[], &[]);
    assert_eq!(p.read(".cache/heki/CACHEDIR.TAG"), TAG);
    assert_eq!(packs(&p.dir.join(".cache/heki")).len(), 1);
    let (code, _, stderr) = clean(&p.dir, &[], &[]);
    assert_eq!(
        (code, stderr.as_str()),
        (0, "Removing cache at: .cache/heki\n")
    );
    assert!(!p.dir.join(".cache/heki").exists());
    assert_eq!(p.read(".cache/other.txt"), "mine");
    assert_eq!(p.read(".heki_cache/notes.txt"), "mine");

    // `--config` names the configuration whose `cache-dir` is the folder.
    p.write("alt.toml", "cache-dir = \"alt-cache\"\n");
    check(&p.dir, &["--config", "alt.toml"], &[]);
    assert_eq!(packs(&p.dir.join("alt-cache")).len(), 1);
    assert_eq!(clean(&p.dir, &[], &[]).0, 0);
    assert!(p.dir.join("alt-cache").is_dir());
    let (code, _, stderr) = clean(&p.dir, &["--config", "alt.toml"], &[]);
    assert_eq!(
        (code, stderr.as_str()),
        (0, "Removing cache at: alt-cache\n")
    );
    assert!(!p.dir.join("alt-cache").exists());
}

#[test]
fn clean_removes_a_cache_dir_outside_the_project() {
    let p = project();
    let outside = Project::new("cache-outside");
    let cache = outside.dir.join("cache");
    let named = cache.to_str().unwrap();
    check(&p.dir, &[], &[("HEKI_CACHE_DIR", named)]);
    assert_eq!(packs(&cache).len(), 1);
    assert_eq!(clean(&p.dir, &[], &[("HEKI_CACHE_DIR", named)]).0, 0);
    assert!(!cache.exists());
    assert!(outside.dir.join("pyproject.toml").is_file());

    // The command line names the folder before the configuration does.
    p.write("heki.toml", "cache-dir = \"in-project\"\n");
    check(&p.dir, &["--cache-dir", named], &[]);
    assert_eq!(packs(&cache).len(), 1);
    assert_eq!(clean(&p.dir, &["--cache-dir", named], &[]).0, 0);
    assert!(!cache.exists());
}

#[test]
fn clean_keeps_what_heki_did_not_write_in_its_cache() {
    let p = project();
    check(&p.dir, &[], &[]);
    let pack = packs(&p.dir.join(".heki_cache")).remove(0);
    let folder = pack.parent().unwrap();
    let aside = pack.with_extension("pack.4242.tmp");
    std::fs::write(&aside, "").unwrap();
    p.write(".heki_cache/notes.txt", "mine")
        .write(".heki_cache/0/mine.pack", "mine")
        .write(".heki_cache/old/x.pack", "mine");
    std::fs::write(folder.join("mine.txt"), "mine").unwrap();
    let (code, _, stderr) = clean(&p.dir, &[], &[]);
    assert_eq!(code, 0, "{stderr}");
    let version = folder.file_name().unwrap().to_str().unwrap();
    assert_eq!(
        stderr,
        format!(
            "Removing cache at: .heki_cache\n\
             Kept .heki_cache/0/mine.pack: heki did not write it\n\
             Kept .heki_cache/{version}/mine.txt: heki did not write it\n\
             Kept .heki_cache/notes.txt: heki did not write it\n\
             Kept .heki_cache/old: heki did not write it\n"
        )
    );
    assert!(!pack.exists() && !aside.exists());
    assert_eq!(p.read(".heki_cache/notes.txt"), "mine");
    // `--color always`: the paths in bold, the reason a file is kept dimmed; the text is the
    // plain one.
    check(&p.dir, &[], &[]);
    let (code, _, colored) = clean(&p.dir, &["--color", "always"], &[]);
    assert_eq!(code, 0, "{colored}");
    let (bold, dim, reset) = (common::esc::BOLD, common::esc::DIM, common::esc::RESET);
    assert!(
        colored.starts_with(&format!(
            "Removing cache at: {bold}.heki_cache{reset}\nKept {bold}.heki_cache/0/mine.pack{reset}{dim}: heki did not write it{reset}\n"
        )),
        "{colored}"
    );
    assert_eq!(common::uncolored(&colored), stderr);
    assert_eq!(p.read(".heki_cache/old/x.pack"), "mine");
    // The markers stay with them, and the folder is still heki's cache.
    assert_eq!(p.read(".heki_cache/CACHEDIR.TAG"), TAG);
    check(&p.dir, &[], &[]);
    let written = packs(&p.dir.join(".heki_cache"));
    assert_eq!(
        written
            .iter()
            .filter(|w| w.parent() == Some(folder))
            .count(),
        1
    );
    // A `.gitignore` the user changed is theirs.
    p.write(".heki_cache/.gitignore", "*\n!notes.txt\n");
    for mine in ["notes.txt", "0/mine.pack", "old/x.pack"] {
        std::fs::remove_file(p.dir.join(".heki_cache").join(mine)).unwrap();
    }
    std::fs::remove_file(folder.join("mine.txt")).unwrap();
    let (code, _, stderr) = clean(&p.dir, &[], &[]);
    assert_eq!(
        (code, stderr.as_str()),
        (
            0,
            "Removing cache at: .heki_cache\n\
             Kept .heki_cache/.gitignore: heki did not write it\n\
             Kept .heki_cache/old: heki did not write it\n"
        )
    );
    // An emptied version folder goes with the packs.
    assert!(!p.dir.join(".heki_cache/0").exists());
    assert!(!folder.exists());
}

#[test]
fn clean_leaves_a_folder_heki_did_not_make() {
    let p = project();
    p.write("heki.toml", "cache-dir = \"build\"\n")
        .write("build/out.txt", "mine");
    check(&p.dir, &[], &[]);
    assert_eq!(packs(&p.dir.join("build")).len(), 1);
    assert!(!p.dir.join("build/CACHEDIR.TAG").exists());
    let before = stored(&p.dir.join("build"));
    let (code, stdout, stderr) = clean(&p.dir, &[], &[]);
    assert_eq!((code, stdout.as_str()), (0, ""));
    assert_eq!(
        stderr,
        "Not removing build: heki did not make this folder (it has no CACHEDIR.TAG of heki)\n"
    );
    assert_eq!(stored(&p.dir.join("build")), before);

    // Another tool's cache: the bare signature with a `.gitignore` that does not name heki.
    p.write("heki.toml", "cache-dir = \".other_cache\"\n")
        .write(
            ".other_cache/CACHEDIR.TAG",
            "Signature: 8a477f597d28d172789f06886806bc55",
        )
        .write(
            ".other_cache/.gitignore",
            "# Automatically created by ruff.\n*\n",
        )
        .write(&format!(".other_cache/1/{}.pack", "a".repeat(64)), "theirs");
    let (code, _, stderr) = clean(&p.dir, &[], &[]);
    assert_eq!(code, 0);
    assert!(stderr.starts_with("Not removing .other_cache:"), "{stderr}");
    assert!(
        p.dir
            .join(format!(".other_cache/1/{}.pack", "a".repeat(64)))
            .is_file()
    );
}

#[cfg(unix)]
#[test]
fn clean_follows_a_link_to_a_cache_and_keeps_the_link() {
    let p = project();
    p.write("heki.toml", "cache-dir = \"build\"\n");
    check(&p.dir, &[], &[]);
    let moved = p.dir.join("elsewhere");
    std::fs::rename(p.dir.join("build"), &moved).unwrap();
    std::os::unix::fs::symlink(&moved, p.dir.join("build")).unwrap();
    assert_eq!(packs(&moved).len(), 1);
    let (code, _, stderr) = clean(&p.dir, &[], &[]);
    assert_eq!(code, 0, "{stderr}");
    assert!(stderr.contains("elsewhere"), "{stderr}");
    assert!(stderr.contains("(linked from build)"), "{stderr}");
    assert!(p.dir.join("build").is_symlink());
    assert!(!moved.exists());

    // A link to a folder without the marker is left, as the folder itself is.
    let theirs = p.dir.join("theirs");
    std::fs::create_dir(&theirs).unwrap();
    std::fs::write(theirs.join("out.txt"), "mine").unwrap();
    std::fs::remove_file(p.dir.join("build")).unwrap();
    std::os::unix::fs::symlink(&theirs, p.dir.join("build")).unwrap();
    let (code, _, stderr) = clean(&p.dir, &[], &[]);
    assert_eq!(code, 0);
    assert!(stderr.starts_with("Not removing "), "{stderr}");
    assert!(p.dir.join("build").is_symlink());
    assert_eq!(p.read("theirs/out.txt"), "mine");
}

#[test]
fn clean_removes_a_cache_made_before_the_tag_named_heki() {
    let p = project();
    let pack = format!(".heki_cache/1/{}.pack", "b".repeat(64));
    p.write(
        ".heki_cache/CACHEDIR.TAG",
        "Signature: 8a477f597d28d172789f06886806bc55",
    )
    .write(
        ".heki_cache/.gitignore",
        "# Automatically created by heki.\n*\n",
    )
    .write(&pack, "HEKICACHE");
    let (code, _, stderr) = clean(&p.dir, &[], &[]);
    assert_eq!(
        (code, stderr.as_str()),
        (0, "Removing cache at: .heki_cache\n")
    );
    assert!(!p.dir.join(".heki_cache").exists());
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
    let kept = keep(&written);
    let warm = check(&p.dir, &[], &[]);
    assert!(taken(&kept[0]), "the check analyzed again: {warm:?}");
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
            let kept = keep(&written);
            let warm = recommend(&p.dir, args, &[]);
            assert_eq!(warm, cold, "{config:?} {args:?}");
            for kept in &kept {
                assert!(
                    taken(kept),
                    "{args:?} analyzed again instead of taking {:?}",
                    kept.0
                );
            }
            assert_eq!(warm, recommend(&p.dir, args, &[("HEKI_NO_CACHE", "true")]));
        }
    }
    let diff = recommend(&p.dir, &["--focus", "types", "--diff"], &[]);
    assert!(diff.stdout.windows(4).any(|w| w == b"caf\xe9"), "{diff:?}");
    // A module reading the environment next to one reading none: the report proposes a wall
    // against environment reads, which a warm run prints as the cold one did.
    p.write(
        "pkg/settings.py",
        "import os\n\n\ndef home() -> str | None:\n    return os.getenv(\"HOME\")\n",
    )
    .write(
        "pkg/calc.py",
        "def one() -> int:\n    return 1\n\n\ndef two() -> int:\n    return 2\n\n\n\
         def three() -> int:\n    return 3\n",
    );
    std::fs::remove_dir_all(&cache).unwrap();
    let json = ["--output-format", "json"];
    let cold = recommend(&p.dir, &json, &[]);
    assert!(
        String::from_utf8_lossy(&cold.stdout).contains("pkg.calc without environment reads"),
        "{cold:?}"
    );
    assert_eq!(recommend(&p.dir, &json, &[]), cold);
    assert_eq!(recommend(&p.dir, &json, &[("HEKI_NO_CACHE", "true")]), cold);
    // A class changed by a method only a function of its module calls, read in another module:
    // the report proposes who may call the method, which a warm run prints as the cold one did.
    p.write(
        "pkg/ledger.py",
        "class Ledger:\n    def __init__(self) -> None:\n        self.items: list[int] = []\n\n    \
         def add(self, x: int) -> None:\n        self.items.append(x)\n\n\n\
         def post(ledger: Ledger) -> None:\n    ledger.add(1)\n",
    )
    .write(
        "pkg/show.py",
        "from pkg.ledger import Ledger\n\n\ndef show(ledger: Ledger) -> list[int]:\n    \
         return ledger.items\n",
    );
    std::fs::remove_dir_all(&cache).unwrap();
    let cold = recommend(&p.dir, &json, &[]);
    assert!(
        String::from_utf8_lossy(&cold.stdout).contains("\"call-owners\""),
        "{cold:?}"
    );
    assert_eq!(recommend(&p.dir, &json, &[]), cold);
    assert_eq!(recommend(&p.dir, &json, &[("HEKI_NO_CACHE", "true")]), cold);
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
    changes(
        "a Python file the paths leave out",
        &["pkg", "--all"],
        &|| {
            p.write("other.py", "");
        },
    );
    changes("a saved summary snapshot", &["--all"], &|| {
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
    changes("the contracts of another tool", &json, &|| {
        p.write("tach.toml", TACH);
    });
    changes("a further file of that tool", &json, &|| {
        p.write("pkg/tach.domain.toml", "");
    });
}

const TACH: &str =
    "modules = [{ path = \"pkg.mod\", depends_on = [] }, { path = \"pkg.other\" }]\n";

/// The key says what a tool declares, and nothing that differs from one run to the next.
#[test]
fn recommend_keeps_one_report_beside_the_contracts_of_another_tool() {
    let linter = "[importlinter]\nroot_package = pkg\n[importlinter:contract:c]\nname = c\n\
                  type = forbidden\nsource_modules = pkg.mod\nforbidden_modules = pkg.other\n";
    for (file, text) in [("tach.toml", TACH), (".importlinter", linter)] {
        let p = project();
        p.write("pkg/other.py", "").write(file, text);
        let cold = recommend(&p.dir, &[], &[]);
        let says = format!("1 contract(s) of {file}");
        assert!(
            String::from_utf8_lossy(&cold.stdout).contains(&says),
            "{cold:?}"
        );
        for _ in 0..2 {
            assert_eq!(recommend(&p.dir, &[], &[]), cold, "{file}");
        }
        assert_eq!(packs(&p.dir.join(".heki_cache")).len(), 1, "{file}");
    }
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
    // A run that reads the pack marks it used, which moves its time.
    let known = SystemTime::UNIX_EPOCH + Duration::from_secs(1 << 30);
    let file = std::fs::File::options().write(true).open(&written[0]);
    file.unwrap().set_modified(known).unwrap();
    assert_eq!(recommend(&p.dir, &["-n"], &[]), cold);
    assert_eq!(packs(&cache), written);
    let modified = std::fs::metadata(&written[0]).unwrap().modified().unwrap();
    assert_eq!(modified, known);
}

#[test]
fn a_damaged_or_foreign_recommend_pack_is_ignored_and_written_again() {
    let p = advised();
    let cold = recommend(&p.dir, &[], &[]);
    assert_eq!(cold, recommend(&p.dir, &[], &[("HEKI_NO_CACHE", "true")]));
    let pack = packs(&p.dir.join(".heki_cache")).remove(0);
    let entry = entries(&p.dir.join(".heki_cache")).remove(0);
    for file in [pack, entry] {
        let good = std::fs::read(&file).unwrap();
        // The body is still JSON, of another report or key: only the checksum tells.
        let at = (good.windows(10).position(|w| w == b"],\"stderr\""))
            .map_or(good.len() - 3, |at| at - 1);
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
            std::fs::write(&file, bytes).unwrap();
            assert_eq!(recommend(&p.dir, &[], &[]), cold);
            assert_eq!(std::fs::read(&file).unwrap(), good, "{}", file.display());
        }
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
    let kept = keep(&written);
    assert_eq!(check(&p.dir, &[], &[]), checked);
    assert_eq!(recommend(&p.dir, &[], &[]), advice);
    for kept in &kept {
        assert!(taken(kept), "{:?} was written again", kept.0);
    }
}

/// The Python environment library types are read from is part of the key once the project
/// reads library types: another environment, or a `.pth` file that adds a module root, misses
/// the stored result. A project that reads none takes it whatever environment is active.
#[test]
fn the_python_environment_of_library_types_is_part_of_the_key() {
    let p = project();
    p.write("heki.toml", "[library-types]\ndiscover-python = true\n");
    let venv = |name: &str| {
        let dir = p.dir.join("envs").join(name);
        p.write(
            &format!("envs/{name}/pyvenv.cfg"),
            "home = /nonexistent/bin\nversion_info = 3.12.4\n",
        )
        .write(
            &format!("envs/{name}/lib/python3.12/site-packages/.keep"),
            "",
        );
        dir
    };
    let (a, b) = (venv("a"), venv("b"));
    let run = |active: &Path| {
        let mut command = heki_command();
        for var in ["CONDA_PREFIX", "CONDA_DEFAULT_ENV", "_CONDA_ROOT"] {
            command.env_remove(var);
        }
        command
            .arg("check")
            .current_dir(&p.dir)
            .env_remove("HEKI_NO_CACHE")
            .env("VIRTUAL_ENV", active);
        let (code, out, err) = output(&mut command);
        assert_eq!(code, 1, "{out}{err}");
        stored(&p.dir)
    };
    let first = run(&a);
    assert_eq!(
        run(&a),
        first,
        "the same environment takes the stored result"
    );
    let other = run(&b);
    assert_ne!(other, first, "another environment misses");
    let outside = Project::new("cache_env_root");
    outside.write("extra/.keep", "");
    p.write(
        "envs/b/lib/python3.12/site-packages/extra.pth",
        &format!("{}\n", outside.dir.join("extra").display()),
    );
    assert_ne!(run(&b), other, "a new module root misses");
    p.write("heki.toml", "");
    let off = run(&a);
    assert_eq!(
        run(&b),
        off,
        "without library types the environment is no input"
    );
}

const ENV_SITE: &str = ".venv/lib/python3.12/site-packages";
const CONNECTS: &str = "import sqlite3\n\ndef connect() -> sqlite3.Connection: ...\n";

/// A project that discovers its `.venv`, whose package `envlib` declares `CONNECTS`, with `app`.
fn environment_project(name: &str, app: &str) -> Project {
    let p = Project::new(name);
    p.write("heki.toml", "[library-types]\ndiscover-python = true\n")
        .write(
            ".venv/pyvenv.cfg",
            "home = /nonexistent/bin\nversion_info = 3.12.4\n",
        )
        .write(&format!("{ENV_SITE}/envlib/__init__.pyi"), CONNECTS)
        .write("app.py", app);
    p
}

/// The `file:line` of each `EFF101` report of `heki check` in `p`, with the cache on.
fn blocking_with_environment(p: &Project) -> Vec<String> {
    let mut command = heki_command();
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
    let (_, out, err) = output(&mut command);
    assert!(!err.contains("error:"), "{err}");
    (out.lines())
        .filter(|line| line.contains("EFF101"))
        .map(|line| line.split(':').take(2).collect::<Vec<_>>().join(":"))
        .collect()
}

/// What library types read of the Python environment is stored with the result and checked on a
/// hit: a file read that changed, a package installed under a name a lookup found nothing for,
/// and a stub package that now shadows a package miss; a file written again unchanged and an
/// install of a package no lookup asked for take the stored result.
#[test]
fn the_environment_files_library_types_read_are_checked_on_a_hit() {
    let p = environment_project(
        "cache_env_reads",
        "import envlib\nimport later\n\n\nasync def rows() -> None:\n    envlib.connect().execute(\"select 1\")\n    later.connect().execute(\"select 1\")\n",
    );
    let run = || (blocking_with_environment(&p), stored(&p.dir));
    let (first, packs) = run();
    assert_eq!(first, ["app.py:6"]);
    p.write(&format!("{ENV_SITE}/envlib/__init__.pyi"), CONNECTS)
        .write(
            &format!("{ENV_SITE}/other/__init__.pyi"),
            "def connect() -> int: ...\n",
        );
    assert_eq!(
        run(),
        (first, packs),
        "unchanged reads take the stored result"
    );
    p.write(
        &format!("{ENV_SITE}/envlib/__init__.pyi"),
        "def connect() -> int: ...\n",
    );
    assert_eq!(run().0, Vec::<String>::new(), "a changed file misses");
    p.write(&format!("{ENV_SITE}/later.pyi"), CONNECTS);
    assert_eq!(
        run().0,
        ["app.py:7"],
        "a new package of a name looked up misses"
    );
    p.write(&format!("{ENV_SITE}/envlib-stubs/__init__.pyi"), CONNECTS);
    assert_eq!(
        run().0,
        ["app.py:6", "app.py:7"],
        "a stub package that shadows the package misses"
    );
}

/// A declaration file of the environment that is not UTF-8 gives no rows, and the bytes read are
/// what a hit checks: the next run takes the stored result, and a change of the file misses.
#[test]
fn an_environment_file_that_is_not_utf8_is_checked_by_its_bytes() {
    let p = environment_project(
        "cache_env_not_utf8",
        "import envlib\n\n\nasync def rows() -> None:\n    envlib.connect().execute(\"select 1\")\n",
    );
    let legacy = p.dir.join(ENV_SITE).join("envlib/legacy.pyi");
    std::fs::write(&legacy, b"x: int  # \xff\n").unwrap();
    assert_eq!(blocking_with_environment(&p), ["app.py:5"]);
    let pack = packs(&p.dir.join(".heki_cache")).remove(0);
    let kept = keep(std::slice::from_ref(&pack));
    assert_eq!(blocking_with_environment(&p), ["app.py:5"]);
    assert!(taken(&kept[0]), "the stored result is taken");
    std::fs::write(&legacy, b"x: str  # \xff\n").unwrap();
    assert_eq!(blocking_with_environment(&p), ["app.py:5"]);
    assert!(!taken(&kept[0]), "a changed file misses");
}
