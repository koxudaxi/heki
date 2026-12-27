//! What a command does once nobody reads its output (`heki rule --all | head`): it goes on without
//! a message, and ends as it does with a reader.

mod common;

use common::{Project, heki_command, wait_or_hang};
use std::io::{PipeWriter, Read, Write, pipe};
use std::process::{Command, Output, Stdio};

const LIST_BUILT_IN_A_LOOP: &str = "def grow(n):\n    out = []\n    for i in range(n):\n        \
                                    out = out + [i]\n    return out\n";

fn project(name: &str) -> Project {
    let p = Project::new(name);
    p.write("app.py", LIST_BUILT_IN_A_LOOP);
    p.write("strict.toml", "[lint]\nfail-on = \"warning\"\n");
    p
}

fn heki(p: &Project, args: &str) -> Command {
    let mut command = heki_command();
    command.args(args.split(' ')).current_dir(&p.dir);
    command
}

fn git(p: &Project, args: &str) {
    let settings = "-c user.name=Test -c user.email=test@example.com -c commit.gpgsign=false";
    let done = Command::new("git")
        .args(settings.split(' ').chain(args.split(' ')))
        .current_dir(&p.dir)
        .status()
        .unwrap();
    assert!(done.success(), "git {args}");
}

fn pipe_without_reader() -> PipeWriter {
    let (reader, writer) = pipe().unwrap();
    drop(reader);
    writer
}

fn with_stdout(command: &mut Command, stdout: impl Into<Stdio>) -> Output {
    (command.stdout(stdout).stderr(Stdio::piped()).spawn())
        .and_then(|child| child.wait_with_output())
        .unwrap()
}

fn code_and_stderr(out: &Output) -> (Option<i32>, String) {
    let stderr = String::from_utf8(out.stderr.clone()).unwrap();
    (out.status.code(), stderr)
}

#[test]
fn every_command_ends_as_it_does_with_a_reader() {
    let p = project("closed_stdout");
    for (args, code) in [
        ("--help", 0),
        ("rule --all", 0),
        ("rule --all --output-format json", 0),
        ("rule EFF101", 0),
        ("version", 0),
        ("version --changelog", 0),
        ("library-types show", 0),
        ("check --config strict.toml --select OPT101", 1),
        (
            "check --config strict.toml --select OPT101 --output-format json",
            1,
        ),
        (
            "check --config strict.toml --select OPT101 --output-format concise",
            1,
        ),
        ("check --select OPT101 --diff", 1),
        ("check --select EFF101", 0),
        ("check --output-format json missing.py", 2),
        ("inspect app.grow", 0),
        ("inspect app.missing --output-format json", 2),
        ("inspect --project", 0),
        ("recommend", 0),
        ("init --dry-run --yes", 0),
        ("dump-recommend-facts", 0),
        ("dump-ir app.py", 0),
    ] {
        let mut command = heki(&p, args);
        let (read, stderr) = code_and_stderr(&with_stdout(&mut command, Stdio::null()));
        assert_eq!(read, Some(code), "heki {args}: {stderr}");
        let unread = code_and_stderr(&with_stdout(&mut command, pipe_without_reader()));
        assert_eq!(unread, (read, stderr), "heki {args}");
    }
}

#[test]
fn a_reader_may_leave_after_the_first_bytes() {
    let p = project("closed_later");
    let (mut reader, writer) = pipe().unwrap();
    let mut command = heki(&p, "rule --all --output-format json");
    let child = (command.stdout(writer).stderr(Stdio::piped()).spawn()).unwrap();
    // The command holds a copy of the end it writes to.
    drop(command);
    reader.read_exact(&mut [0; 10]).unwrap();
    drop(reader);
    let out = child.wait_with_output().unwrap();
    assert_eq!(code_and_stderr(&out), (Some(0), String::new()));
}

#[test]
fn a_fix_is_written_whoever_reads_the_notes() {
    let p = project("closed_stderr");
    let mut command = heki(&p, "check --select OPT101 --fix");
    let status = (command.stdout(Stdio::null()).stderr(pipe_without_reader())).status();
    assert_eq!(status.unwrap().code(), Some(0));
    assert!(p.read("app.py").contains("out.append(i)"));
}

