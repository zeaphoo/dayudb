//! 极简 sqllogictest 风格 runner：语句级金标测试，按文件顺序执行。
//!
//! 格式：
//! ```text
//! statement ok
//! CREATE TABLE t (id BIGINT PRIMARY KEY)
//!
//! statement error 23505
//! INSERT INTO t VALUES (1)
//!
//! query
//! SELECT id FROM t ORDER BY id
//! ----
//! 1
//! ```

use std::path::{Path, PathBuf};
use std::sync::Arc;

use dayudb::{Database, Session, Value};
use dayudb_storage::{Engine, MemoryEngine};

fn session() -> Session {
    Session::new(Arc::new(MemoryEngine::new()) as Arc<dyn Engine>)
}

fn render(value: &Value) -> String {
    match value {
        Value::Null => "\\N".into(),
        other => other.format(),
    }
}

fn next_line<'a>(lines: &'a [&'a str], index: &mut usize) -> &'a str {
    while *index < lines.len() {
        let line = lines[*index].trim();
        *index += 1;
        if !line.is_empty() && !line.starts_with('#') {
            return line;
        }
    }
    panic!("unexpected EOF while reading case");
}

fn run_file(path: &Path, session: &mut Session) {
    let content = std::fs::read_to_string(path).unwrap();
    let lines: Vec<&str> = content.lines().collect();
    let mut index = 0usize;

    while index < lines.len() {
        let line = lines[index].trim();
        index += 1;
        if line.is_empty() || line.starts_with('#') {
            continue;
        }

        if line == "statement ok" {
            let sql = next_line(&lines, &mut index);
            session
                .execute(sql, &[])
                .unwrap_or_else(|error| panic!("{}: {sql}: {error}", path.display()));
        } else if let Some(state) = line.strip_prefix("statement error ") {
            let sql = next_line(&lines, &mut index);
            let error = session
                .execute(sql, &[])
                .unwrap_err_or_else(|| panic!("{}: expected error for {sql}", path.display()));
            assert_eq!(error.sqlstate(), state.trim(), "{}: {sql}", path.display());
        } else if line == "query" {
            let sql = next_line(&lines, &mut index);
            let result = session
                .execute(sql, &[])
                .unwrap_or_else(|error| panic!("{}: {sql}: {error}", path.display()));
            let separator = next_line(&lines, &mut index);
            assert_eq!(
                separator,
                "----",
                "{}: missing result separator",
                path.display()
            );

            let mut expected = Vec::new();
            while index < lines.len() {
                let expected_line = lines[index].trim_end();
                if expected_line.is_empty()
                    || expected_line.starts_with("statement ")
                    || expected_line == "query"
                {
                    break;
                }
                expected.push(expected_line.to_string());
                index += 1;
            }

            let actual: Vec<String> = result
                .rows
                .iter()
                .map(|row| row.iter().map(render).collect::<Vec<_>>().join("\t"))
                .collect();
            assert_eq!(
                actual,
                expected,
                "{}: query result mismatch for {sql}",
                path.display()
            );
        } else {
            panic!("{}: unknown directive `{line}`", path.display());
        }
    }
}

trait UnwrapErrOrElse<T, E> {
    fn unwrap_err_or_else(self, f: impl FnOnce() -> E) -> E;
}

impl<T, E> UnwrapErrOrElse<T, E> for Result<T, E> {
    fn unwrap_err_or_else(self, f: impl FnOnce() -> E) -> E {
        match self {
            Ok(_) => f(),
            Err(error) => error,
        }
    }
}

#[test]
fn runs_all_slt_files() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/sqllogictest");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(|entry| {
            let path = entry.unwrap().path();
            (path.extension().and_then(|ext| ext.to_str()) == Some("slt")).then_some(path)
        })
        .collect();
    files.sort();
    assert!(
        !files.is_empty(),
        "no .slt files found in {}",
        dir.display()
    );
    for file in files {
        let mut session = session();
        run_file(&file, &mut session);
    }
}

#[test]
fn runs_all_slt_files_on_fjall() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/sqllogictest");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(|entry| {
            let path = entry.unwrap().path();
            (path.extension().and_then(|ext| ext.to_str()) == Some("slt")).then_some(path)
        })
        .collect();
    files.sort();
    for file in files {
        let data = tempfile::tempdir().unwrap();
        let database = Database::open(data.path()).unwrap();
        let mut session = database.connect();
        run_file(&file, &mut session);
    }
}
