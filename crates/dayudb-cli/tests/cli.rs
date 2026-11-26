use std::process::{Command, Output, Stdio};

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_dayudb")
}

fn run(dir: &std::path::Path, sql: &str) -> Output {
    Command::new(bin())
        .arg(dir)
        .arg("-c")
        .arg(sql)
        .output()
        .expect("run dayudb")
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn create_insert_select_roundtrip() {
    let dir = tempfile::tempdir().unwrap();
    let result = run(
        dir.path(),
        "CREATE TABLE t (id BIGINT PRIMARY KEY, name TEXT)",
    );
    assert!(result.status.success(), "{}", stderr(&result));

    let result = run(dir.path(), "INSERT INTO t VALUES (2, 'bob'), (1, NULL)");
    assert!(result.status.success(), "{}", stderr(&result));
    assert!(stdout(&result).contains("2 rows affected"));

    let result = run(dir.path(), "SELECT id, name FROM t ORDER BY id");
    assert!(result.status.success(), "{}", stderr(&result));
    let out = stdout(&result);
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines[0], "id\tname");
    assert_eq!(lines[1], "1\t\\N");
    assert_eq!(lines[2], "2\tbob");
}

#[test]
fn sql_error_writes_sqlstate_to_stderr() {
    let dir = tempfile::tempdir().unwrap();
    let result = run(dir.path(), "SELECT * FROM missing");
    assert!(!result.status.success());
    let err = stderr(&result);
    assert!(err.contains("42P01"), "{err}");
    assert!(err.contains("missing"), "{err}");
    assert!(stdout(&result).is_empty());
}

#[test]
fn usage_error_exits_nonzero_without_creating_directory() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("should-not-exist");
    let result = Command::new(bin())
        .arg("-c")
        .arg("SELECT 1")
        .output()
        .expect("run dayudb");
    assert!(!result.status.success());
    assert!(!target.exists());
}

#[test]
fn committed_rows_survive_kill_after_commit() {
    let dir = tempfile::tempdir().unwrap();
    let result = run(dir.path(), "CREATE TABLE t (id BIGINT PRIMARY KEY)");
    assert!(result.status.success(), "{}", stderr(&result));

    let crashed = Command::new(bin())
        .arg(dir.path())
        .arg("-c")
        .arg("INSERT INTO t VALUES (42)")
        .env("DAYUDB_CRASH_AFTER_COMMIT", "1")
        .output()
        .expect("run dayudb");
    assert!(
        !crashed.status.success(),
        "process should abort after commit"
    );

    let result = run(dir.path(), "SELECT id FROM t");
    assert!(result.status.success(), "{}", stderr(&result));
    assert!(stdout(&result).contains("42"), "{}", stdout(&result));
}

#[test]
fn lock_conflict_is_reported() {
    let dir = tempfile::tempdir().unwrap();
    let database = dayudb::Database::open(dir.path()).unwrap();
    let result = run(dir.path(), "SELECT 1");
    assert!(!result.status.success());
    assert!(
        stderr(&result).to_lowercase().contains("lock"),
        "{}",
        stderr(&result)
    );
    drop(database);
}

#[test]
fn repl_accepts_stdin_and_exits_on_eof() {
    let dir = tempfile::tempdir().unwrap();
    let mut child = Command::new(bin())
        .arg(dir.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn dayudb");
    {
        use std::io::Write;
        let stdin = child.stdin.as_mut().expect("stdin");
        stdin.write_all(b"SELECT 1;\n\\q\n").unwrap();
    }
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(stdout(&output).contains('1'), "{}", stdout(&output));
}

#[test]
fn repl_executes_each_statement_once() {
    let dir = tempfile::tempdir().unwrap();
    let result = run(dir.path(), "CREATE TABLE t (id BIGINT PRIMARY KEY)");
    assert!(result.status.success(), "{}", stderr(&result));

    let mut child = Command::new(bin())
        .arg(dir.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn dayudb");
    {
        use std::io::Write;
        let stdin = child.stdin.as_mut().expect("stdin");
        stdin
            .write_all(b"INSERT INTO t VALUES (1);\nINSERT INTO t VALUES (2);\n\\q\n")
            .unwrap();
    }
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{}", stderr(&output));

    let result = run(dir.path(), "SELECT id FROM t ORDER BY id");
    assert!(result.status.success(), "{}", stderr(&result));
    let out = stdout(&result);
    assert_eq!(out.lines().skip(1).count(), 2, "{out}");
}