#[test]
fn a_watch_ends_once_nobody_reads_it() {
    let p = project("closed_watch");
    for (stdout, stderr) in [
        (Stdio::from(pipe_without_reader()), Stdio::null()),
        (Stdio::null(), Stdio::from(pipe_without_reader())),
    ] {
        let mut command = heki(&p, "check --config strict.toml --select OPT101 --watch");
        let mut child = command.stdout(stdout).stderr(stderr).spawn().unwrap();
        assert_eq!(wait_or_hang(&mut child, "the watch").code(), Some(1));
    }
}

#[test]
fn a_closed_pipe_leaves_no_temporary_folder() {
    let p = project("closed_since");
    p.write(".gitignore", "*.log\n");
    git(&p, "init -q");
    git(&p, "add -A");
    git(&p, "commit -q -m base");
    p.write(".gitignore", "*.log\n*.tmp\n");
    p.write("app.py", &format!("import os\n\n\n{LIST_BUILT_IN_A_LOOP}"));
    let temporary = Project::new("closed_since_temporary");
    let kept = || std::fs::read_dir(&temporary.dir).unwrap().count();
    let before = kept();
    let since = "check --select OPT101 --since HEAD --locked-config --output-format json";
    let mut command = heki(&p, since);
    for variable in ["TMPDIR", "TMP", "TEMP"] {
        command.env(variable, &temporary.dir);
    }
    let read = with_stdout(&mut command, Stdio::piped());
    assert_eq!(read.stdout, b"[]\n");
    let out = with_stdout(&mut command, pipe_without_reader());
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(kept(), before);
}

#[test]
fn init_takes_no_answer_to_a_question_nobody_sees() {
    let p = project("closed_question");
    let files = || std::fs::read_dir(&p.dir).unwrap().count();
    let before = files();
    let mut command = heki(&p, "init --no-recommend --no-baseline");
    command.env("HEKI_INIT_TERMINAL", "1").stdin(Stdio::piped());
    command.stdout(Stdio::null()).stderr(pipe_without_reader());
    // The input stays open: an `init` that waited for an answer would wait for ever.
    let mut child = command.spawn().unwrap();
    assert_eq!(wait_or_hang(&mut child, "init").code(), Some(2));
    assert_eq!(files(), before);
}

/// The response repeats the id of its request, and no pipe holds this one.
#[test]
fn a_server_ends_while_a_response_is_stuck() {
    let p = project("closed_input");
    let id = "x".repeat(1 << 21);
    let request = format!(r#"{{"jsonrpc":"2.0","id":"{id}","method":"heki/stats"}}"#);
    let (mut reader, writer) = pipe().unwrap();
    let mut command = heki(&p, "server --stdio");
    command
        .stdin(Stdio::piped())
        .stdout(writer)
        .stderr(Stdio::null());
    let mut server = command.spawn().unwrap();
    let mut input = server.stdin.take().unwrap();
    write!(input, "Content-Length: {}\r\n\r\n{request}", request.len()).unwrap();
    // The server is in the middle of its response once the first byte is there.
    reader.read_exact(&mut [0]).unwrap();
    drop(input);
    assert_eq!(wait_or_hang(&mut server, "the server").code(), Some(1));
}

/// Output the reader did not refuse is lost: one line, and more than a buffer holds.
#[cfg(target_os = "linux")]
#[test]
fn a_full_disk_is_an_error() {
    let p = project("full_disk");
    for args in [
        "version",
        "--version",
        "check --help",
        "rule --all --output-format json",
    ] {
        let full = std::fs::File::create("/dev/full").unwrap();
        let (code, stderr) = code_and_stderr(&with_stdout(&mut heki(&p, args), full));
        assert_eq!(code, Some(2), "heki {args}");
        let expected = "error: cannot write the output: No space left on device";
        assert!(stderr.starts_with(expected), "{stderr}");
    }
}
